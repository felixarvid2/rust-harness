//! Conversations, kept in ~/.local/share/loriner/sessions: ID.jsonl grows at its
//! end as things happen, and ID.json holds what the list shows.

use std::{
    collections::{BTreeMap, HashMap, hash_map},
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    bots::{Home, Work},
    config::Config,
    engine::{Choice, Prompt, Source},
    event::{Change, Event, Image, Step},
    paths,
    permission::Mode,
    transcript::{Entry, State, Totals, Transcript, retell},
    wire::Msg,
    words::tr,
};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Meta {
    pub id: String,
    pub title: String,
    pub cwd: PathBuf,
    /// Seconds since 1970.
    pub created: u64,
    pub updated: u64,
    pub choice: Choice,
    #[serde(default)]
    pub mode: Mode,
    /// The standing agent that this is a conversation with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent: Option<String>,
    /// The issue of a group that it is about, KEY-3, or the group's chat, KEY.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<String>,
    /// How it went, when the agent did this by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub run: Option<Run>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub how: How,
    /// The beginning of what it said at the end, or what went wrong.
    #[serde(default)]
    pub gist: String,
    /// The user has not seen it.
    #[serde(default)]
    pub news: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum How {
    Working,
    Done,
    /// It had nothing to say.
    Quiet,
    Failed,
}

/// A file that the conversation has changed. The files can be large, so this
/// only points at them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Touched<'a> {
    pub path: &'a str,
    pub before: Option<&'a str>,
    pub after: &'a str,
}

impl Touched<'_> {
    fn whole(&self) -> Change {
        Change { path: self.path.into(), before: self.before.map(str::to_string), after: self.after.into() }
    }
}

/// Each line of a saved conversation. A long one is read by several threads.
fn records(text: &[u8]) -> Vec<Record> {
    let read = |part: &[u8]| -> Vec<Record> {
        part.split(|b| *b == b'\n').filter_map(|l| serde_json::from_slice(l).ok()).collect()
    };
    let many = std::thread::available_parallelism().map_or(1, usize::from).min(1 + text.len() / (512 << 10)).min(8);
    if many < 2 {
        return read(text);
    }
    let mut parts = Vec::new();
    let mut rest = text;
    for left in (1..=many).rev() {
        let half = rest.len() / left;
        let end = memchr::memchr(b'\n', &rest[half..]).map_or(rest.len(), |i| half + i + 1);
        let (part, after) = rest.split_at(end);
        parts.push(part);
        rest = after;
    }
    std::thread::scope(|s| {
        let all: Vec<_> = parts.into_iter().map(|p| s.spawn(move || read(p))).collect();
        all.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
    })
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Record {
    Entry(Entry),
    Msgs(Vec<Msg>),
    Compacted(Vec<Msg>),
    System(String),
    Native(String, String),
    /// How many entries this line of conversation knows of.
    Seen(String, usize),
    Plan(Vec<Step>),
    Totals(Totals),
    Change(Change),
}

pub struct Session {
    pub meta: Meta,
    pub transcript: Transcript,
    pub changes: Vec<Change>,
    history: Vec<Msg>,
    system: Option<String>,
    native: BTreeMap<String, String>,
    seen: BTreeMap<String, usize>,
    saved: usize,
    folder: PathBuf,
    pub bots: Home,
    /// Said before the next question, but not shown: why a standing agent woke.
    pub why: Option<String>,
    /// How many agents the task has gone through.
    pub hops: u8,
}

pub fn folder() -> PathBuf {
    paths::data().join("sessions")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// All conversations, the latest first.
pub fn list() -> Vec<Meta> {
    list_in(&folder())
}

pub(crate) fn list_in(folder: &Path) -> Vec<Meta> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    let mut all: Vec<Meta> = files
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .filter_map(|p| serde_json::from_slice(&fs::read(p).ok()?).ok())
        .collect();
    all.sort_by_key(|m| std::cmp::Reverse((m.updated, m.created)));
    all
}

pub fn delete(id: &str) -> Result<(), String> {
    delete_in(&folder(), id)
}

pub(crate) fn delete_in(folder: &Path, id: &str) -> Result<(), String> {
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return Err("not a conversation".into());
    }
    for end in ["json", "jsonl"] {
        match fs::remove_file(folder.join(format!("{id}.{end}"))) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.to_string()),
            _ => {}
        }
    }
    Ok(())
}

impl Session {
    pub fn new(cwd: PathBuf, choice: Choice, mode: Mode) -> Self {
        Self::new_in(folder(), cwd, choice, mode)
    }

