//! Agents that work together. A group has members, a shared folder, a chat and
//! a board of issues, and is files in ~/.local/share/loriner/groups/ID:
//!
//!   group.toml     who is in it and where it works
//!   issues/N.json  one issue with its thread
//!   chat.json      the group's chat, which is a thread without an issue
//!   state.json     how long it has gone on without the user
//!   files/         its folder, when it has not been given another
//!   trees/N/       a working tree of its own for each issue, in a git project
//!
//! It works as agents do in Linear: an issue that is given to an agent wakes
//! it, and so does @its-name in a comment; what it says at the end becomes a
//! comment. The user owns what the user asked for, and is the one to say that
//! it is done.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

use serde::{Deserialize, Serialize};

use super::{Home, keep, read, seconds, sound, write, yes, zoned};
use crate::{config::id_from, words::tr};

/// Runs without a word from the user, unless the group says otherwise.
const TURNS: u32 = 40;
/// Issues that are not closed, at most.
const OPEN: usize = 200;
/// What is kept of a thread.
const COMMENTS: usize = 400;
/// The longest text of an issue or a comment.
const LONG: usize = 40_000;
/// So many times an issue is begun anew after the program has ended in the middle.
const TRIES: u32 = 3;
/// What one issue tells of another.
const GIST: usize = 1500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Group {
    #[serde(skip)]
    pub id: String,
    pub name: String,
    /// What its issues are called: KEY-1, KEY-2 and so on.
    pub key: String,
    /// What the group is for, and what everybody in it needs to know.
    pub about: String,
    pub members: Vec<String>,
    /// Gets what nobody else has been given, and answers for the whole.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lead: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub folder: Option<PathBuf>,
    /// In a git project: a branch and a working tree for each issue.
    #[serde(default = "yes")]
    pub trees: bool,
    pub paused: bool,
    /// Runs without a word from the user, then it rests.
    pub turns: u32,
}

impl Default for Group {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            key: String::new(),
            about: String::new(),
            members: Vec::new(),
            lead: None,
            folder: None,
            trees: true,
            paused: false,
            turns: TURNS,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    /// Written down, but not to be begun yet.
    Backlog,
    #[default]
    Todo,
    Doing,
    /// For the user.
    Waiting,
    /// Finished, and for the user to look at.
    Review,
    Done,
    Canceled,
}

impl Status {
    pub const ALL: [Status; 7] = [Self::Backlog, Self::Todo, Self::Doing, Self::Waiting, Self::Review, Self::Done, Self::Canceled];

    /// As the agents and the command line write it.
    pub fn word(self) -> &'static str {
        match self {
            Self::Backlog => "backlog",
            Self::Todo => "todo",
            Self::Doing => "doing",
            Self::Waiting => "waiting",
            Self::Review => "review",
            Self::Done => "done",
            Self::Canceled => "canceled",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Backlog => tr("Senare", "Backlog"),
            Self::Todo => tr("Att göra", "To do"),
            Self::Doing => tr("Pågår", "In progress"),
            Self::Waiting => tr("Väntar på dig", "Waits for you"),
            Self::Review => tr("Att granska", "In review"),
            Self::Done => tr("Klart", "Done"),
            Self::Canceled => tr("Avbrutet", "Canceled"),
        }
    }

    pub fn closed(self) -> bool {
        matches!(self, Self::Done | Self::Canceled)
    }
}

impl std::str::FromStr for Status {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, String> {
        let known = Self::ALL.into_iter().find(|k| k.word() == s);
        known.ok_or_else(|| format!("{s}: {}", Self::ALL.map(Self::word).join(", ")))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    #[default]
    User,
    Agent(String),
    /// Something that has happened.
    Board,
    /// A person somewhere else, by name.
    Person(String),
}

impl Who {
    fn human(&self) -> bool {
        matches!(self, Self::User | Self::Person(_))
    }

    pub fn is(&self, agent: &str) -> bool {
        matches!(self, Self::Agent(a) if a == agent)
    }

