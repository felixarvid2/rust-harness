//! The groups in the window: all of them, and for each its board, its chat and
//! its settings. An issue has a page of its own with its thread. As with the
//! agents, what is shown is what the files say.

use std::collections::HashMap;

use cosmic::{
    Task,
    iced::{Alignment, Color, Length, core::text::Wrapping, widget::row},
    widget::{column, container, markdown, space, text, text_editor, text_input},
};
use loriner_core::{
    bots::{
        groups::{Board, Change, Comment, Issue, Status, Who},
        Waiting, ideas,
        linear::{self, Seat},
        spoken,
    },
    paths, session,
    words::tr,
};

use crate::{
    agents::{self, Lines, Page, Seen, about, area, field, named, switch, waiting},
    app::{App, Message as All, pick},
    chat::written,
    icons::{Icon, colored, icon},
    style::*,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Board,
    Chat,
    Settings,
}

impl Part {
    const ALL: [Part; 3] = [Part::Board, Part::Chat, Part::Settings];

    fn name(self) -> (Icon, &'static str) {
        match self {
            Part::Board => (Icon::Steps, tr("Tavla", "Board")),
            Part::Chat => (Icon::Pencil, tr("Chatt", "Chat")),
            Part::Settings => (Icon::Sliders, tr("Inställningar", "Settings")),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    New(&'static str),
    Pause(bool),
    GoOn,
    // a new issue
    Write(text_editor::Action),
    To(String),
    Add,
    Old,
    // the issue or the chat on the screen
    Say(text_editor::Action),
    Call(String),
    Send,
    Status(Status),
    Give(Option<String>),
    Edit(bool),
    Title(String),
    Text(text_editor::Action),
    SaveIssue,
    // the settings, until they are saved
    Name(String),
    About(text_editor::Action),
    Folder(String),
    Browse,
    Turns(String),
    Save,
    Undo,
    // what holds at once
    Trees(bool),
    Member(String, bool),
    Lead(String),
    Another(String),
    Seat(Option<String>),
    ClientId(String),
    Secret(String),
    Connect,
    Connected(Result<Seat, String>),
    Disconnect(String),
    Delete(bool),
    ReallyDelete,
}

impl From<Message> for All {
    fn from(m: Message) -> All {
        All::Groups(m)
    }
}

struct Draft {
    name: String,
    about: text_editor::Content,
    folder: String,
    turns: String,
}

impl Draft {
    fn of(b: &Board) -> Self {
        let g = &b.group;
        Self {
            name: g.name.clone(),
            about: text_editor::Content::with_text(&g.about),
            folder: g.folder.as_deref().map(paths::short).unwrap_or_default(),
            turns: g.turns.to_string(),
        }
    }

    fn put(&self, b: &Board) -> Result<loriner_core::bots::groups::Group, String> {
        let mut g = b.group.clone();
        g.name = self.name.trim().into();
        if g.name.is_empty() {
            return Err(tr("gruppen behöver ett namn", "the group needs a name").into());
        }
        g.about = self.about.text().trim().into();
        g.folder = match self.folder.trim() {
            "" => None,
            f => {
                let f = paths::expand(f);
                if !f.is_dir() {
                    return Err(format!("{}: {}", f.display(), tr("ingen sådan mapp", "no such folder")));
                }
                Some(f.canonicalize().unwrap_or(f))
            }
        };
        g.turns = self.turns.trim().parse().ok().filter(|n| *n > 0).ok_or(tr("ett heltal behövs", "a whole number is needed"))?;
        Ok(g)
    }
}

/// The app in Linear that is being connected.
#[derive(Default)]
struct Key {
    agent: String,
    id: String,
    secret: String,
    busy: bool,
}

/// A thread as it is drawn, made anew when there is more in it.
#[derive(Default)]
struct Thread {
    of: Option<(String, u32)>,
    body: String,
    text: markdown::Content,
    comments: Vec<(String, markdown::Content)>,
}

#[derive(Default)]
pub struct Groups {
    pub boards: Vec<Board>,
    broken: Vec<String>,
    seats: HashMap<String, Seat>,
    new: text_editor::Content,
    to: Option<String>,
    old: bool,
    say: text_editor::Content,
    edit: Option<(String, text_editor::Content)>,
    draft: Option<Draft>,
    key: Option<Key>,
    deleting: bool,
    thread: Thread,
}

impl Groups {
    pub fn get(&self, id: &str) -> Option<&Board> {
        self.boards.iter().find(|b| b.group.id == id)
    }

    /// Read everything anew. What is written and not saved stays.
    pub fn read(&mut self, home: &loriner_core::bots::Home, page: &mut Option<Page>) {
        let kept = self.edited(page);
        self.boards.clear();
        self.broken.clear();
        for b in home.boards() {
            match b {
                Ok(b) => self.boards.push(b),
                Err(e) => self.broken.push(e),
            }
        }
        let gone = match page {
            Some(Page::Group(id, _)) => self.get(id).is_none(),
            Some(Page::Issue(id, n)) => self.get(id).and_then(|b| b.issue(*n)).is_none(),
            _ => false,
        };
        if gone {
            *page = Some(Page::Groups);
        }
        let on = match page {
            Some(Page::Group(id, Part::Chat)) => Some((id.clone(), 0)),
            Some(Page::Issue(id, n)) => Some((id.clone(), *n)),
            _ => None,
        };
        let board = page.as_ref().and_then(Page::group).and_then(|id| self.get(id)).cloned();
        if let Some(b) = &board {
            if !kept {
                self.draft = Some(Draft::of(b));
            }
            self.seats = b.group.members.iter().filter_map(|m| Some((m.clone(), home.seat(m)?))).collect();
        }
        let issue = on.as_ref().and_then(|(_, n)| board.as_ref()?.issue(*n));
        let Some(i) = issue else {
            self.thread = Thread::default();
            return;
        };
        if self.thread.of != on {
            self.thread = Thread { of: on, ..Thread::default() };
        }
        let t = &mut self.thread;
        if t.body != i.text {
            t.body.clone_from(&i.text);
            t.text = markdown::Content::parse(&i.text);
        }
        let same = t.comments.iter().zip(&i.comments).take_while(|((old, _), new)| *old == new.text).count();
        t.comments.truncate(same);
        t.comments.extend(i.comments[same..].iter().map(|c| (c.text.clone(), markdown::Content::parse(&c.text))));
    }

    fn edited(&self, page: &Option<Page>) -> bool {
        match (&self.draft, page.as_ref().and_then(Page::group).and_then(|id| self.get(id))) {
            (Some(d), Some(b)) => d.put(b).as_ref() != Ok(&b.group),
            _ => false,
        }
    }

    /// Another page: what was written on the old one is not for this.
    pub fn turned(&mut self) {
        (self.say, self.new) = Default::default();
        (self.to, self.edit, self.draft, self.key) = (None, None, None, None);
        (self.old, self.deleting) = (false, false);
    }
}

impl Page {
    pub fn group(&self) -> Option<&str> {
        match self {
            Page::Group(id, _) | Page::Issue(id, _) => Some(id),
            _ => None,
        }
    }
}

impl App {
    pub fn update_groups(&mut self, m: Message) -> Task<All> {
        let home = self.agents.home.clone();
        if let Message::New(idea) = m {
            match ideas::found(&home, idea, |_, _| {}) {
                Ok(g) => {
                    self.list();
                    return self.update_agents(agents::Message::Show(Some(Page::Group(g.id, Part::Settings))));
                }
                Err(e) => self.problem = Some(e),
            }
            return Task::none();
        }
        let Some(page) = self.agents.page.clone() else { return Task::none() };
        let Some(id) = page.group().map(str::to_string) else { return Task::none() };
        let number = if let Page::Issue(_, n) = page { n } else { 0 };
        let user = Who::User;
        let g = &mut self.agents.groups;
        let change = |c: Change| home.change_issue(&id, number, &Who::User, c);
        let group = |f: &mut dyn FnMut(&mut loriner_core::bots::groups::Group)| {
            home.with_board(&id, |b| {
                f(&mut b.group);
                Ok(())
            })
        };
        let done = match m {
            Message::New(_) => Ok(()),
            Message::Pause(on) => group(&mut |g| g.paused = on),
            Message::GoOn => home.go_on(&id),
            Message::Write(a) => {
                g.new.perform(a);
                return Task::none();
            }
            Message::To(a) => {
                g.to = (g.to.as_ref() != Some(&a)).then_some(a);
                return Task::none();
            }
            Message::Add => {
                let text = g.new.text();
                let (title, rest) = text.trim().split_once('\n').unwrap_or((text.trim(), ""));
                if title.is_empty() {
                    return Task::none();
                }
                let c = Change { title: Some(title.into()), text: Some(rest.trim().into()), agent: g.to.clone().map(Some), ..Change::default() };
                home.add_issue(&id, &user, c).map(|_| {
                    g.new = text_editor::Content::new();
                    g.to = None;
                })
            }
            Message::Old => {
                g.old = !g.old;
                return Task::none();
            }
            Message::Say(a) => {
                g.say.perform(a);
                return Task::none();
            }
            Message::Call(a) => {
                let at = format!("@{a} ");
                g.say.perform(text_editor::Action::Edit(text_editor::Edit::Paste(at.into())));
                return Task::none();
            }
            Message::Send => {
                let text = g.say.text();
                if text.trim().is_empty() {
                    return Task::none();
                }
                home.say(&id, number, &user, &text).map(|_| g.say = text_editor::Content::new())
            }
            Message::Status(s) => change(Change { status: Some(s), ..Change::default() }),
            Message::Give(a) => change(Change { agent: Some(a), ..Change::default() }),
            Message::Edit(on) => {
                let i = g.get(&id).and_then(|b| b.issue(number)).filter(|_| on);
                g.edit = i.map(|i| (i.title.clone(), text_editor::Content::with_text(&i.text)));
                return Task::none();
            }
            Message::Title(t) => {
                if let Some(e) = &mut g.edit {
                    e.0 = t;
                }
                return Task::none();
            }
            Message::Text(a) => {
                if let Some(e) = &mut g.edit {
                    e.1.perform(a);
                }
                return Task::none();
            }
            Message::SaveIssue => {
                let Some((title, text)) = &g.edit else { return Task::none() };
                change(Change { title: Some(title.clone()), text: Some(text.text().trim().into()), ..Change::default() }).map(|()| g.edit = None)
            }
            Message::Undo => {
                g.draft = None;
                Ok(())
            }
            Message::Save => {
                let new = g.draft.as_ref().zip(g.get(&id)).map(|(d, b)| d.put(b));
                match new {
                    Some(Ok(new)) => home
                        .with_board(&id, |b| {
                            // What holds at once may have been changed meanwhile.
                            (b.group.name, b.group.about, b.group.folder, b.group.turns) = (new.name, new.about, new.folder, new.turns);
                            Ok(())
                        })
                        .map(|()| g.draft = None),
                    Some(Err(e)) => Err(e),
                    None => Ok(()),
                }
            }
            Message::Browse => {
                return cosmic::task::future(async {
                    match pick(tr("Välj en mapp", "Choose a folder"), true).await {
                        Ok(f) => f.first().map_or(All::None, |f| Message::Folder(paths::short(f)).into()),
                        Err(e) => All::Toast(e),
                    }
                });
            }
            Message::Trees(on) => group(&mut |g| g.trees = on),
            Message::Member(a, on) => group(&mut |g| {
                g.members.retain(|m| *m != a);
                if on {
                    g.members.push(a.clone());
                }
                let lead = g.lead.clone().filter(|l| g.members.contains(l));
                g.lead = lead.or_else(|| g.members.first().cloned());
            }),
            Message::Lead(a) => group(&mut |g| g.lead = (g.lead.as_ref() != Some(&a)).then(|| a.clone())),
            Message::Another(a) => home.another(&a).and_then(|b| group(&mut |g| g.members.push(b.id.clone()))),
            Message::Seat(a) => {
                g.key = a.map(|agent| Key { agent, ..Key::default() });
                return Task::none();
            }
            Message::Connect => {
                let Some(k) = &mut g.key else { return Task::none() };
                k.busy = true;
                self.problem = None;
                let (agent, client, secret) = (k.agent.clone(), k.id.clone(), k.secret.clone());
                return cosmic::task::future(async move { All::from(Message::Connected(linear::connect(&home, &agent, &client, &secret).await)) });
            }
            Message::Connected(Ok(s)) => {
                g.key = None;
                self.list();
                return self.toast(format!("{} {} ({})", tr("Ansluten till Linear som", "Connected to Linear as"), s.name, s.workspace));
            }
            Message::Connected(Err(e)) => {
                if let Some(k) = &mut g.key {
                    k.busy = false;
                }
                Err(e)
            }
            Message::Disconnect(a) => linear::disconnect(&home, &a),
            Message::Delete(ask) => {
                g.deleting = ask;
                return Task::none();
            }
            Message::ReallyDelete => home.delete_group(&id).map(|()| self.agents.page = Some(Page::Groups)),
            Message::Name(_) | Message::About(_) | Message::Folder(_) | Message::Turns(_) | Message::ClientId(_) | Message::Secret(_) => {
                match (m, &mut g.draft, &mut g.key) {
                    (Message::Name(t), Some(d), _) => d.name = t,
                    (Message::About(a), Some(d), _) => d.about.perform(a),
                    (Message::Folder(t), Some(d), _) => d.folder = t,
                    (Message::Turns(t), Some(d), _) => d.turns = t,
                    (Message::ClientId(t), _, Some(k)) => k.id = t,
                    (Message::Secret(t), _, Some(k)) => k.secret = t,
                    _ => {}
                }
                return Task::none();
            }
        };
        self.problem = done.err();
        self.list();
        Task::none()
    }

    /// An issue or a chat is on the screen, so it is not news any more.
    pub fn saw_issue(&mut self) {
        let Some((id, n)) = self.agents.groups.thread.of.clone() else { return };
        if self.agents.groups.get(&id).and_then(|b| b.issue(n)).is_some_and(|i| i.news) {
            let _ = self.agents.home.saw(&id, n);
        }
    }
}

// --- how it looks -----------------------------------------------------------------

fn go(page: Page) -> All {
    agents::say(agents::Message::Show(Some(page)))
}

fn color(s: Status) -> Paint {
    match s {
        Status::Backlog | Status::Canceled => |t| shade(t, 0.35),
        Status::Todo => soft_ink,
        Status::Doing => accent,
        Status::Waiting => warn,
        Status::Review | Status::Done => good,
    }
}

fn mark<'a>(i: &Issue) -> El<'a> {
    let c = color(i.status);
    match i.status {
        _ if !i.working.is_empty() => dot(10.0, accent),
        Status::Done => colored(Icon::Check, 15, c).into(),
        Status::Canceled => colored(Icon::Cross, 14, c).into(),
        Status::Waiting => colored(Icon::Alert, 15, c).into(),
        // A ring that is not filled has nothing done in it.
        s => container(space::horizontal().width(9)).height(9).width(9).class(lined(if s == Status::Review { good } else { |t| shade(t, 0.0) }, c, 5.0)).into(),
    }
}

/// So many of the group's members are at work.
fn at_work(b: &Board) -> usize {
    b.group.members.iter().filter(|m| b.issues.iter().chain([&b.chat]).any(|i| i.working.contains(m))).count()
}

fn news(b: &Board) -> usize {
    b.issues.iter().chain([&b.chat]).filter(|i| i.news).count()
}

fn sign_of<'a>(a: &App, b: &Board) -> Option<El<'a>> {
    Some(if b.issues.iter().any(|i| i.status == Status::Waiting) || asks(a, b, None).next().is_some() {
        dot(8.0, warn)
    } else if at_work(b) > 0 {
        dot(8.0, accent)
    } else if news(b) > 0 {
        dot(8.0, good)
    } else if b.group.paused || b.rests() {
        colored(Icon::Pause, 13, soft_ink).into()
    } else {
        return None;
    })
}

fn state(b: &Board) -> String {
    let count = |s: Status| b.issues.iter().filter(|i| i.status == s).count();
    let mut all = Vec::new();
    if b.group.paused {
        all.push(tr("pausad", "paused").to_string());
    } else if b.rests() {
        all.push(tr("vilar tills du säger till", "rests until you say so").to_string());
    }
    for (n, one) in [
        (at_work(b), tr("arbetar", "working")),
        (count(Status::Waiting), tr("väntar på dig", "waiting for you")),
        (count(Status::Review), tr("att granska", "to review")),
        (count(Status::Todo), tr("på tur", "in turn")),
    ] {
        if n > 0 {
            all.push(format!("{n} {one}"));
        }
    }
    if all.is_empty() { tr("Allt är gjort", "All is done").into() } else { all.join("  ·  ") }
}

/// Faces that overlap no more than they have to: the first ones and how many more.
fn faces<'a>(a: &App, b: &Board, size: f32) -> El<'a> {
    let mut line = row![].spacing(3).align_y(Alignment::Center);
    for m in b.group.members.iter().take(5) {
        line = line.push(agent_face(name(a, m), size));
    }
    if b.group.members.len() > 5 {
        line = line.push(soft(format!("+{}", b.group.members.len() - 5)));
    }
    line.into()
}

fn name<'a>(a: &'a App, id: &'a str) -> &'a str {
    a.agents.get(id).map_or(id, |s| s.bot.name.as_str())
}

pub fn title<'a>(a: &'a App, page: &'a Page) -> Option<&'a str> {
    match page {
        Page::Groups => Some(tr("Grupper", "Groups")),
        Page::Group(id, _) => a.agents.groups.get(id).map(|b| b.group.name.as_str()),
        Page::Issue(id, n) => a.agents.groups.get(id)?.issue(*n).map(|i| i.title.as_str()),
        _ => None,
    }
}

pub fn view<'a>(a: &'a App, page: &'a Page, all: Lines<'a>) -> Lines<'a> {
    match page {
        Page::Group(id, part) => match a.agents.groups.get(id) {
            Some(b) => one_of_them(a, b, *part, all),
            None => all,
        },
        Page::Issue(id, n) => match a.agents.groups.get(id).and_then(|b| Some((b, b.issue(*n)?))) {
            Some((b, i)) => issue(a, b, i, all),
            None => all,
        },
        _ => everyone(a, all),
    }
}

fn everyone<'a>(a: &'a App, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents.groups;
    all = all.push(text::title3(tr("Grupper", "Groups"))).push(about(tr(
        "Agenter som arbetar tillsammans. Skriv ett ärende på tavlan och ge det till en av dem, eller till den som leder. De arbetar samtidigt, delar upp arbetet och ropar på varandra med @.",
        "Agents that work together. Write an issue on the board and give it to one of them, or to the one who leads. They work at the same time, split the work and call for each other with @.",
    )));
    for e in &g.broken {
        all = all.push(card(row![colored(Icon::Alert, 18, bad), text::body(e.as_str()).wrapping(Wrapping::WordOrGlyph).width(Length::Fill)].spacing(10)));
    }
    for b in &g.boards {
        let mut name = row![text::heading(b.group.name.as_str())].spacing(8).align_y(Alignment::Center);
        if let Some(s) = sign_of(a, b) {
            name = name.push(s);
        }
        if news(b) > 0 {
            name = name.push(painted(text::caption(format!("{} {}", news(b), tr("nya", "new"))), in_good));
        }
        let words = column![name, one(soft(state(b)))].spacing(2).width(Length::Fill);
        let inside = row![words, faces(a, b, 24.0), icon(Icon::Right, 16)].spacing(14).align_y(Alignment::Center);
        let look = Look { rest: raised, over: |t| shade(t, 0.12), ink, radius: 14.0 };
        all = all.push(press(inside, look, go(Page::Group(b.group.id.clone(), Part::Board))).padding([12, 16]).width(Length::Fill));
    }
    all = all.push(container(text::heading(tr("Skapa en grupp", "Make a group"))).padding([10, 2, 0, 2]));
    for id in ideas::GROUPS {
        let Some((group, bots)) = ideas::group(id) else { continue };
        let (i, what) = match id {
            "build" => (Icon::Wrench, tr("En ledare och tre byggare. I ett git-projekt får varje ärende en egen gren.", "A lead and three builders. In a git project each issue gets a branch of its own.")),
            "study" => (Icon::Search, tr("En redaktör och tre sökare som läser var sin del av nätet.", "An editor and three searchers who each read their part of the net.")),
            _ => (Icon::Plus, tr("Välj själv vilka agenter som är med", "Choose for yourself which agents are in it")),
        };
        let mut line = row![colored(i, 18, accent), column![text::heading(group.name), soft(what).wrapping(Wrapping::WordOrGlyph)].spacing(3).width(Length::Fill)].spacing(12).align_y(Alignment::Center);
        for b in &bots {
            line = line.push(agent_face(&b.name, 22.0));
        }
        let look = Look { rest: raised, over: |t| shade(t, 0.12), ink, radius: 14.0 };
        all = all.push(press(line, look, All::from(Message::New(id))).padding([13, 15]).width(Length::Fill));
    }
    all
}

