//! Conversations, kept in ~/.local/share/loriner/sessions: ID.jsonl grows at its
//! end as things happen, and ID.json holds what the list shows.

use std::{
    collections::{BTreeMap, HashMap, hash_map},
    fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    sync::{Mutex, PoisonError},
    time::{Duration, SystemTime, UNIX_EPOCH},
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
    /// Kept at the top of the list.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub pinned: bool,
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
    /// None: the file is gone.
    pub after: Option<&'a str>,
}

/// Each changed file once: as it was at first, and as it is now.
fn touched(changes: &[Change]) -> Vec<Touched<'_>> {
    let mut all: Vec<Touched> = Vec::new();
    let mut at: HashMap<&str, usize> = HashMap::new();
    for c in changes {
        let after = (!c.gone).then_some(c.after.as_str());
        match at.entry(&c.path) {
            hash_map::Entry::Occupied(o) => all[*o.get()].after = after,
            hash_map::Entry::Vacant(v) => {
                v.insert(all.len());
                all.push(Touched { path: &c.path, before: c.before.as_deref(), after });
            }
        }
    }
    all.retain(|c| c.before != c.after);
    all
}

/// Make a file what it was, if it still is what we know it to be.
fn swap(path: &str, from: Option<&str>, to: Option<&str>) -> Result<(), String> {
    let there = match fs::read(path) {
        Ok(b) => Some(b),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(format!("{path}: {e}")),
    };
    if there.as_deref() != from.map(str::as_bytes) {
        return Err(tr("filen har ändrats av någon annan sedan dess", "the file has been changed by someone else since").into());
    }
    match to {
        Some(t) => crate::tools::put(Path::new(path), t),
        None => fs::remove_file(path),
    }
    .map_err(|e| format!("{path}: {e}"))
}