    /// For the model.
    fn word(&self) -> String {
        match self {
            Self::User => "user".into(),
            Self::Agent(a) => a.clone(),
            Self::Board => "the board".into(),
            Self::Person(p) => format!("{p} (not the user)"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Comment {
    pub by: Who,
    pub text: String,
    pub at: u64,
    /// The run that it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
}

/// An agent's conversation about an issue, which goes on the next time.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Talk {
    pub session: String,
    /// How much had been said when it last read the thread.
    pub read: u32,
}

/// The same issue somewhere else (linear.rs).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Link {
    pub agent: String,
    pub session: String,
    pub url: String,
    /// The last one of theirs that has been taken in.
    pub seen: String,
    /// What is to be said there.
    pub out: Vec<Say>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Say {
    /// As Linear calls it: thought, response, elicitation or error.
    pub kind: String,
    pub text: String,
}

/// An issue, or the chat, which is number 0.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Issue {
    pub number: u32,
    pub title: String,
    pub text: String,
    pub status: Status,
    /// The agent that works on it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    pub by: Who,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// Not begun until these are done.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<u32>,
    pub comments: Vec<Comment>,
    /// How much has been said, with what is not kept any more.
    pub said: u32,
    /// Agents that are to read it.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub wakes: Vec<String>,
    /// Agents that are at it right now.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub working: Vec<String>,
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub talks: BTreeMap<String, Talk>,
    pub tries: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    /// The user has not seen it.
    pub news: bool,
    pub created: u64,
    pub updated: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub link: Option<Link>,
}

/// What is to be changed of an issue, or what a new one is.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Change {
    pub title: Option<String>,
    pub text: Option<String>,
    pub status: Option<Status>,
    /// Some(None): nobody.
    pub agent: Option<Option<String>>,
    pub parent: Option<Option<u32>>,
    pub after: Option<Vec<u32>>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Tally {
    /// Runs since the user last said something.
    pub turns: u32,
    /// The number of the latest issue.
    pub last: u32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Board {
    pub group: Group,
    pub tally: Tally,
    pub chat: Issue,
    pub issues: Vec<Issue>,
}

/// How an agent's work on an issue ended.
#[derive(Debug, Clone, PartialEq)]
pub enum End {
    Said(String),
    Quiet,
    Failed(String),
    /// By the user.
    Stopped,
}

/// Something in a thread that an agent is to look at.
#[derive(Debug, Clone, PartialEq)]
pub struct Claim {
    pub group: String,
    pub number: u32,
    /// KEY-3, or KEY for the chat.
    pub on: String,
    pub title: String,
    /// It is the agent's own to do.
    pub own: bool,
    pub talk: Option<Talk>,
}

impl Board {
    pub fn name_of(&self, number: u32) -> String {
        if number == 0 { self.group.key.clone() } else { format!("{}-{number}", self.group.key) }
    }

    pub fn issue(&self, number: u32) -> Option<&Issue> {
        if number == 0 { Some(&self.chat) } else { self.issues.iter().find(|i| i.number == number) }
    }

    fn at(&mut self, number: u32) -> Result<&mut Issue, String> {
        if number == 0 {
            return Ok(&mut self.chat);
        }
        let name = self.name_of(number);
        self.issues.iter_mut().find(|i| i.number == number).ok_or_else(|| format!("{name}: {}", tr("inget sådant ärende", "no such issue")))
    }

    pub fn children(&self, number: u32) -> impl Iterator<Item = &Issue> {
        self.issues.iter().filter(move |i| i.parent == Some(number))
    }

    /// What has to be done before it.
    pub fn blockers(&self, i: &Issue) -> Vec<u32> {
        i.after.iter().copied().filter(|n| self.issue(*n).is_some_and(|b| !b.status.closed())).collect()
    }

    /// It has gone on for long enough without the user.
    pub fn rests(&self) -> bool {
        self.tally.turns >= self.group.turns
    }

    fn member(&self, agent: &str) -> Result<(), String> {
        if self.group.members.iter().any(|m| m == agent) {
            return Ok(());
        }
        Err(format!("{agent}: {} ({})", tr("är inte med i gruppen", "is not in the group"), self.group.members.join(", ")))
    }

    /// Those that a text calls for with @, and whether the user is one.
    fn called(&self, text: &str) -> (Vec<String>, bool) {
        let names = called(text);
        let has = |any: &[&str]| names.iter().any(|n| any.contains(&n.as_str()));
        let who = self.group.members.iter().filter(|m| has(&["all", "alla", m])).cloned().collect();
        (who, has(&["user", "you", "du"]))
    }

    fn wake(&mut self, number: u32, agent: &str) {
        if self.member(agent).is_ok()
            && let Ok(i) = self.at(number)
            && !i.wakes.iter().any(|w| w == agent)
        {
            i.wakes.push(agent.into());
        }
    }

    fn put(&mut self, number: u32, by: &Who, text: &str, session: Option<&str>) -> Result<(), String> {
        let now = seconds();
        let i = self.at(number)?;
        i.comments.push(Comment { by: by.clone(), text: shortened(text, LONG), at: now, session: session.map(str::to_string) });
        let old = i.comments.len().saturating_sub(COMMENTS);
        i.comments.drain(..old);
        i.said += 1;
        i.updated = now;
        Ok(())
    }

    /// Someone says something. True: the user was called for.
    pub fn say(&mut self, number: u32, by: &Who, text: &str, session: Option<&str>) -> Result<bool, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err(tr("det står inget där", "there is nothing in it").into());
        }
        self.put(number, by, text, session)?;
        let (mut who, mut user) = self.called(text);
        if by.human() {
            self.tally.turns = 0;
            if who.is_empty() {
                // It is for the one who has the issue, and in the chat for the
                // one who leads, or else for everybody.
                let one = self.issue(number).and_then(|i| i.agent.clone()).or_else(|| self.group.lead.clone());
                who = match one {
                    Some(a) => vec![a],
                    None if number == 0 => self.group.members.clone(),
                    None => Vec::new(),
                };
            }
        } else if let Who::Agent(a) = by {
            // Everybody at once is for people to call.
            who.retain(|w| w != a && called(text).contains(w));
        }
        for w in who {
            self.wake(number, &w);
        }
        user &= !matches!(by, Who::User);
        if user {
            self.at(number)?.news = true;
        }
        Ok(user)
    }

    pub fn add(&mut self, by: &Who, c: Change) -> Result<u32, String> {
        if self.issues.iter().filter(|i| !i.status.closed()).count() >= OPEN {
            return Err(format!("{OPEN} {}", tr("ärenden är öppna redan", "issues are open already")));
        }
        if c.title.as_ref().is_none_or(|t| t.trim().is_empty()) {
            return Err(tr("ärendet behöver en rubrik", "the issue needs a title").into());
        }
        let number = self.tally.last + 1;
        let now = seconds();
        self.issues.push(Issue { number, by: by.clone(), created: now, updated: now, ..Issue::default() });
        let agent = c.agent.clone().unwrap_or_else(|| self.group.lead.clone().filter(|_| by.human()));
        let done = self.change(number, by, Change { agent: Some(agent), ..c });
        if let Err(e) = done {
            self.issues.pop();
            return Err(e);
        }
        self.tally.last = number;
        Ok(number)
    }

    pub fn change(&mut self, number: u32, by: &Who, c: Change) -> Result<(), String> {
        if number == 0 {
            return Err(tr("chatten är inget ärende", "the chat is not an issue").into());
        }
        if let Some(Some(a)) = &c.agent {
            self.member(a)?;
        }
        self.at(number)?;
        for n in c.after.iter().flatten().chain(c.parent.iter().flatten()) {
            self.at(*n)?;
        }
        let was = self.at(number)?.clone();
        let mut new = was.clone();
        if let Some(t) = c.title {
            let t = t.split_whitespace().collect::<Vec<_>>().join(" ");
            if t.is_empty() {
                return Err(tr("ärendet behöver en rubrik", "the issue needs a title").into());
            }
            new.title = t.chars().take(200).collect();
        }
        if let Some(t) = c.text {
            new.text = shortened(&t, LONG);
        }
        new.agent = c.agent.unwrap_or(new.agent);
        new.parent = c.parent.unwrap_or(new.parent);
        new.after = c.after.unwrap_or(new.after);
        new.status = match (c.status, by) {
            // What people asked for is theirs to call done.
            (Some(Status::Done), Who::Agent(_)) if was.by.human() => Status::Review,
            (s, _) => s.unwrap_or(new.status),
        };
        if new == was {
            return Ok(());
        }
        new.updated = seconds();
        *self.at(number)? = new.clone();
        if self.goes_round(number) {
            *self.at(number)? = was;
            return Err(format!("{}: {}", self.name_of(number), tr("skulle vänta på sig självt", "would wait for itself")));
        }
        if by.human() {
            self.tally.turns = 0;
        }
        if new.agent != was.agent && !new.status.closed() && was.status != Status::Backlog {
            // The new one begins, whatever the old one had come to.
            let i = self.at(number)?;
            i.wakes.retain(|w| Some(w) != was.agent.as_ref());
            if new.agent.is_some() && new.status == was.status {
                i.status = Status::Todo;
            }
        }
        if new.status.closed() {
            self.at(number)?.wakes.clear();
        }
        if new.text != was.text && !was.talks.is_empty() {
            self.put(number, &Who::Board, &format!("{}:\n\n{}", tr("Ny text", "New text"), new.text), None)?;
        }
        // One that is still at it has its last words to say first.
        if new.status != was.status && !was.working.iter().any(|w| by.is(w)) {
            self.tell_parent(number, by, None)?;
        }
        Ok(())
    }

    /// Whether an issue comes before itself.
    fn goes_round(&self, number: u32) -> bool {
        let mut left = vec![number];
        let mut seen = Vec::new();
        while let Some(n) = left.pop() {
            let Some(i) = self.issue(n) else { continue };
            // What it is after, and its parts, have to be done first.
            for next in i.after.iter().copied().chain(self.children(n).map(|c| c.number)) {
                if next == number {
                    return true;
                }
                if !seen.contains(&next) {
                    seen.push(next);
                    left.push(next);
                }
            }
        }
        false
    }

    /// An issue has come to an end or to a stop: the one who has what it is
    /// a part of hears of it, when there is nothing more to wait for.
    fn tell_parent(&mut self, number: u32, by: &Who, gist: Option<&str>) -> Result<(), String> {
        let i = self.at(number)?.clone();
        let still = !matches!(i.status, Status::Waiting | Status::Review | Status::Done | Status::Canceled);
        let Some(parent) = i.parent.and_then(|p| self.issue(p)).filter(|p| !still && !p.status.closed()) else { return Ok(()) };
        let (above, agent) = (parent.number, parent.agent.clone());
        let mut text = format!("{} {}: {}", self.name_of(number), i.title, i.status.word());
        if let Some(g) = gist {
            text.push_str(&format!("\n\n{}", shortened(g, GIST)));
        }
        self.put(above, &Who::Board, &text, None)?;
        let all = self.children(above).all(|c| matches!(c.status, Status::Review | Status::Done | Status::Canceled));
        if let Some(a) = agent
            && !by.is(&a)
            && (all || i.status == Status::Waiting)
        {
            self.wake(above, &a);
        }
        Ok(())
    }

    /// What the agent is to look at now, if anything.
    pub fn due(&self, agent: &str) -> Option<u32> {
        if self.group.paused || self.rests() || self.member(agent).is_err() {
            return None;
        }
        let called = |i: &Issue| i.wakes.iter().any(|w| w == agent);
        let own = |i: &Issue| i.agent.as_deref() == Some(agent) && i.status == Status::Todo && self.blockers(i).is_empty();
        let free = |i: &&Issue| !i.working.iter().any(|w| w == agent) && (called(i) || own(i));
        std::iter::once(&self.chat).chain(&self.issues).find(free).map(|i| i.number)
    }

    fn claim(&mut self, agent: &str) -> Option<Claim> {
        let number = self.due(agent)?;
        let (group, on) = (self.group.id.clone(), self.name_of(number));
        self.tally.turns += 1;
        let i = self.at(number).ok()?;
        i.wakes.retain(|w| w != agent);
        i.working.push(agent.into());
        let own = i.agent.as_deref() == Some(agent);
        if own {
            i.status = Status::Doing;
        }
        i.updated = seconds();
        let title = if number == 0 { tr("Gruppens chatt", "The group's chat").to_string() } else { format!("{on} {}", i.title) };
        Some(Claim { group, number, on, title, own, talk: i.talks.get(agent).cloned() })
    }

    /// An agent has stopped working on it. True: the user is to hear of it.
    fn ended(&mut self, number: u32, agent: &str, end: &End, session: &str) -> Result<bool, String> {
        let me = Who::Agent(agent.into());
        let i = self.at(number)?;
        i.working.retain(|w| w != agent);
        let gone = *end == End::Stopped && i.status.closed();
        let own = number > 0 && i.agent.as_deref() == Some(agent) && !gone;
        let by_people = i.by.human();
        let mut tell = false;
        if let End::Said(text) = end {
            tell = self.say(number, &me, text, Some(session))?;
        }
        if let End::Failed(e) = end {
            self.put(number, &Who::Board, &format!("{agent}: {e}"), Some(session))?;
            tell = true;
        }
        if own {
            let parts = self.children(number).any(|c| !c.status.closed() && c.status != Status::Backlog && c.agent.is_some());
            let above = self.issue(number).and_then(|i| self.issue(i.parent?)).filter(|p| !p.status.closed());
            let led = above.is_some_and(|p| p.agent.as_deref().is_some_and(|a| a != agent));
            let i = self.at(number)?;
            match end {
                _ if i.status.closed() => {}
                End::Failed(_) | End::Stopped => i.status = Status::Waiting,
                // It has not said how it went, so that is seen from the outside.
                _ if i.status == Status::Doing && !parts && !i.wakes.iter().any(|w| w == agent) => {
                    i.status = if by_people { Status::Review } else { Status::Done };
                }
                _ => {}
            }
            i.tries = 0;
            let status = i.status;
            tell |= !led && matches!(status, Status::Review | Status::Done | Status::Waiting);
            let gist = match end {
                End::Said(t) | End::Failed(t) => Some(t.as_str()),
                _ => None,
            };
            if let (Some(l), Some(text)) = (&mut i.link, gist) {
                let kind = match status {
                    _ if matches!(end, End::Failed(_)) => "error",
                    Status::Waiting => "elicitation",
                    Status::Review | Status::Done => "response",
                    _ => "thought",
                };
                l.out.push(Say { kind: kind.into(), text: text.into() });
            }
            self.tell_parent(number, &me, gist)?;
            // Someone who leads takes care of the parts.
            tell &= !(led && matches!(end, End::Failed(_)));
        }
        tell &= *end != End::Stopped;
        if tell {
            self.at(number)?.news = true;
        }
        Ok(tell)
    }

    // --- what the agents read --------------------------------------------------

    /// The whole board, short.
    pub fn told(&self) -> String {
        let mut out = format!("# {} ({})\n", self.group.name, self.group.key);
        let closed = self.issues.iter().filter(|i| i.status.closed()).count();
        for i in self.issues.iter().filter(|i| !i.status.closed()) {
            out.push_str(&format!("\n- {}", self.line(i)));
        }
        for i in self.issues.iter().rev().filter(|i| i.status.closed()).take(10) {
            out.push_str(&format!("\n- {}", self.line(i)));
        }
        if closed > 10 {
            out.push_str(&format!("\n- ({} older ones are closed)", closed - 10));
        }
        if self.issues.is_empty() {
            out.push_str("\n(no issues)");
        }
        out.push_str(&format!("\n\n## The chat\n{}", thread(self.chat.comments.iter(), 20)));
        out
    }

    pub(super) fn line(&self, i: &Issue) -> String {
        let mut out = format!("{} [{}] {}", self.name_of(i.number), i.status.word(), i.title);
        out.push_str(&i.agent.as_ref().map_or(" (nobody)".into(), |a| format!(" ({a})")));
        if let Some(p) = i.parent {
            out.push_str(&format!(", part of {}", self.name_of(p)));
        }
        let before = self.blockers(i);
        if !before.is_empty() {
            out.push_str(&format!(", after {}", before.iter().map(|n| self.name_of(*n)).collect::<Vec<_>>().join(", ")));
        }
        out
    }

    /// One issue with everything around it.
    pub fn whole(&self, number: u32) -> Result<String, String> {
        let i = self.issue(number).ok_or_else(|| format!("{}: no such issue", self.name_of(number)))?;
        if number == 0 {
            return Ok(format!("# The chat of {}\n{}", self.group.name, thread(i.comments.iter(), 40)));
        }
        let mut out = format!("# {} {}\n", self.name_of(number), i.title);
        if !i.text.trim().is_empty() {
            out.push_str(&format!("\n{}\n", i.text.trim()));
        }
        out.push_str(&format!("\n- Status: {}\n- Has it: {}\n- Made by: {}", i.status.word(), i.agent.as_deref().unwrap_or("nobody"), i.by.word()));
        if let Some(b) = &i.branch {
            out.push_str(&format!("\n- Branch: {b}"));
        }
        if let Some(p) = i.parent.and_then(|p| self.issue(p)) {
            out.push_str(&format!("\n- Part of: {}", self.line(p)));
        }
        for n in &i.after {
            let Some(b) = self.issue(*n) else { continue };
            out.push_str(&format!("\n- After: {}", self.line(b)));
            if let Some(b) = &b.branch {
                out.push_str(&format!(", branch {b}"));
            }
        }
        for c in self.children(number) {
            out.push_str(&format!("\n- Its part: {}", self.line(c)));
            if let Some(b) = &c.branch {
                out.push_str(&format!(", branch {b}"));
            }
        }
        if !i.comments.is_empty() {
            out.push_str(&format!("\n\n## Comments\n{}", thread(i.comments.iter(), 60)));
        }
        Ok(out.trim_end().into())
    }

    /// What an agent is woken with: all of it, or what is new since it last read.
    fn news(&self, number: u32, agent: &str, talk: Option<&Talk>) -> Result<String, String> {
        let Some(t) = talk else { return self.whole(number) };
        let i = self.issue(number).ok_or("no such issue")?;
        let new = i.said.saturating_sub(t.read) as usize;
        let new = i.comments[i.comments.len().saturating_sub(new)..].iter().filter(|c| !c.by.is(agent));
        Ok(format!("{} [{}]: new since you last read it\n{}", self.name_of(number), i.status.word(), thread(new, 40)).trim_end().into())
    }

    /// The part of an agent's system prompt that is about the group.
    pub(super) fn brief(&self, me: &str, names: &BTreeMap<String, (String, String)>) -> String {
        let g = &self.group;
        let mut out = format!("\n\n## The group {} ({})\n", g.name, g.key);
        if !g.about.trim().is_empty() {
            out.push_str(&format!("\n{}\n", g.about.trim()));
        }
        for m in &g.members {
            let (name, about) = names.get(m).cloned().unwrap_or_default();
            let what = if m == me { "you" } else { name.as_str() };
            out.push_str(&format!("\n- {m}: {what}"));
            if g.lead.as_deref() == Some(m) {
                out.push_str(", leads the group");
            }
            if m != me && !about.is_empty() {
                out.push_str(&format!(". {about}"));
            }
        }
        if g.lead.as_deref() == Some(me) {
            out.push_str("\n\nYou answer for the whole: what the user asks the group for comes to you.");
        }
        out
    }
}

/// The names with an @ before them, as ids. An address in a mail is none.
fn called(text: &str) -> Vec<String> {
    let word = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    let at = text.match_indices('@').filter(|(i, _)| !text[..*i].chars().next_back().is_some_and(word));
    at.map(|(i, _)| id_from(&text[i + 1..].chars().take_while(|c| word(*c)).collect::<String>())).filter(|n| !n.is_empty()).collect()
}

pub(super) fn shortened(text: &str, most: usize) -> String {
    let text = text.trim();
    match text.char_indices().nth(most) {
        Some((i, _)) => format!("{}…", text[..i].trim_end()),
        None => text.into(),
    }
}

/// What has been said, the latest of it at most so many.
fn thread<'a>(all: impl Iterator<Item = &'a Comment>, most: usize) -> String {
    let all: Vec<&Comment> = all.collect();
    let mut out = String::new();
    if all.len() > most {
        out.push_str(&format!("\n({} earlier ones are left out)\n", all.len() - most));
    }
    for c in &all[all.len().saturating_sub(most)..] {
        out.push_str(&format!("\n**{}**, {}:\n{}\n", c.by.word(), zoned(c.at).strftime("%Y-%m-%d %H:%M"), c.text));
    }
    if out.is_empty() { "\n(nothing)\n".into() } else { out }
}

/// "KEY-3" is issue 3, and "KEY" the chat.
fn parted(name: &str) -> Option<(String, u32)> {
    let name = name.trim().to_uppercase();
    match name.rsplit_once('-') {
        Some((key, n)) => Some((key.to_string(), n.parse().ok()?)),
        None => Some((name, 0)),
    }
}

impl Home {
    pub fn groups(&self) -> PathBuf {
        self.root.with_file_name("groups")
    }