/// Those in the group who ask for something about its work, or about one issue.
fn asks<'a>(a: &'a App, b: &'a Board, only: Option<u32>) -> impl Iterator<Item = (&'a Seen, &'a Waiting)> {
    let mine = move |s: &Seen, session: &str| {
        let on = s.done.iter().find(|m| m.id == session).and_then(|m| m.on.as_deref());
        on.is_some_and(|on| match only {
            Some(n) => on == b.name_of(n),
            None => on == b.group.key || on.strip_prefix(&b.group.key).is_some_and(|r| r.starts_with('-')),
        })
    };
    let members = b.group.members.iter().filter_map(|m| a.agents.get(m));
    members.flat_map(move |s| s.asks.iter().filter(move |w| mine(s, &w.session)).map(move |w| (s, w)))
}

fn one_of_them<'a>(a: &'a App, b: &'a Board, part: Part, mut all: Lines<'a>) -> Lines<'a> {
    let small = a.width < 700.0;
    let mut line = row![].spacing(7).align_y(Alignment::Center);
    if let Some(s) = sign_of(a, b) {
        line = line.push(s);
    }
    let words = column![text::title3(b.group.name.as_str()), line.push(one(soft(state(b))))].spacing(4).width(Length::Fill);
    let button = if b.group.paused {
        word(Some(Icon::Play), tr("Väck", "Resume"), LIT, All::from(Message::Pause(false)))
    } else if b.rests() {
        word(Some(Icon::Play), tr("Fortsätt", "Go on"), LIT, All::from(Message::GoOn))
    } else {
        word(Some(Icon::Pause), tr("Pausa", "Pause"), NORMAL, All::from(Message::Pause(true)))
    };
    let mut top = row![words].spacing(14).align_y(Alignment::Center);
    if !small {
        top = top.push(faces(a, b, 28.0));
    }
    all = all.push(top.push(button));
    let mut parts = row![].spacing(6);
    for p in Part::ALL {
        let (i, name) = p.name();
        let mut inside = row![icon(i, 15), text::body(name)].spacing(7).height(Length::Fill).align_y(Alignment::Center);
        if p == Part::Chat && b.chat.news {
            inside = inside.push(dot(7.0, good));
        }
        parts = parts.push(press(inside, if p == part { CHOSEN } else { QUIET }, go(Page::Group(b.group.id.clone(), p))).padding([0, 12]).height(34));
    }
    all = all.push(parts);
    for (s, w) in asks(a, b, None) {
        all = all.push(waiting(s, w));
    }
    match part {
        Part::Board => board(a, b, all),
        Part::Chat => {
            if b.chat.comments.is_empty() {
                all = all.push(about(tr(
                    "Här pratar gruppen. Det du skriver går till den som leder, eller till den du nämner med @. Med @alla hör alla.",
                    "Here the group talks. What you write goes to the one who leads, or to the one you call with @. With @all everybody hears.",
                )));
            }
            under(a, b, &b.chat, all)
        }
        Part::Settings => settings(a, b, all),
    }
}