/// Where in a saved conversation an entry is written: the entries before it are
/// before that place.
fn place(text: &[u8], entry: usize) -> usize {
    let (mut at, mut n) = (0, 0);
    for line in text.split_inclusive(|b| *b == b'\n') {
        if line.starts_with(b"{\"entry\":") && serde_json::from_slice::<serde::de::IgnoredAny>(line).is_ok() {
            if n == entry {
                return at;
            }
            n += 1;
        }
        at += line.len();
    }
    at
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
pub(crate) enum Record {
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
    // Every change here is a new file or a new name, which the folder's own
    // time tells. Not when it is so new that more can happen at the same time.
    type Known = HashMap<PathBuf, (SystemTime, Vec<Meta>)>;
    static KNOWN: Mutex<Option<Known>> = Mutex::new(None);
    let Ok(changed) = fs::metadata(folder).and_then(|m| m.modified()) else { return Vec::new() };
    let known = || KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some((then, all)) = known().get_or_insert_default().get(folder)
        && *then == changed
    {
        return all.clone();
    }
    let settled = changed.elapsed().is_ok_and(|t| t > Duration::from_secs(2));
    let all = read_list(folder);
    if settled {
        known().get_or_insert_default().insert(folder.into(), (changed, all.clone()));
    }
    all
}

fn read_list(folder: &Path) -> Vec<Meta> {
    let files = fs::read_dir(folder).into_iter().flatten().flatten().map(|e| e.path());
    let files: Vec<PathBuf> = files.filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    let read = |files: &[PathBuf]| -> Vec<Meta> { files.iter().filter_map(|p| serde_json::from_slice(&fs::read(p).ok()?).ok()).collect() };
    let many = std::thread::available_parallelism().map_or(1, usize::from).min(1 + files.len() / 100).min(8);
    let mut all = if many < 2 {
        read(&files)
    } else {
        std::thread::scope(|s| {
            let parts: Vec<_> = files.chunks(files.len().div_ceil(many)).map(|p| s.spawn(move || read(p))).collect();
            parts.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
        })
    };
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
    for end in ["json", "jsonl", "cut"] {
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
        let meta = Meta { id, title: String::new(), cwd, created: now(), updated: now(), choice, mode, agent: None, on: None, run: None, pinned: false };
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
        s.take_in(records(&text));
        Ok(s)
    }

    /// A line cut short by a crash is passed over.
    fn take_in(&mut self, records: Vec<Record>) {
        let s = self;
        for r in records {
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
                Record::Native(line, id) if id.is_empty() => {
                    s.native.remove(&line);
                }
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
        let path = self.path("json");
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
        let path = self.path("jsonl");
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
        let went_back = fs::remove_file(self.path("cut")).is_ok();
        // One that has gone back to its beginning is about something else now.
        if self.meta.title.is_empty() || (went_back && self.is_empty()) {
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
        touched(&self.changes)
    }

    /// Put a file back as it was before the conversation, if nobody else has
    /// changed it since.
    pub fn put_back(&mut self, path: &str) -> Result<(), String> {
        let c = self.changed_files().into_iter().find(|c| c.path == path).ok_or("no such change")?;
        swap(path, c.after, c.before)?;
        let before = c.before.map(str::to_string);
        // Now it is as it was: before and after are the same.
        let back = Change { path: path.into(), gone: before.is_none(), after: before.clone().unwrap_or_default(), before };
        self.changes.iter_mut().filter(|o| o.path == path).for_each(|o| *o = back.clone());
        // The model has to know, or it would build on what is gone.
        let told = Msg::user(format!("(The user has put {path} back as it was before your changes.)"));
        self.history.push(told.clone());
        self.write(&[Record::Change(back), Record::Msgs(vec![told])])
    }

    fn path(&self, end: &str) -> PathBuf {
        self.folder.join(format!("{}.{end}", self.meta.id))
    }

    /// The files that have changed since an entry.
    pub fn changed_since(&self, entry: usize) -> Vec<String> {
        let text = fs::read(self.path("jsonl")).unwrap_or_default();
        touched(&changes_in(&text[place(&text, entry)..])).iter().map(|t| t.path.to_string()).collect()
    }

    /// Go back to before an entry, a question of the user's, as if it had never
    /// been put. With `files` those that have changed since are put back too.
    /// Returns those that could not be, and why. What is taken away is kept
    /// until the next question: see `forward`.
    pub fn back(&mut self, entry: usize, files: bool) -> Result<Vec<String>, String> {
        let path = self.path("jsonl");
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let text = fs::read(&path).map_err(err)?;
        let at = place(&text, entry);
        let (head, tail) = text.split_at(at);
        // Before what was taken away earlier: that can be undone after this.
        let mut cut = format!("{at} {files} {}\n", tail.len()).into_bytes();
        cut.extend_from_slice(tail);
        cut.extend(fs::read(self.path("cut")).unwrap_or_default());
        paths::write_private(&self.path("cut"), &cut).map_err(|e| e.to_string())?;
        let mut left = Vec::new();
        if files {
            for t in touched(&changes_in(tail)) {
                left.extend(swap(t.path, t.after, t.before).err().map(|e| format!("{}: {e}", paths::short(Path::new(t.path)))));
            }
        }
        let mut new = head.to_vec();
        new.extend(forget(head));
        paths::write_private(&path, &new).map_err(err)?;
        self.again()?;
        Ok(left)
    }

    /// Whether there is something to go forward to.
    pub fn was_longer(&self) -> bool {
        self.path("cut").exists()
    }

    /// Undo the going back, the latest first.
    pub fn forward(&mut self) -> Result<Vec<String>, String> {
        let path = self.path("jsonl");
        let err = |e: std::io::Error| format!("{}: {e}", path.display());
        let cut = fs::read(self.path("cut")).map_err(|e| e.to_string())?;
        let end = memchr::memchr(b'\n', &cut).ok_or("nothing")?;
        let about = String::from_utf8_lossy(&cut[..end]).into_owned();
        let mut about = about.split(' ');
        let (at, files, long) = (about.next(), about.next(), about.next());
        let number = |n: Option<&str>| n.and_then(|n| n.parse::<usize>().ok()).ok_or("nothing");
        let (tail, earlier) = cut[end + 1..].split_at_checked(number(long)?).ok_or("nothing")?;
        let mut text = fs::read(&path).map_err(err)?;
        text.truncate(number(at)?);
        text.extend_from_slice(tail);
        let mut left = Vec::new();
        if files == Some("true") {
            for t in touched(&changes_in(tail)) {
                left.extend(swap(t.path, t.before, t.after).err().map(|e| format!("{}: {e}", paths::short(Path::new(t.path)))));
            }
        }
        paths::write_private(&path, &text).map_err(err)?;
        let _ = if earlier.is_empty() { fs::remove_file(self.path("cut")) } else { paths::write_private(&self.path("cut"), earlier) };
        self.again()?;
        Ok(left)
    }

    /// The folder that it worked in is gone, and what was in it is now in
    /// another: the work goes on there.
    pub fn go_home(&mut self, from: &Path, to: &Path) -> Result<(), String> {
        let moved = |p: &Path| p.strip_prefix(from).ok().map(|rest| if rest.as_os_str().is_empty() { to.into() } else { to.join(rest) });
        let Some(cwd) = moved(&self.meta.cwd) else { return Ok(()) };
        let path = self.path("jsonl");
        let old = fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut new = Vec::with_capacity(old.len());
        for line in old.split_inclusive(|b| *b == b'\n') {
            if line.starts_with(b"{\"change\":")
                && let Ok(Record::Change(mut c)) = serde_json::from_slice(line)
                && let Some(p) = moved(Path::new(&c.path))
            {
                c.path = p.display().to_string();
                let _ = serde_json::to_writer(&mut new, &Record::Change(c));
                new.push(b'\n');
            } else {
                new.extend_from_slice(line);
            }
        }
        // The other agents look for a conversation by its folder.
        new.extend(forget(&old));
        let told = format!("(The working copy {} has been merged into {} and removed. The work goes on there.)", from.display(), to.display());
        let _ = serde_json::to_writer(&mut new, &Record::Msgs(vec![Msg::user(told)]));
        new.push(b'\n');
        paths::write_private(&path, &new).map_err(|e| format!("{}: {e}", path.display()))?;
        let _ = fs::remove_file(self.path("cut"));
        self.meta.cwd = cwd;
        self.again()?;
        self.save_meta()
    }

    /// Read what is saved once more.
    fn again(&mut self) -> Result<(), String> {
        let text = fs::read(self.path("jsonl")).map_err(|e| e.to_string())?;
        let mut new = Self::new_in(self.folder.clone(), self.meta.cwd.clone(), self.meta.choice.clone(), self.meta.mode);
        new.meta = self.meta.clone();
        new.bots = self.bots.clone();
        new.take_in(records(&text));
        *self = new;
        Ok(())
    }

    /// Another conversation that begins as this one, up to an entry.
    pub fn branch(&self, entry: usize) -> Result<Self, String> {
        let text = fs::read(self.path("jsonl")).map_err(|e| e.to_string())?;
        let head = &text[..place(&text, entry)];
        let mut new = Self::new_in(self.folder.clone(), self.meta.cwd.clone(), self.meta.choice.clone(), self.meta.mode);
        new.meta.title.clone_from(&self.meta.title);
        // The files are where they are: they are the first conversation's work.
        let lines = head.split_inclusive(|b| *b == b'\n').filter(|l| !l.starts_with(b"{\"change\":"));
        let mut all = lines.collect::<Vec<_>>().concat();
        all.extend(forget(head));
        paths::write_private(&new.path("jsonl"), &all).map_err(|e| e.to_string())?;
        new.again()?;
        new.save_meta()?;
        Ok(new)
    }
}

fn changes_in(text: &[u8]) -> Vec<Change> {
    let lines = text.split(|b| *b == b'\n').filter(|l| l.starts_with(b"{\"change\":"));
    let read = |l| if let Ok(Record::Change(c)) = serde_json::from_slice(l) { Some(c) } else { None };
    lines.filter_map(read).collect()
}

/// The other agents keep the conversation themselves, all of it: they have to
/// begin again, and are told what was said.
fn forget(text: &[u8]) -> Vec<u8> {
    let mut lines: Vec<String> = Vec::new();
    for l in text.split(|b| *b == b'\n').filter(|l| l.starts_with(b"{\"native\":")) {
        if let Ok(Record::Native(line, _)) = serde_json::from_slice(l)
            && !lines.contains(&line)
        {
            lines.push(line);
        }
    }
    let mut out = Vec::new();
    for line in lines {
        for r in [Record::Native(line.clone(), String::new()), Record::Seen(line, 0)] {
            let _ = serde_json::to_writer(&mut out, &r);
            out.push(b'\n');
        }
    }
    out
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
    fn back_forward_and_another_way() {
        let dir = tempfile::tempdir().unwrap();
        let file = |n: &str| dir.path().join(n).display().to_string();
        let mut s = new(dir.path());
        s.meta.choice = Choice::new("claude", "");
        let c = Config::default();
        let turn = |s: &mut Session, text: &str, changes: Vec<Change>| {
            s.ask(text.into(), vec![], None, &c).unwrap();
            s.apply(&Event::Native("n".into())).unwrap();
            s.apply(&Event::Text(format!("svar {text}"))).unwrap();
            for c in changes {
                swap(&c.path, c.before.as_deref(), (!c.gone).then_some(&c.after)).unwrap();
                s.apply(&Event::Changed(c)).unwrap();
            }
            s.apply(&Event::Done).unwrap();
        };
        let change = |n: &str, before: Option<&str>, after: Option<&str>| Change {
            path: file(n),
            before: before.map(str::to_string),
            after: after.unwrap_or_default().into(),
            gone: after.is_none(),
        };
        let there = |n: &str| fs::read_to_string(file(n)).ok();
        fs::write(file("b"), "b").unwrap();
        turn(&mut s, "ett", vec![change("a", None, Some("1"))]);
        turn(&mut s, "två", vec![change("a", Some("1"), Some("2")), change("b", Some("b"), None), change("c", None, Some("c"))]);
        turn(&mut s, "tre", vec![change("a", Some("2"), Some("3")), change("d", None, Some("d"))]);
        let whole = s.transcript.entries.clone();
        assert_eq!(whole[3], Entry::User { text: "två".into(), images: 0 });
        assert_eq!(s.changed_since(6), [file("a"), file("d")]);

        // Another conversation from there on: with an agent that has to be told.
        let mut other = s.branch(6).unwrap();
        assert_eq!((other.transcript.entries.len(), other.changes.len(), other.native.len()), (6, 0, 0));
        assert_ne!(other.meta.id, s.meta.id);
        let p = other.ask("annat".into(), vec![], None, &c).unwrap();
        assert!(p.native.is_none() && p.missed.unwrap().contains("User: två"));

        // One of the files has been changed by someone else.
        fs::write(file("d"), "min").unwrap();
        let left = s.back(3, true).unwrap();
        assert!(left.len() == 1 && left[0].contains("/d: "), "{left:?}");
        assert_eq!((there("a"), there("b"), there("c"), there("d")), (Some("1".into()), Some("b".into()), None, Some("min".into())));
        assert_eq!((s.transcript.entries.as_slice(), s.native.len()), (&whole[..3], 0));
        assert!(s.was_longer());
        assert_eq!(s.forward().unwrap().len(), 1);
        assert_eq!((there("a"), there("b"), there("c")), (Some("3".into()), None, Some("c".into())));
        assert_eq!((s.transcript.entries.as_slice(), s.native.len(), s.was_longer()), (whole.as_slice(), 1, false));

        // Twice, and all of it again.
        s.back(6, true).unwrap();
        s.back(3, true).unwrap();
        assert_eq!((there("a"), there("b")), (Some("1".into()), Some("b".into())));
        s.forward().unwrap();
        assert_eq!((there("a"), s.transcript.entries.as_slice(), s.was_longer()), (Some("2".into()), &whole[..6], true));
        s.forward().unwrap();
        assert_eq!((there("a"), s.transcript.entries.as_slice(), s.was_longer()), (Some("3".into()), whole.as_slice(), false));

        // Only what was said, and then something else.
        s.back(0, false).unwrap();
        assert_eq!((there("a"), s.is_empty()), (Some("3".into()), true));
        turn(&mut s, "nytt", vec![]);
        assert_eq!((s.meta.title.as_str(), s.was_longer(), s.transcript.entries.len()), ("nytt", false, 3));
        let l = Session::load_from(s.folder.clone(), &s.meta.id).unwrap();
        assert_eq!(l.transcript.entries, s.transcript.entries);
    }

    #[test]
    fn putting_back() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = new(dir.path());
        let path = dir.path().join("a.txt").display().to_string();
        fs::write(&path, "2").unwrap();
        s.changes = vec![
            Change { path: path.clone(), before: Some("0".into()), after: "1".into(), gone: false },
            Change { path: path.clone(), before: Some("1".into()), after: "2".into(), gone: false },
        ];
        assert_eq!(s.changed_files().len(), 1);
        fs::write(&path, "3").unwrap();
        assert!(s.put_back(&path).is_err());
        fs::write(&path, "2").unwrap();
        s.put_back(&path).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "0");
        assert!(s.changed_files().is_empty());
    }

    #[test]
    fn going_home() {
        let dir = tempfile::tempdir().unwrap();
        let mut s = new(dir.path());
        let (copy, home) = (dir.path().join("copy"), dir.path().join("home"));
        fs::create_dir(&home).unwrap();
        s.meta.cwd = copy.join("sub");
        let c = Config::default();
        s.ask("ett".into(), vec![], None, &c).unwrap();
        s.apply(&Event::Native("n".into())).unwrap();
        let path = copy.join("a").display().to_string();
        s.apply(&Event::Changed(Change { path, before: None, after: "1".into(), gone: false })).unwrap();
        s.apply(&Event::Done).unwrap();

        s.go_home(&copy, &home).unwrap();
        let l = Session::load_from(s.folder.clone(), &s.meta.id).unwrap();
        assert_eq!((&l.meta.cwd, l.native.len()), (&home.join("sub"), 0));
        assert_eq!(l.changed_files()[0].path, home.join("a").display().to_string());
        assert!(l.history.last().unwrap().text().contains("merged into"));
        // Not one that has nothing to do with it.
        s.go_home(&copy, dir.path()).unwrap();
        assert_eq!(s.meta.cwd, home.join("sub"));
    }
}