    fn group_folder(&self, id: &str) -> PathBuf {
        self.groups().join(id)
    }

    /// All of them by name. One whose file cannot be read is an error of its own.
    pub fn boards(&self) -> Vec<Result<Board, String>> {
        let mut all: Vec<_> = fs::read_dir(self.groups())
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.path().join("group.toml").is_file())
            .map(|e| self.board(&e.file_name().to_string_lossy()))
            .collect();
        all.sort_by_key(|b| b.as_ref().map_or(String::new(), |b| b.group.name.to_lowercase()));
        all
    }

    /// Those that an agent is in.
    pub fn boards_of(&self, agent: &str) -> Vec<Board> {
        self.boards().into_iter().flatten().filter(|b| b.member(agent).is_ok()).collect()
    }

    pub fn board(&self, id: &str) -> Result<Board, String> {
        sound(id)?;
        let folder = self.group_folder(id);
        let path = folder.join("group.toml");
        let text = fs::read_to_string(&path).map_err(|_| format!("{id}: {}", tr("ingen sådan grupp", "no such group")))?;
        let mut group: Group = toml::from_str(&text).map_err(|e| format!("{}: {}", path.display(), e.message()))?;
        group.id = id.into();
        let mut issues: Vec<Issue> = Vec::new();
        for p in super::files(&folder.join("issues"), "json") {
            // One that is broken must not be written over by a new one.
            issues.push(read(&p).ok_or_else(|| format!("{}: {}", p.display(), tr("går inte att läsa", "cannot be read")))?);
        }
        issues.sort_by_key(|i| i.number);
        let mut tally: Tally = read(&folder.join("state.json")).unwrap_or_default();
        tally.last = tally.last.max(issues.last().map_or(0, |i| i.number));
        let chat = read(&folder.join("chat.json")).unwrap_or_default();
        Ok(Board { group, tally, chat, issues })
    }