/// Everybody that something can be given to.
fn people<'a>(a: &'a App, b: &'a Board, on: Option<&str>, to: impl Fn(String) -> Message) -> cosmic::iced::widget::Row<'a, All, cosmic::Theme, cosmic::Renderer> {
    let mut line = row![].spacing(6);
    for m in &b.group.members {
        let inside = row![agent_face(name(a, m), 18.0), one(text::caption(name(a, m)))].spacing(7).align_y(Alignment::Center);
        line = line.push(press(inside, if on == Some(m.as_str()) { LIT } else { CHIP }, All::from(to(m.clone()))).padding([5, 10]));
    }
    line
}

fn board<'a>(a: &'a App, b: &'a Board, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents.groups;
    if b.group.members.is_empty() {
        return all.push(card(
            column![
                about(tr("Gruppen har inga medlemmar än. Välj dem under Inställningar.", "The group has no members yet. Choose them under Settings.")),
                row![word(Some(Icon::Person), tr("Välj medlemmar", "Choose members"), PRIMARY, go(Page::Group(b.group.id.clone(), Part::Settings)))],
            ]
            .spacing(10),
        ));
    }
    let ready = !g.new.text().trim().is_empty();
    let to = g.to.as_deref().or(b.group.lead.as_deref());
    let foot = row![
        container(people(a, b, to, Message::To).wrap()).width(Length::Fill),
        word(Some(Icon::Plus), tr("Lägg till", "Add"), PRIMARY, ready.then(|| All::from(Message::Add))),
    ]
    .spacing(10)
    .align_y(Alignment::End);
    all = all.push(card(
        column![area(&g.new, tr("Vad ska göras? Den första raden blir rubriken.", "What is to be done? The first line becomes the title."), 62.0, Message::Write), foot].spacing(10),
    ));
    for s in [Status::Waiting, Status::Review, Status::Doing, Status::Todo, Status::Backlog, Status::Done, Status::Canceled] {
        let mut some: Vec<&Issue> = b.issues.iter().filter(|i| i.status == s).collect();
        if some.is_empty() {
            continue;
        }
        let many = some.len();
        if s.closed() {
            some.reverse();
            if !g.old {
                some.truncate(if s == Status::Done { 5 } else { 0 });
            }
        }
        let mut head = row![text::heading(s.name()), soft(many.to_string())].spacing(8).align_y(Alignment::Center);
        if some.len() < many || (g.old && s.closed()) {
            head = head.push(press(text::caption(if g.old { tr("Visa färre", "Show fewer") } else { tr("Visa alla", "Show all") }), QUIET, All::from(Message::Old)).padding([3, 8]));
        }
        let mut list = column![container(head).padding([8, 12, 2, 12])].spacing(1);
        for i in some {
            list = list.push(line(a, b, i));
        }
        all = all.push(list);
    }
    if b.issues.is_empty() {
        all = all.push(container(about(tr("Inget på tavlan än.", "Nothing on the board yet."))).padding([6, 4]));
    }
    all
}