    pub(crate) fn new_in(folder: PathBuf, cwd: PathBuf, choice: Choice, mode: Mode) -> Self {
        let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        let id = format!("{:x}-{:x}", nanos, std::process::id());
        let meta = Meta { id, title: String::new(), cwd, created: now(), updated: now(), choice, mode, agent: None, on: None, run: None };
        Self {
            meta,
            transcript: Transcript::default(),
            changes: Vec::new(),
            history: Vec::new(),
            system: None,
            native: BTreeMap::new(),
            seen: BTreeMap::new(),
            saved: 0,
            bots: Home { sessions: folder.clone(), ..Home::default() },
            folder,
            why: None,
            hops: 0,
        }
    }

    pub fn load(id: &str) -> Result<Self, String> {
        Self::load_from(folder(), id)
    }

    pub(crate) fn load_from(folder: PathBuf, id: &str) -> Result<Self, String> {
        let meta = folder.join(format!("{id}.json"));
        let meta: Meta = serde_json::from_slice(&fs::read(&meta).map_err(|e| format!("{}: {e}", meta.display()))?)
            .map_err(|e| format!("{}: {e}", meta.display()))?;
        let text = fs::read(folder.join(format!("{id}.jsonl"))).unwrap_or_default();
        let mut s = Self::new_in(folder, meta.cwd.clone(), meta.choice.clone(), meta.mode);
        s.meta = meta;
        // A line cut short by a crash is passed over.
        for r in records(&text) {
            match r {
                Record::Entry(mut e) => {
                    if let Entry::Tool { state: s @ State::Running, .. } = &mut e {
                        *s = State::Stopped;
                    }
                    s.transcript.entries.push(e);
                }
                Record::Msgs(m) => s.history.extend(m),
                Record::Compacted(m) => s.history = m,
                Record::System(t) => s.system = Some(t),
                Record::Native(line, id) => {
                    s.native.insert(line, id);
                }
                Record::Seen(line, n) => {
                    s.seen.insert(line, n);
                }
                Record::Plan(p) => s.transcript.plan = p,
                Record::Totals(t) => s.transcript.totals = t,
                Record::Change(c) => s.changes.push(c),
            }
        }
        s.saved = s.transcript.entries.len();
        Ok(s)
    }

    /// Nothing has been said, so nothing is kept.
    pub fn is_empty(&self) -> bool {
        self.transcript.entries.is_empty()
    }