    /// By its id, its name or its key.
    pub fn find_board(&self, name: &str) -> Result<Board, String> {
        let same = |b: &Board| b.group.name.eq_ignore_ascii_case(name) || b.group.key.eq_ignore_ascii_case(name) || b.group.id == name;
        self.boards().into_iter().flatten().find(same).ok_or_else(|| format!("{name}: {}", tr("ingen sådan grupp", "no such group")))
    }

    /// The group and the number of "KEY-3" or "KEY".
    pub fn find_issue(&self, name: &str) -> Result<(Board, u32), String> {
        let none = || format!("{name}: {}", tr("inget sådant ärende", "no such issue"));
        let (key, number) = parted(name).ok_or_else(none)?;
        let b = self.boards().into_iter().flatten().find(|b| b.group.key == key).ok_or_else(none)?;
        b.issue(number).ok_or_else(none)?;
        Ok((b, number))
    }

    /// Change a board while nobody else does. What is the same is not written.
    pub fn with_board<T>(&self, id: &str, f: impl FnOnce(&mut Board) -> Result<T, String>) -> Result<T, String> {
        let _lock = self.groups_lock()?;
        let was = self.board(id)?;
        let mut new = was.clone();
        let done = f(&mut new)?;
        let folder = self.group_folder(id);
        for i in &new.issues {
            if was.issues.iter().find(|o| o.number == i.number) != Some(i) {
                write(&folder.join("issues").join(format!("{:06}.json", i.number)), i)?;
            }
        }
        if new.chat != was.chat {
            write(&folder.join("chat.json"), &new.chat)?;
        }
        if new.tally != was.tally {
            write(&folder.join("state.json"), &new.tally)?;
        }
        if new.group != was.group {
            self.write_group(&new.group)?;
        }
        self.touch();
        Ok(done)
    }