fn line<'a>(a: &'a App, b: &'a Board, i: &'a Issue) -> El<'a> {
    let title = text::body(i.title.as_str());
    let title = if i.news { title.font(cosmic::font::semibold()) } else { title };
    let mut inside = row![
        container(mark(i)).center(18),
        container(soft(b.name_of(i.number))).width(68),
        one(title).width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    let before = b.blockers(i);
    if !before.is_empty() && !i.status.closed() {
        inside = inside.push(soft(format!("{} {}", tr("efter", "after"), before.iter().map(|n| b.name_of(*n)).collect::<Vec<_>>().join(", "))));
    }
    let (all, closed) = b.children(i.number).fold((0, 0), |(n, c), p| (n + 1, c + usize::from(p.status.closed())));
    if all > 0 {
        inside = inside.push(tip(soft(format!("{closed}/{all}")), tr("Delar som är klara", "Parts that are done")));
    }
    if i.link.is_some() {
        inside = inside.push(tip(colored(Icon::Out, 14, soft_ink), tr("Från Linear", "From Linear")));
    }
    if i.news {
        inside = inside.push(dot(8.0, good));
    }
    inside = inside.push(soft(session::ago(i.updated)));
    inside = inside.push(match &i.agent {
        Some(m) => tip(agent_face(name(a, m), 20.0), name(a, m)),
        None => space::horizontal().width(20).into(),
    });
    press(inside, QUIET, go(Page::Issue(b.group.id.clone(), i.number))).padding([8, 12]).width(Length::Fill).into()
}