    pub fn save_meta(&self) -> Result<(), String> {
        if self.is_empty() {
            return Ok(());
        }
        let text = serde_json::to_vec_pretty(&self.meta).map_err(|e| e.to_string())?;
        let path = self.folder.join(format!("{}.json", self.meta.id));
        paths::write_private(&path, &text).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn write(&self, records: &[Record]) -> Result<(), String> {
        if records.is_empty() {
            return Ok(());
        }
        let mut text = Vec::new();
        for r in records {
            serde_json::to_writer(&mut text, r).map_err(|e| e.to_string())?;
            text.push(b'\n');
        }
        let path = self.folder.join(format!("{}.jsonl", self.meta.id));
        let write = || {
            fs::create_dir_all(&self.folder)?;
            let mut f = fs::OpenOptions::new().create(true).append(true).mode(0o600).open(&path)?;
            f.write_all(&text)
        };
        write().map_err(|e: std::io::Error| format!("{}: {e}", path.display()))
    }

    /// The entries that will not change any more.
    fn settled(&mut self) -> Vec<Record> {
        let upto = self.transcript.settled().max(self.saved);
        let new = self.transcript.entries[self.saved..upto].iter().cloned().map(Record::Entry).collect();
        self.saved = upto;
        new
    }

    /// Put a question, and get what the engine needs to answer it.
    pub fn ask(&mut self, text: String, images: Vec<Image>, source: Option<Source>, config: &Config) -> Result<Prompt, String> {
        let line = self.meta.choice.line().to_string();
        let known = self.seen.get(&line).copied().unwrap_or(0).min(self.transcript.entries.len());
        let missed = retell(&self.transcript.entries[known..], 40_000).into_iter().chain(self.why.take());
        let missed = missed.reduce(|a, b| format!("{a}\n\n{b}"));
        if self.meta.title.is_empty() {
            self.meta.title = title(&text);
        }
        self.meta.updated = now();
        self.transcript.begin(text.clone(), images.len(), self.who(&source));
        let mut records = self.settled();
        records.push(Record::Seen(line, usize::MAX));
        let prompt = self.prompt(text, images, missed, source, config);
        self.write(&records)?;
        self.save_meta()?;
        Ok(prompt)
    }

    /// Have the conversation summed up.
    pub fn sum_up(&mut self, source: Option<Source>, config: &Config) -> Prompt {
        self.transcript.begin_quietly(self.who(&source));
        self.prompt(String::new(), Vec::new(), None, source, config)
    }

    fn who(&self, source: &Option<Source>) -> String {
        match source {
            Some(s) => s.model.name.clone(),
            None if self.meta.choice.model.is_empty() => String::new(),
            None => self.meta.choice.model.clone(),
        }
    }

    fn prompt(&self, text: String, images: Vec<Image>, missed: Option<String>, source: Option<Source>, config: &Config) -> Prompt {
        let own = !self.meta.choice.is_agent();
        Prompt {
            session: self.meta.id.clone(),
            text,
            images,
            choice: self.meta.choice.clone(),
            mode: self.meta.mode,
            cwd: self.meta.cwd.clone(),
            missed,
            native: self.native.get(self.meta.choice.line()).cloned(),
            source,
            history: if own { self.history.clone() } else { Vec::new() },
            system: self.system.clone(),
            instructions: config.instructions.clone(),
            mcp: config.mcp.clone(),
            work: self.work(),
            looking: if config.system_tools { crate::system::looking_tools() } else { BTreeMap::new() },
        }
    }

    /// None also when the agent has been deleted: then it is only a conversation.
    fn work(&self) -> Option<Work> {
        let bot = self.bots.load(self.meta.agent.as_ref()?).ok()?;
        Some(Work { brief: self.bots.brief(&bot), home: self.bots.clone(), id: bot.id, allow: bot.allow, hops: self.hops, on: self.meta.on.clone() })
    }

    /// Take in what the engine says. Returns the entry that changed.
    pub fn apply(&mut self, e: &Event) -> Result<Option<usize>, String> {
        let changed = self.transcript.apply(e);
        let mut records = self.settled();
        let line = self.meta.choice.line().to_string();
        match e {
            Event::History(m) => {
                self.history.extend(m.iter().cloned());
                records.push(Record::Msgs(m.clone()));
            }
            Event::Compacted(m) => {
                self.history.clone_from(m);
                records.push(Record::Compacted(m.clone()));
            }
            Event::System(s) => {
                self.system = Some(s.clone());
                records.push(Record::System(s.clone()));
            }
            Event::Native(id) if self.native.get(&line) != Some(id) => {
                self.native.insert(line.clone(), id.clone());
                records.push(Record::Native(line.clone(), id.clone()));
            }
            Event::Plan(p) => records.push(Record::Plan(p.clone())),
            Event::Changed(c) => {
                self.changes.push(c.clone());
                records.push(Record::Change(c.clone()));
            }
            Event::Done | Event::Stopped | Event::Failed(_) => {
                let n = self.transcript.entries.len();
                self.seen.insert(line.clone(), n);
                records.push(Record::Seen(line, n));
                records.push(Record::Totals(self.transcript.totals));
                self.meta.updated = now();
                self.write(&records)?;
                self.save_meta()?;
                return Ok(changed);
            }
            _ => {}
        }
        self.write(&records)?;
        Ok(changed)
    }

    /// Each changed file once: as it was at first, and as it is now.
    pub fn changed_files(&self) -> Vec<Touched<'_>> {
        let mut all: Vec<Touched> = Vec::new();
        let mut at: HashMap<&str, usize> = HashMap::new();
        for c in &self.changes {
            match at.entry(&c.path) {
                hash_map::Entry::Occupied(o) => all[*o.get()].after = &c.after,
                hash_map::Entry::Vacant(v) => {
                    v.insert(all.len());
                    all.push(Touched { path: &c.path, before: c.before.as_deref(), after: &c.after });
                }
            }
        }
        all.retain(|c| c.before != Some(c.after));
        all
    }

    /// Put a file back as it was before the conversation, if nobody else has
    /// changed it since.
    pub fn put_back(&mut self, path: &str) -> Result<(), String> {
        let c = self.changed_files().into_iter().find(|c| c.path == path).ok_or("no such change")?.whole();
        let changed = || tr("filen har ändrats av någon annan sedan dess", "the file has been changed by someone else since").to_string();
        let there = fs::read_to_string(path).map_err(|_| changed())?;
        if there != c.after {
            return Err(changed());
        }
        match &c.before {
            Some(b) => fs::write(path, b),
            None => fs::remove_file(path),
        }
        .map_err(|e| format!("{path}: {e}"))?;
        let mut records = Vec::new();
        for old in self.changes.iter_mut().filter(|o| o.path == path) {
            // Now it is as it was: before and after are the same.
            old.after = c.before.clone().unwrap_or_default();
            old.before = Some(old.after.clone());
        }
        records.extend(self.changes.iter().rfind(|o| o.path == path).cloned().map(Record::Change));
        // The model has to know, or it would build on what is gone.
        let told = Msg::user(format!("(The user has put {path} back as it was before your changes.)"));
        self.history.push(told.clone());
        records.push(Record::Msgs(vec![told]));
        self.write(&records)
    }
}