    fn groups_lock(&self) -> Result<fs::File, String> {
        let path = self.groups().join(".lock");
        let lock = || {
            fs::create_dir_all(self.groups())?;
            let f = fs::OpenOptions::new().create(true).truncate(false).write(true).open(&path)?;
            f.lock()?;
            Ok(f)
        };
        lock().map_err(|e: std::io::Error| format!("{}: {e}", path.display()))
    }

    fn write_group(&self, g: &Group) -> Result<(), String> {
        let text = toml::to_string_pretty(g).map_err(|e| e.to_string())?;
        keep(&self.group_folder(&g.id).join("group.toml"), text.as_bytes())
    }

    /// A new one, with an id and a key that no other has.
    pub fn create_group(&self, mut g: Group) -> Result<Group, String> {
        let base = id_from(&g.name);
        if base.is_empty() {
            return Err(tr("gruppen behöver ett namn", "the group needs a name").into());
        }
        for m in &g.members {
            self.load(m)?;
        }
        let _lock = self.groups_lock()?;
        let ids = std::iter::once(base.clone()).chain((2..).map(|n| format!("{base}-{n}")));
        g.id = ids.into_iter().find(|id| !self.group_folder(id).exists()).expect("there is no end of numbers");
        let taken: Vec<String> = self.boards().into_iter().flatten().map(|b| b.group.key).collect();
        let wanted = if g.key.is_empty() { g.name.clone() } else { g.key.clone() };
        let letters: String = id_from(&wanted).chars().filter(char::is_ascii_alphabetic).take(4).collect::<String>().to_uppercase();
        let letters = if letters.is_empty() { "G".to_string() } else { letters };
        let keys = std::iter::once(letters.clone()).chain((2..).map(|n| format!("{letters}{n}")));
        g.key = keys.into_iter().find(|k| !taken.contains(k)).expect("there is no end of numbers");
        self.write_group(&g)?;
        self.touch();
        Ok(g)
    }

    /// The group, its issues and the files in its own folder. The agents stay.
    pub fn delete_group(&self, id: &str) -> Result<(), String> {
        let b = self.board(id)?;
        if b.issues.iter().chain([&b.chat]).any(|i| !i.working.is_empty()) {
            return Err(tr("Den arbetar just nu. Stoppa den först.", "It is working right now. Stop it first.").into());
        }
        for i in &b.issues {
            self.leave_tree(&b, i);
        }
        let _lock = self.groups_lock()?;
        let folder = self.group_folder(id);
        if fs::read_dir(folder.join("trees")).is_ok_and(|mut d| d.next().is_some()) {
            return Err(format!("{}: {}", folder.join("trees").display(), tr("här finns arbete som inte är sparat i git", "there is work here that is not saved in git")));
        }
        fs::remove_dir_all(&folder).map_err(|e| format!("{}: {e}", folder.display()))?;
        self.touch();
        Ok(())
    }

    // --- what is done with an issue ----------------------------------------------

    pub fn add_issue(&self, group: &str, by: &Who, c: Change) -> Result<u32, String> {
        self.with_board(group, |b| b.add(by, c))
    }

    pub fn change_issue(&self, group: &str, number: u32, by: &Who, c: Change) -> Result<(), String> {
        let (b, at_it) = self.with_board(group, |b| {
            let was = b.at(number)?.clone();
            b.change(number, by, c)?;
            let new = b.at(number)?.clone();
            // What is taken away from an agent is not to go on.
            let gone = new.status.closed() || new.agent != was.agent;
            let at_it = was.working.into_iter().filter(|w| gone && !by.is(w) && (new.status.closed() || was.agent.as_ref() == Some(w)));
            Ok((b.clone(), at_it.collect::<Vec<_>>()))
        })?;
        for a in at_it {
            self.stop(&a)?;
        }
        if let Some(i) = b.issue(number).filter(|i| i.status.closed() && i.working.is_empty()) {
            self.leave_tree(&b, i);
        }
        Ok(())
    }

    /// True: the user was called for.
    pub fn say(&self, group: &str, number: u32, by: &Who, text: &str) -> Result<bool, String> {
        self.with_board(group, |b| b.say(number, by, text, None))
    }

    /// The user has seen it.
    pub fn saw(&self, group: &str, number: u32) -> Result<(), String> {
        self.with_board(group, |b| {
            b.at(number)?.news = false;
            Ok(())
        })
    }

    /// Let it go on for as long again without a word from the user.
    pub fn go_on(&self, group: &str) -> Result<(), String> {
        self.with_board(group, |b| {
            b.tally.turns = 0;
            Ok(())
        })
    }

    /// An agent is gone, from everything.
    pub(super) fn leave_groups(&self, agent: &str) -> Result<(), String> {
        for b in self.boards_of(agent) {
            self.with_board(&b.group.id, |b| {
                b.group.members.retain(|m| m != agent);
                b.group.lead.take_if(|l| l == agent);
                for i in &mut b.issues {
                    i.wakes.retain(|w| w != agent);
                    if !i.status.closed() {
                        i.agent.take_if(|a| a == agent);
                    }
                }
                Ok(())
            })?;
        }
        Ok(())
    }

    // --- for the one who keeps them going ------------------------------------------

    pub(super) fn claim(&self, group: &str, agent: &str) -> Option<Claim> {
        self.with_board(group, |b| b.claim(agent).ok_or_else(String::new)).ok()
    }

    /// What the agent reads as it begins, in this conversation. In one that
    /// goes on it is what is new.
    pub(super) fn began(&self, c: &Claim, agent: &str, session: &str) -> Result<String, String> {
        self.with_board(&c.group, |b| {
            let known = c.talk.as_ref().filter(|t| t.session == session);
            let text = b.news(c.number, agent, known)?;
            let i = b.at(c.number)?;
            i.talks.insert(agent.into(), Talk { session: session.into(), read: i.said });
            Ok(text)
        })
    }