fn issue<'a>(a: &'a App, b: &'a Board, i: &'a Issue, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents.groups;
    let mut top = row![
        press(row![icon(Icon::Left, 14), text::body(b.group.name.as_str())].spacing(6).align_y(Alignment::Center), QUIET, go(Page::Group(b.group.id.clone(), Part::Board))).padding([5, 10]),
        soft(b.name_of(i.number)).width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if let Some(l) = &i.link {
        top = top.push(word(Some(Icon::Out), "Linear", QUIET, All::Link(l.url.clone())));
    }
    if g.edit.is_none() {
        top = top.push(sign(Icon::Pencil, tr("Ändra texten", "Change the text"), QUIET, All::from(Message::Edit(true))));
    }
    all = all.push(top);
    if let Some((title, body)) = &g.edit {
        all = all.push(card(
            column![
                field("", title, Message::Title),
                area(body, tr("Vad som ska göras, och hur man ser att det är gjort", "What is to be done, and how one sees that it is"), 120.0, Message::Text),
                row![
                    word(Some(Icon::Check), tr("Spara", "Save"), PRIMARY, (!title.trim().is_empty()).then(|| All::from(Message::SaveIssue))),
                    word(None, tr("Ångra", "Undo"), NORMAL, All::from(Message::Edit(false))),
                ]
                .spacing(8),
            ]
            .spacing(10),
        ));
    } else {
        all = all.push(text::title3(i.title.as_str()).wrapping(Wrapping::WordOrGlyph));
        if !i.text.is_empty() {
            all = all.push(written(&g.thread.text));
        }
    }
    let mut states = row![].spacing(6);
    for s in Status::ALL {
        let look = match s {
            _ if s != i.status => CHIP,
            Status::Waiting => WARY,
            _ => LIT,
        };
        states = states.push(press(text::caption(s.name()), look, All::from(Message::Status(s))).padding([5, 10]));
    }
    let nobody = press(text::caption(tr("Ingen", "Nobody")), if i.agent.is_none() { LIT } else { CHIP }, All::from(Message::Give(None))).padding([5, 10]);
    let who = people(a, b, i.agent.as_deref(), |m| Message::Give(Some(m))).push(nobody);
    all = all.push(card(column![states.wrap(), who.wrap()].spacing(10)));

    let link = |label: String, n: u32| -> El<'a> {
        press(text::body(label), QUIET, go(Page::Issue(b.group.id.clone(), n))).padding([4, 10]).into()
    };
    if let Some(p) = i.parent.and_then(|p| b.issue(p)) {
        all = all.push(link(format!("{} {} {}", tr("Del av", "Part of"), b.name_of(p.number), p.title), p.number));
    }
    for n in b.blockers(i) {
        if let Some(o) = b.issue(n) {
            all = all.push(link(format!("{} {} {}", tr("Väntar på", "Waits for"), b.name_of(n), o.title), n));
        }
    }
    if let Some(branch) = &i.branch {
        let line = row![soft(tr("Gren", "Branch")), container(mono(branch.as_str())).width(Length::Fill), sign(Icon::Copy, tr("Kopiera", "Copy"), QUIET, All::Copy(branch.clone()))];
        all = all.push(container(line.spacing(10).align_y(Alignment::Center)).padding([0, 10]));
    }
    let mut parts = column![].spacing(1);
    let mut any = false;
    for p in b.children(i.number) {
        any = true;
        parts = parts.push(line(a, b, p));
    }
    if any {
        all = all.push(column![container(text::heading(tr("Delar", "Parts"))).padding([4, 12]), parts]);
    }
    for (s, w) in asks(a, b, Some(i.number)) {
        all = all.push(waiting(s, w));
    }
    under(a, b, i, all)
}