/// The first line of the first question.
fn title(text: &str) -> String {
    let line = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
    let line = line.trim_start_matches(['#', '>', '-', '*', ' ']);
    match line.char_indices().nth(60) {
        Some((i, _)) => format!("{}…", line[..i].trim_end()),
        None => line.into(),
    }
}

/// How long ago, in as few letters as possible.
pub fn ago(then: u64) -> String {
    let s = now().saturating_sub(then);
    match s {
        0..60 => tr("nu", "now").into(),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} {}", s / 3600, tr("tim", "h")),
        _ => format!("{} d", s / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn new(dir: &Path) -> Session {
        Session::new_in(dir.join("s"), dir.into(), Choice::new("deepseek", "m"), Mode::Ask)
    }

    #[test]
    fn comes_back_as_it_was() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = new(dir.path());
        assert!(list_in(&s.folder).is_empty());
        let p = s.ask("## Hej\ndu".into(), vec![], None, &Config::default()).unwrap();
        assert_eq!((p.missed, p.history.len(), s.meta.title.as_str()), (None, 0, "Hej"));
        for e in [Event::System("sys".into()), Event::History(vec![Msg::user("hej")]), Event::Text("svar".into()), Event::Done] {
            s.apply(&e).unwrap();
        }
        let l = Session::load_from(s.folder.clone(), &s.meta.id).unwrap();
        assert_eq!(l.transcript.entries, s.transcript.entries);
        assert_eq!((l.history, l.system.as_deref(), l.seen), (vec![Msg::user("hej")], Some("sys"), BTreeMap::from([("own".to_string(), 3)])));
        assert_eq!(list_in(&s.folder)[0], s.meta);
    }

    #[test]
    fn another_agent_is_told_what_it_missed() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = new(dir.path());
        let c = Config::default();
        s.ask("ett".into(), vec![], None, &c).unwrap();
        s.apply(&Event::Text("svar ett".into())).unwrap();
        s.apply(&Event::Done).unwrap();
        s.meta.choice = Choice::new("claude", "");
        let p = s.ask("två".into(), vec![], None, &c).unwrap();
        assert!(p.missed.unwrap().contains("Assistant: svar ett") && p.native.is_none());
        s.apply(&Event::Native("n".into())).unwrap();
        s.apply(&Event::Done).unwrap();
        let p = s.ask("tre".into(), vec![], None, &c).unwrap();
        assert_eq!((p.missed, p.native.as_deref()), (None, Some("n")));
        s.apply(&Event::Done).unwrap();
        s.meta.choice = Choice::new("deepseek", "m");
        let missed = s.ask("fyra".into(), vec![], None, &c).unwrap().missed.unwrap();
        assert!(missed.contains("User: tre") && !missed.contains("User: ett"));
    }

    #[test]
    fn a_long_one_is_read_in_order() {
        let mut text = Vec::new();
        for i in 0..3000 {
            serde_json::to_writer(&mut text, &Record::System(format!("{i} {}", "x".repeat(1000)))).unwrap();
            text.push(b'\n');
        }
        text.extend_from_slice(b"{\"system\": \"cut sh");
        let number = |r: &Record| if let Record::System(t) = r { t.split(' ').next().unwrap().parse().unwrap() } else { usize::MAX };
        let got: Vec<usize> = records(&text).iter().map(number).collect();
        assert_eq!(got, (0..3000).collect::<Vec<_>>());
        assert!(records(b"").is_empty());
    }

    #[test]
    fn putting_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = new(dir.path());
        let path = dir.path().join("a.txt").display().to_string();
        fs::write(&path, "2").unwrap();
        s.changes = vec![
            Change { path: path.clone(), before: Some("0".into()), after: "1".into() },
            Change { path: path.clone(), before: Some("1".into()), after: "2".into() },
        ];
        assert_eq!(s.changed_files().len(), 1);
        fs::write(&path, "3").unwrap();
        assert!(s.put_back(&path).is_err());
        fs::write(&path, "2").unwrap();
        s.put_back(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "0");
        assert!(s.changed_files().is_empty());
    }
}