    pub(super) fn ended(&self, c: &Claim, agent: &str, end: &End, session: &str) -> Result<bool, String> {
        let (b, tell) = self.with_board(&c.group, |b| {
            let tell = b.ended(c.number, agent, end, session)?;
            if b.rests() && b.due_if_awake() {
                let text = format!("{} {}", b.tally.turns, tr("gånger har gruppen arbetat sedan du skrev något. Den vilar tills du säger till.", "runs since you last wrote something. The group rests until you do."));
                if b.chat.comments.last().is_none_or(|c| c.text != text) {
                    b.put(0, &Who::Board, &text, None)?;
                    b.chat.news = true;
                }
            }
            Ok((b.clone(), tell))
        })?;
        if let Some(i) = b.issue(c.number).filter(|i| i.status.closed() && i.working.is_empty()) {
            self.leave_tree(&b, i);
        }
        Ok(tell)
    }

    /// Something for those who follow the issue somewhere else.
    pub(super) fn say_there(&self, c: &Claim, kind: &str, text: &str) -> Result<(), String> {
        if self.board(&c.group)?.issue(c.number).is_none_or(|i| i.link.is_none()) {
            return Ok(());
        }
        self.with_board(&c.group, |b| {
            if let Some(l) = &mut b.at(c.number)?.link {
                l.out.push(Say { kind: kind.into(), text: text.into() });
            }
            Ok(())
        })
    }

    /// What was in the middle of something when an earlier process ended is
    /// taken up again, but not for ever.
    pub(super) fn tidy_groups(&self) {
        for b in self.boards().into_iter().flatten() {
            if b.issues.iter().chain([&b.chat]).all(|i| i.working.is_empty()) {
                continue;
            }
            let _ = self.with_board(&b.group.id, |b| {
                for i in b.issues.iter_mut().chain([&mut b.chat]) {
                    for a in std::mem::take(&mut i.working) {
                        i.tries += 1;
                        if i.tries < TRIES && !i.status.closed() {
                            i.wakes.push(a);
                        } else if i.agent.as_ref() == Some(&a) && !i.status.closed() {
                            i.status = Status::Waiting;
                            i.news = true;
                        }
                    }
                }
                Ok(())
            });
        }
    }

    // --- where it is done -----------------------------------------------------------

    pub fn group_place(&self, g: &Group) -> Result<PathBuf, String> {
        match &g.folder {
            Some(f) if f.is_dir() => Ok(f.clone()),
            Some(f) => Err(format!("{}: {}", f.display(), tr("ingen sådan mapp", "no such folder"))),
            None => {
                let f = self.group_folder(&g.id).join("files");
                fs::create_dir_all(&f).map_err(|e| format!("{}: {e}", f.display()))?;
                Ok(f.canonicalize().unwrap_or(f))
            }
        }
    }

    /// The folder for the work on an issue. In a git project it is a working
    /// tree with a branch of its own, so that many can work at the same time.
    pub(super) fn place_for(&self, group: &str, number: u32) -> Result<PathBuf, String> {
        let b = self.board(group)?;
        let folder = self.group_place(&b.group)?;
        let Some(i) = b.issue(number).filter(|i| b.group.trees && i.number > 0) else { return Ok(folder) };
        // Without a commit there is nothing to branch from.
        let (Ok(top), Ok(_)) = (git(&folder, &["rev-parse", "--show-toplevel"]), git(&folder, &["rev-parse", "--verify", "HEAD"])) else {
            return Ok(folder);
        };
        let top = PathBuf::from(top);
        let inside = folder.canonicalize().ok().and_then(|f| Some(f.strip_prefix(top.canonicalize().ok()?).ok()?.to_path_buf())).unwrap_or_default();
        let tree = self.group_folder(group).join("trees").join(number.to_string());
        let place = tree.join(&inside);
        if tree.join(".git").exists() {
            return Ok(place);
        }
        let words: String = id_from(&i.title).chars().take(40).collect();
        let branch = i.branch.clone().unwrap_or_else(|| format!("{}-{words}", b.name_of(number).to_lowercase()).trim_end_matches('-').to_string());
        let known = |n: &str| git(&top, &["rev-parse", "--verify", &format!("refs/heads/{n}")]).is_ok();
        let path = tree.to_string_lossy().into_owned();
        let _ = git(&top, &["worktree", "prune"]);
        if known(&branch) {
            git(&top, &["worktree", "add", &path, &branch])?;
        } else {
            // A part begins from what it is a part of.
            let from = i.parent.and_then(|p| b.issue(p)?.branch.clone()).filter(|p| known(p)).unwrap_or_else(|| "HEAD".into());
            git(&top, &["worktree", "add", "-b", &branch, &path, &from])?;
        }
        self.with_board(group, |b| {
            b.at(number)?.branch = Some(branch);
            Ok(())
        })?;
        Ok(place)
    }

    /// Take away the working tree of an issue that is closed. The branch stays,
    /// and so does a tree with something in it that is not committed.
    fn leave_tree(&self, b: &Board, i: &Issue) {
        let tree = self.group_folder(&b.group.id).join("trees").join(i.number.to_string());
        if tree.join(".git").exists()
            && let Ok(folder) = self.group_place(&b.group)
        {
            let _ = git(&folder, &["worktree", "remove", &tree.to_string_lossy()]);
        }
    }
}

impl Board {
    /// Whether someone would have something to do, were it not for the rest.
    fn due_if_awake(&self) -> bool {
        let mut b = self.clone();
        b.tally.turns = 0;
        b.group.members.iter().any(|m| b.due(m).is_some())
    }
}