/// The thread, and the field to write in.
fn under<'a>(a: &'a App, b: &'a Board, i: &'a Issue, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents.groups;
    for (c, (_, text)) in i.comments.iter().zip(&g.thread.comments) {
        all = all.push(comment(a, c, text));
    }
    for m in &i.working {
        let inside = row![
            agent_face(name(a, m), 24.0),
            text::body(format!("{} {}", name(a, m), tr("arbetar…", "is working…"))).width(Length::Fill),
        ];
        let inside = inside.push_maybe(a.agents.browsing.contains(m).then(|| {
            let session = i.talks.get(m).map(|t| t.session.clone());
            crate::browser::button(m, session)
        }));
        let inside = inside.push(word(Some(Icon::Stop), tr("Stoppa", "Stop"), NORMAL, agents::say(agents::Message::Stop(m.clone()))));
        let inside = inside.spacing(10).align_y(Alignment::Center);
        all = all.push(match i.talks.get(m) {
            Some(t) => press(inside, QUIET, All::Open(t.session.clone())).padding([6, 10]).width(Length::Fill).into(),
            None => El::from(container(inside).padding([6, 10])),
        });
    }
    for m in i.wakes.iter().filter(|m| !i.working.contains(m)) {
        all = all.push(container(soft(format!("{} {}", name(a, m), tr("läser det här så snart det går", "reads this as soon as it can")))).padding([0, 12]));
    }
    let ready = !g.say.text().trim().is_empty();
    let mut foot = row![container(people(a, b, None, Message::Call).wrap()).width(Length::Fill)].spacing(8).align_y(Alignment::End);
    foot = foot.push(word(Some(Icon::Up), tr("Skicka", "Send"), PRIMARY, ready.then(|| All::from(Message::Send))));
    if i.number > 0 && i.status == Status::Review {
        foot = foot.push(word(Some(Icon::Check), tr("Klart", "Done"), LIT, All::from(Message::Status(Status::Done))));
    }
    if i.number > 0 && i.status == Status::Waiting && i.agent.is_some() {
        foot = foot.push(word(Some(Icon::Again), tr("Försök igen", "Try again"), LIT, All::from(Message::Status(Status::Todo))));
    }
    let hint = tr("Skriv till gruppen. @ väcker den du nämner.", "Write to the group. @ wakes the one you name.");
    all.push(card(column![agents::writing(&g.say, hint, 48.0, Message::Say, Message::Send), foot].spacing(10)))
}