fn git(folder: &Path, args: &[&str]) -> Result<String, String> {
    // The project's hooks are for the one who works in it.
    let done = Command::new("git").arg("-C").arg(folder).args(["-c", "core.hooksPath=/dev/null"]).args(args).stdin(Stdio::null()).output();
    let done = done.map_err(|e| format!("git: {e}"))?;
    if done.status.success() {
        return Ok(String::from_utf8_lossy(&done.stdout).trim().to_string());
    }
    Err(format!("git {}: {}", args[0], String::from_utf8_lossy(&done.stderr).trim()))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::bots::tests::{bot, home};

    /// Lea leads Ada and Bo.
    pub fn three() -> (tempfile::TempDir, Home, String) {
        let (dir, home) = home();
        for n in ["Lea", "Ada", "Bo"] {
            home.create(bot(n)).unwrap();
        }
        let members = ["lea", "ada", "bo"].map(String::from).to_vec();
        let g = home.create_group(Group { name: "Bygget".into(), members, lead: Some("lea".into()), ..Group::default() }).unwrap();
        (dir, home, g.id)
    }

    fn new(title: &str) -> Change {
        Change { title: Some(title.into()), ..Change::default() }
    }

    fn to(agent: &str) -> Change {
        Change { agent: Some(Some(agent.into())), ..Change::default() }
    }

    fn status(s: Status) -> Change {
        Change { status: Some(s), ..Change::default() }
    }

    fn me(a: &str) -> Who {
        Who::Agent(a.into())
    }

    #[test]
    fn made_and_found() {
        let (_dir, home, g) = three();
        assert_eq!((g.as_str(), home.board(&g).unwrap().group.key.as_str()), ("bygget", "BYGG"));
        assert_eq!(home.create_group(Group { name: "Bygget".into(), ..Group::default() }).unwrap().key, "BYGG2");
        assert!(home.create_group(Group { name: "X".into(), members: vec!["borta".into()], ..Group::default() }).is_err());
        assert_eq!(home.add_issue(&g, &Who::User, new("Ett")).unwrap(), 1);
        assert_eq!(home.find_issue("bygg-1").unwrap().1, 1);
        assert_eq!(home.find_issue("BYGG").unwrap().1, 0);
        for no in ["BYGG-2", "X-1", "BYGG-x", ""] {
            assert!(home.find_issue(no).is_err(), "{no}");
        }
        assert!(home.board("../agents").is_err());
        // A broken issue is not written over.
        std::fs::write(home.groups().join("bygget/issues/000002.json"), "{").unwrap();
        assert!(home.add_issue(&g, &Who::User, new("Två")).is_err());
    }

    #[test]
    fn names_with_an_at() {
        assert_eq!(called("@Ada, se hit (@bo) a@lea.se @Bo-2. @"), ["ada", "bo", "bo-2"]);
        assert_eq!(called("@Morgonläsaren!"), ["morgonlasaren"]);
    }

    #[test]
    fn an_issue_wakes_the_one_who_has_it() {
        let (_dir, home, g) = three();
        // What nobody is given goes to the one who leads.
        home.add_issue(&g, &Who::User, new("Ett")).unwrap();
        home.add_issue(&g, &Who::User, Change { agent: Some(Some("ada".into())), ..new("Två") }).unwrap();
        home.add_issue(&g, &Who::User, Change { agent: Some(Some("ada".into())), status: Some(Status::Backlog), ..new("Tre") }).unwrap();
        home.add_issue(&g, &Who::User, Change { agent: Some(Some("bo".into())), after: Some(vec![2]), ..new("Fyra") }).unwrap();
        let due = |a: &str| home.board(&g).unwrap().due(a);
        assert_eq!((due("lea"), due("ada"), due("bo"), due("x")), (Some(1), Some(2), None, None));
        let c = home.claim(&g, "ada").unwrap();
        assert_eq!((c.on.as_str(), c.own, c.title.as_str()), ("BYGG-2", true, "BYGG-2 Två"));
        assert_eq!((due("ada"), home.claim(&g, "ada")), (None, None));
        let text = home.began(&c, "ada", "s1").unwrap();
        assert!(text.contains("# BYGG-2 Två") && text.contains("Made by: user"), "{text}");
        // What the user asked for is for the user to look at.
        assert!(home.ended(&c, "ada", &End::Said("Klart här".into()), "s1").unwrap());
        let i = home.board(&g).unwrap().issue(2).unwrap().clone();
        assert_eq!((i.status, i.news, i.comments[0].text.as_str(), i.comments[0].session.as_deref()), (Status::Review, true, "Klart här", Some("s1")));
        assert_eq!(due("bo"), None);
        home.change_issue(&g, 2, &Who::User, status(Status::Done)).unwrap();
        assert_eq!(due("bo"), Some(4));
        // A word from the user wakes it again, and it reads only what is new.
        home.say(&g, 2, &Who::User, "Gör om det").unwrap();
        let c = home.claim(&g, "ada").unwrap();
        let text = home.began(&c, "ada", "s1").unwrap();
        assert!(text.contains("Gör om det") && !text.contains("Klart här"), "{text}");
        assert!(home.began(&c, "ada", "s2").unwrap().contains("Klart här"));
        // Paused, or without members, nobody is woken.
        home.with_board(&g, |b| { b.group.paused = true; Ok(()) }).unwrap();
        assert_eq!(due("lea"), None);
    }

    #[test]
    fn parts_come_together() {
        let (_dir, home, g) = three();
        home.add_issue(&g, &Who::User, new("Allt")).unwrap();
        let lead = home.claim(&g, "lea").unwrap();
        let part = |t: &str, a: &str| home.add_issue(&g, &me("lea"), Change { agent: Some(Some(a.into())), parent: Some(Some(1)), ..new(t) }).unwrap();
        assert_eq!((part("Del a", "ada"), part("Del b", "bo")), (2, 3));
        // It has ended its turn, but the issue goes on.
        assert!(!home.ended(&lead, "lea", &End::Said("Har delat upp det".into()), "s").unwrap());
        let look = || home.board(&g).unwrap();
        assert_eq!(look().issue(1).unwrap().status, Status::Doing);
        let (a, b) = (home.claim(&g, "ada").unwrap(), home.claim(&g, "bo").unwrap());
        assert!(!home.ended(&a, "ada", &End::Said("a klar".into()), "s").unwrap());
        assert_eq!((look().issue(2).unwrap().status, look().due("lea")), (Status::Done, None));
        // The agent says for itself how it went, and is heard once.
        home.change_issue(&g, 3, &me("bo"), status(Status::Review)).unwrap();
        assert_eq!(look().due("lea"), None);
        home.ended(&b, "bo", &End::Said("b klar".into()), "s").unwrap();
        assert_eq!((look().issue(3).unwrap().status, look().due("lea")), (Status::Review, Some(1)));
        let lead = home.claim(&g, "lea").unwrap();
        let text = home.began(&lead, "lea", "s").unwrap();
        assert_eq!((text.matches("a klar").count(), text.matches("b klar").count()), (1, 1), "{text}");
        // Its own word does not make it done: that is for the user.
        home.change_issue(&g, 1, &me("lea"), status(Status::Done)).unwrap();
        assert!(home.ended(&lead, "lea", &End::Quiet, "s").unwrap());
        assert_eq!(look().issue(1).unwrap().status, Status::Review);
    }

    #[test]
    fn a_part_that_stops_is_told_of() {
        let (_dir, home, g) = three();
        home.add_issue(&g, &Who::User, new("Allt")).unwrap();
        let lead = home.claim(&g, "lea").unwrap();
        home.add_issue(&g, &me("lea"), Change { agent: Some(Some("ada".into())), parent: Some(Some(1)), ..new("Del") }).unwrap();
        home.ended(&lead, "lea", &End::Quiet, "s").unwrap();
        let a = home.claim(&g, "ada").unwrap();
        // The one who leads takes care of it, and not the user.
        assert!(!home.ended(&a, "ada", &End::Failed("nätet".into()), "s").unwrap());
        let b = home.board(&g).unwrap();
        assert_eq!((b.issue(2).unwrap().status, b.due("lea")), (Status::Waiting, Some(1)));
        // Given to another one, it begins anew.
        home.change_issue(&g, 2, &me("lea"), to("bo")).unwrap();
        assert_eq!(home.board(&g).unwrap().due("bo"), Some(2));
        // The user stops the whole: then it is not told on.
        let b = home.claim(&g, "bo").unwrap();
        assert!(!home.ended(&b, "bo", &End::Stopped, "s").unwrap());
    }

    #[test]
    fn the_chat_and_calls() {
        let (_dir, home, g) = three();
        let due = |n: u32| -> Vec<&str> {
            let b = home.board(&g).unwrap();
            ["lea", "ada", "bo"].into_iter().filter(|a| b.issue(n).unwrap().wakes.iter().any(|w| w == a)).collect()
        };
        home.say(&g, 0, &Who::User, "Hej").unwrap();
        assert_eq!(due(0), ["lea"]);
        home.say(&g, 0, &Who::User, "@alla: hej").unwrap();
        assert_eq!(due(0), ["lea", "ada", "bo"]);
        let c = home.claim(&g, "ada").unwrap();
        assert_eq!((c.on.as_str(), c.own), ("BYGG", false));
        // An agent calls for one at a time, and not for itself.
        for a in ["lea", "bo"] {
            home.claim(&g, a).unwrap();
        }
        assert!(!home.say(&g, 0, &me("ada"), "@all @ada hej").unwrap());
        assert!(due(0).is_empty());
        assert!(home.say(&g, 0, &me("ada"), "@bo och @user, se här").unwrap());
        assert_eq!(due(0), ["bo"]);
        assert!(home.board(&g).unwrap().chat.news);
        assert!(home.say(&g, 0, &Who::User, "  ").is_err());
        home.saw(&g, 0).unwrap();
        assert!(!home.board(&g).unwrap().chat.news);
    }

    #[test]
    fn it_rests_when_the_user_is_silent() {
        let (_dir, home, g) = three();
        home.with_board(&g, |b| { b.group.turns = 3; Ok(()) }).unwrap();
        home.say(&g, 0, &Who::User, "@ada börja").unwrap();
        for (a, b) in [("ada", "bo"), ("bo", "ada"), ("ada", "bo")] {
            let c = home.claim(&g, a).unwrap();
            home.ended(&c, a, &End::Said(format!("@{b} din tur")), "s").unwrap();
        }
        assert_eq!(home.claim(&g, "bo"), None);
        let b = home.board(&g).unwrap();
        assert!(b.rests() && b.chat.news && b.chat.comments.last().unwrap().by == Who::Board);
        home.go_on(&g).unwrap();
        assert!(home.claim(&g, "bo").is_some());
    }

    #[test]
    fn what_cannot_be() {
        let (_dir, home, g) = three();
        for t in ["Ett", "Två", "Tre"] {
            home.add_issue(&g, &Who::User, new(t)).unwrap();
        }
        let change = |n, c| home.change_issue(&g, n, &Who::User, c);
        change(2, Change { after: Some(vec![1]), ..Change::default() }).unwrap();
        for (n, c) in [
            (1, Change { after: Some(vec![2]), ..Change::default() }),
            (1, Change { after: Some(vec![1]), ..Change::default() }),
            // A part cannot wait for what it is a part of.
            (1, Change { parent: Some(Some(2)), after: Some(vec![2]), ..Change::default() }),
            (1, Change { parent: Some(Some(1)), ..Change::default() }),
            (1, Change { after: Some(vec![9]), ..Change::default() }),
            (1, to("borta")),
            (1, new(" ")),
            (0, new("Chatt")),
            (9, new("Nio")),
        ] {
            let was = home.board(&g).unwrap();
            assert!(change(n, c.clone()).is_err(), "{n} {c:?}");
            assert_eq!(home.board(&g).unwrap(), was);
        }
        assert!(home.add_issue(&g, &Who::User, Change::default()).is_err());
        assert_eq!(home.add_issue(&g, &Who::User, new("Fyra")).unwrap(), 4);
    }

    #[test]
    fn cut_off_in_the_middle() {
        let (_dir, home, g) = three();
        home.add_issue(&g, &Who::User, new("Ett")).unwrap();
        for _ in 1..TRIES {
            home.claim(&g, "lea").unwrap();
            home.tidy_groups();
            assert_eq!(home.board(&g).unwrap().due("lea"), Some(1));
        }
        home.claim(&g, "lea").unwrap();
        home.tidy_groups();
        let b = home.board(&g).unwrap();
        assert_eq!((b.due("lea"), b.issue(1).unwrap().status, b.issue(1).unwrap().news), (None, Status::Waiting, true));
    }

    #[test]
    fn an_agent_that_is_gone() {
        let (_dir, home, g) = three();
        home.add_issue(&g, &Who::User, new("Ett")).unwrap();
        assert!(home.brief(&home.load("lea").unwrap()).contains("You answer for the whole"));
        assert!(home.brief(&home.load("ada").unwrap()).contains("- lea: Lea, leads the group"));
        home.delete("lea").unwrap();
        let b = home.board(&g).unwrap();
        assert_eq!((b.group.members.len(), b.group.lead, b.issues[0].agent.clone()), (2, None, None));
        home.delete_group(&g).unwrap();
        assert!(home.boards().is_empty() && !home.brief(&home.load("ada").unwrap()).contains("group"));
    }

    #[test]
    fn a_tree_for_each_issue() {
        let (dir, home, g) = three();
        let project = dir.path().join("project");
        fs::create_dir_all(project.join("app")).unwrap();
        let run = |at: &Path, args: &[&str]| git(at, &[&["-c", "user.name=T", "-c", "user.email=t@example.com"], args].concat()).unwrap();
        run(&project, &["init", "-q", "-b", "main"]);
        home.with_board(&g, |b| { b.group.folder = Some(project.join("app")); Ok(()) }).unwrap();
        home.add_issue(&g, &Who::User, new("Allt på en gång")).unwrap();
        // Nothing to branch from yet.
        assert_eq!(home.place_for(&g, 1).unwrap(), project.join("app"));
        fs::write(project.join("app/a"), "1").unwrap();
        run(&project, &["add", "."]);
        run(&project, &["commit", "-qm", "a"]);
        assert_eq!(home.place_for(&g, 0).unwrap(), project.join("app"));

        let whole = home.place_for(&g, 1).unwrap();
        assert!(whole.ends_with("trees/1/app") && whole.join("a").exists());
        assert_eq!(home.place_for(&g, 1).unwrap(), whole);
        assert_eq!(home.board(&g).unwrap().issue(1).unwrap().branch.as_deref(), Some("bygg-1-allt-pa-en-gang"));
        fs::write(whole.join("b"), "2").unwrap();
        run(&whole, &["add", "."]);
        run(&whole, &["commit", "-qm", "b"]);
        // A part begins where the whole is.
        home.add_issue(&g, &me("lea"), Change { parent: Some(Some(1)), ..new("Del") }).unwrap();
        let part = home.place_for(&g, 2).unwrap();
        assert!(part.join("b").exists() && !project.join("app/b").exists());

        // Closed: the tree goes and the branch stays, but not what is not saved.
        fs::write(part.join("c"), "3").unwrap();
        for n in [1, 2] {
            home.change_issue(&g, n, &Who::User, status(Status::Done)).unwrap();
        }
        assert!(!whole.exists() && part.exists());
        run(&project, &["rev-parse", "--verify", "bygg-1-allt-pa-en-gang"]);
        assert!(home.delete_group(&g).is_err());
        // It comes back when it is taken up again.
        assert!(home.place_for(&g, 1).unwrap().join("b").exists());
    }
}