fn comment<'a>(a: &'a App, c: &'a Comment, text: &'a markdown::Content) -> El<'a> {
    let face: El = match &c.by {
        Who::Agent(m) => agent_face(name(a, m), 24.0),
        Who::Board => container(colored(Icon::Steps, 15, soft_ink)).center(24).into(),
        _ => container(colored(Icon::Person, 16, soft_ink)).center(24).class(filled(|t| shade(t, 0.08), 12.0)).into(),
    };
    let who = match &c.by {
        Who::User => tr("Du", "You"),
        Who::Agent(m) => name(a, m),
        Who::Board => tr("Tavlan", "The board"),
        Who::Person(p) => p.as_str(),
    };
    let mut head = row![text::heading(who), soft(spoken(c.at)).width(Length::Fill)].spacing(8).align_y(Alignment::Center);
    if let Some(s) = &c.session {
        head = head.push(sign(Icon::Terminal, tr("Se hur det gjordes", "See how it was done"), QUIET, All::Open(s.clone())));
    }
    row![face, column![head, written(text)].spacing(5).width(Length::Fill)].spacing(12).padding([8, 10]).into()
}

fn settings<'a>(a: &'a App, b: &'a Board, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents.groups;
    let Some(d) = &g.draft else { return all };
    let folder = row![field(tr("En egen mapp", "A folder of its own"), &d.folder, Message::Folder), sign(Icon::Folder, tr("Bläddra", "Browse"), NORMAL, All::from(Message::Browse))]
        .spacing(8)
        .align_y(Alignment::Center);
    let turns = container(field("40", &d.turns, Message::Turns)).max_width(160);
    all = all.push(card(
        column![
            named(tr("Namn", "Name"), field("", &d.name, Message::Name)),
            named(tr("Vad alla i gruppen ska veta", "What everybody in the group is to know"), area(&d.about, tr("Vad ni gör, och hur ni gör det här", "What you do, and how it is done here"), 70.0, Message::About)),
            named(tr("Gemensam mapp", "Shared folder"), folder),
            named(tr("Körningar i följd utan ett ord från dig, sedan vilar gruppen", "Runs in a row without a word from you, then the group rests"), turns),
        ]
        .spacing(12),
    ));
    if g.edited(&a.agents.page) {
        let wrong = d.put(b).err();
        let ready = wrong.is_none();
        let words = match wrong {
            Some(e) => painted(text::caption(e), in_bad).wrapping(Wrapping::WordOrGlyph),
            None => soft(tr("Det du har ändrat är inte sparat.", "What you have changed is not saved.")),
        };
        all = all.push(
            row![
                words.width(Length::Fill),
                word(None, tr("Ångra", "Undo"), NORMAL, All::from(Message::Undo)),
                word(Some(Icon::Check), tr("Spara", "Save"), PRIMARY, ready.then(|| All::from(Message::Save))),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
        );
    }
    all = all.push(card(switch(
        tr("En gren för varje ärende", "A branch for each issue"),
        tr(
            "I ett git-projekt arbetar varje ärende i ett eget arbetsträd, så att många kan ändra samtidigt. Grenarna finns kvar tills du tar bort dem.",
            "In a git project each issue has a working tree of its own, so that many can change it at the same time. The branches stay until you remove them.",
        ),
        b.group.trees,
        Message::Trees,
    )));

    let mut people = column![
        text::heading(tr("Medlemmar", "Members")),
        about(tr("Den som leder får det som ingen annan har fått, och håller ihop helheten.", "The one who leads gets what nobody else has been given, and keeps the whole together.")),
    ]
    .spacing(8);
    for m in &b.group.members {
        let lead = b.group.lead.as_ref() == Some(m);
        let what = a.agents.get(m).map_or("", |s| s.bot.about.as_str());
        people = people.push(
            row![
                agent_face(name(a, m), 28.0),
                column![one(text::body(name(a, m))), one(soft(format!("@{m}  {what}")))].width(Length::Fill),
                press(text::caption(if lead { tr("Leder", "Leads") } else { tr("Låt leda", "Let lead") }), if lead { LIT } else { QUIET }, All::from(Message::Lead(m.clone()))).padding([5, 10]),
                sign(Icon::Copy, tr("En till likadan", "One more like it"), QUIET, All::from(Message::Another(m.clone()))),
                sign(Icon::Sliders, tr("Dess inställningar", "Its settings"), QUIET, go(Page::One(m.clone(), agents::Part::Settings))),
                sign(Icon::Cross, tr("Ta ur gruppen", "Take out of the group"), QUIET, All::from(Message::Member(m.clone(), false))),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        );
    }
    let others: Vec<&Seen> = a.agents.all.iter().filter(|s| !b.group.members.contains(&s.bot.id)).collect();
    if !others.is_empty() {
        let mut line = row![].spacing(6);
        for s in others {
            let inside = row![icon(Icon::Plus, 12), one(text::caption(s.bot.name.as_str()))].spacing(6).align_y(Alignment::Center);
            line = line.push(press(inside, CHIP, All::from(Message::Member(s.bot.id.clone(), true))).padding([5, 10]));
        }
        people = people.push(line.wrap());
    }
    all = all.push(card(people)).push(card(seats(a, b)));

    let delete: El = if g.deleting {
        row![
            text::body(tr("Tavlan, chatten och gruppens egen mapp försvinner. Agenterna finns kvar.", "The board, the chat and the group's own folder go away. The agents stay."))
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
            word(None, tr("Ta bort", "Delete"), DANGER, All::from(Message::ReallyDelete)),
            word(None, tr("Behåll", "Keep"), NORMAL, All::from(Message::Delete(false))),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![word(Some(Icon::Trash), tr("Ta bort gruppen", "Delete the group"), DANGER, All::from(Message::Delete(true)))].into()
    };
    all.push(container(delete).padding([4, 0]))
}

/// Who of them can be reached in Linear.
fn seats<'a>(a: &'a App, b: &'a Board) -> El<'a> {
    let g = &a.agents.groups;
    let mut list = column![
        text::heading("Linear"),
        about(tr(
            "En agent kan ha ett eget namn i ditt Linear. Det som delegeras till den där, eller där den nämns med @, hamnar på tavlan här och besvaras där.",
            "An agent can have a name of its own in your Linear. What is delegated to it there, or where it is called with @, lands on the board here and is answered there.",
        )),
    ]
    .spacing(10);
    for m in &b.group.members {
        let open = g.key.as_ref().filter(|k| k.agent == *m);
        let mut line = row![agent_face(name(a, m), 22.0)].spacing(10).align_y(Alignment::Center);
        line = match g.seats.get(m) {
            Some(s) => {
                let words = column![one(text::body(format!("@{} · {}", s.name, s.workspace)))].push_maybe(s.problem.as_ref().map(|p| painted(text::caption(p.as_str()), in_bad).wrapping(Wrapping::WordOrGlyph)));
                line.push(words.width(Length::Fill)).push(word(None, tr("Koppla från", "Disconnect"), QUIET, All::from(Message::Disconnect(m.clone()))))
            }
            None => {
                let label = if open.is_some() { tr("Avbryt", "Cancel") } else { tr("Anslut", "Connect") };
                let to = open.is_none().then(|| m.clone());
                line.push(one(text::body(name(a, m))).width(Length::Fill)).push(word(None, label, NORMAL, All::from(Message::Seat(to))))
            }
        };
        list = list.push(line);
        let Some(k) = open else { continue };
        let ready = !k.busy && !k.id.trim().is_empty() && !k.secret.trim().is_empty();
        list = list.push(
            column![
                about(tr(
                    "1. Skapa en app i Linear (du behöver vara administratör där). Ge den agentens namn och bild, och slå på \u{201d}Client credentials\u{201d}.\n2. Klistra in dess Client ID och Client secret här.",
                    "1. Make an app in Linear (you need to be an admin there). Give it the agent's name and picture, and turn on \"Client credentials\".\n2. Paste its Client ID and Client secret here.",
                )),
                row![word(Some(Icon::Out), tr("Skapa appen i Linear", "Make the app in Linear"), NORMAL, All::Link(linear::NEW_APP.into()))],
                text_input::text_input("Client ID", k.id.as_str()).on_input(|t| Message::ClientId(t).into()).width(Length::Fill),
                secret("Client secret", &k.secret, |t| Message::Secret(t).into()),
                row![word(Some(Icon::Plug), if k.busy { tr("Ansluter…", "Connecting…") } else { tr("Anslut", "Connect") }, PRIMARY, ready.then(|| All::from(Message::Connect)))],
            ]
            .spacing(8),
        );
    }
    if b.group.members.is_empty() {
        list = list.push(soft(tr("Välj medlemmar först.", "Choose members first.")));
    }
    list.into()
}

/// On the left: the groups and how they are doing.
pub fn beside(a: &App) -> El<'_> {
    let page = a.agents.page.as_ref().filter(|_| a.tab.is_none());
    let head = press(
        row![one(soft(tr("Grupper", "Groups")).font(cosmic::font::semibold())).width(Length::Fill), icon(Icon::Right, 13)].align_y(Alignment::Center),
        if page == Some(&Page::Groups) { CHOSEN } else { QUIET },
        go(Page::Groups),
    );
    let mut all = column![head.padding([7, 10]).width(Length::Fill)].spacing(2);
    for b in &a.agents.groups.boards {
        let here = page.and_then(Page::group) == Some(b.group.id.as_str());
        let face = container(colored(Icon::Steps, 14, accent)).center(22).class(filled(|t| Color { a: 0.14, ..accent(t) }, 7.0));
        let mut line = row![face, one(text::body(b.group.name.as_str())).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        if let Some(s) = sign_of(a, b) {
            line = line.push(s);
        }
        all = all.push(press(line, if here { CHOSEN } else { QUIET }, go(Page::Group(b.group.id.clone(), Part::Board))).padding([6, 10]).width(Length::Fill));
    }
    all.into()
}
