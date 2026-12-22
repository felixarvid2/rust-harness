//! What our own agent can do: read, search, change files, run commands, fetch
//! pages and keep a plan. Errors are for the model to read, and in English.

use std::{
    collections::HashMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io::Read as _,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use ignore::{WalkBuilder, WalkState};
use serde_json::{Value, json};
use similar::{DiffTag, TextDiff};
use tokio::io::AsyncReadExt;

use crate::{
    check, edit,
    event::{Change, Kind, Step, StepStatus},
    permission::{Access, real},
    wire::{Spec, UNREADABLE},
};

/// The most of a result the model is given.
const MOST: usize = 30_000;
const MOST_LINES: usize = 2000;
const MOST_FOUND: usize = 250;
const MOST_FILE: u64 = 10 << 20;

pub const TASK: &str = "task";
pub const PLAN: &str = "plan";

pub fn specs() -> Vec<Spec> {
    let spec = |name: &str, description: &str, required: &[&str], properties: Value| Spec {
        name: name.into(),
        description: description.into(),
        schema: json!({"type": "object", "properties": properties, "required": required, "additionalProperties": false}),
    };
    let s = |d: &str| json!({"type": "string", "description": d});
    let n = |d: &str| json!({"type": "integer", "description": d});
    let b = |d: &str| json!({"type": "boolean", "description": d});
    vec![
        spec("read", "Read a text file. Lines are numbered: the number and the tab after it are not part of the file. \
            Up to 2000 lines at a time; read several files with several calls at once.",
            &["path"], json!({"path": s("The file, from the working folder or absolute."),
                "from": n("First line, counted from 1."), "limit": n("Number of lines.")})),
        spec("edit", "Replace text in a file. `old` must be found exactly once, with its whitespace, unless `all` is true. \
            Include enough lines around it to make it unique.",
            &["path", "old", "new"], json!({"path": s("The file."), "old": s("The text to replace, exactly."),
                "new": s("The text to put there."), "all": b("Replace every occurrence.")})),
        spec("write", "Create a file, or replace all of it. Read an existing file first. Prefer edit for small changes.",
            &["path", "content"], json!({"path": s("The file. Missing folders are made."), "content": s("All of the new content.")})),
        spec("bash", "Run a command with bash in the working folder. Each call is a new shell: no cd or variable remains to the next. \
            It has no terminal and no input. Processes left running are stopped when it ends. Use read, grep, glob and ls instead of \
            cat, grep, find and ls.",
            &["command"], json!({"command": s("The command."), "description": s("What it does, in a few words, for the user."),
                "timeout": n("Seconds before it is stopped. 120 if left out, 600 at most.")})),
        spec("grep", "Search file contents with a regular expression (Rust syntax). Skips binary files and what .gitignore lists.",
            &["pattern"], json!({"pattern": s("The expression."), "path": s("A file or folder. The working folder if left out."),
                "glob": s("Only files like this: *.rs, src/**/*.ts"), "ignore_case": b("Upper and lower case are the same."),
                "files": b("List the files only, not the lines.")})),
        spec("glob", "Find files by name: **/*.rs. The latest changed first.",
            &["pattern"], json!({"pattern": s("The pattern."), "path": s("Where to look. The working folder if left out.")})),
        spec("ls", "List a folder.", &[], json!({"path": s("The folder. The working folder if left out.")})),
        spec("web_fetch", "Fetch a web page or a file as text. It is not a search engine: the address must be known.",
            &["url"], json!({"url": s("The address, with https://")})),
        spec(PLAN, "Show the user a plan of the work and keep it up to date. For work of three steps or more. \
            Send all steps every time; one at a time is `doing`.",
            &["steps"], json!({"steps": {"type": "array", "items": {"type": "object", "required": ["text", "status"],
                "properties": {"text": s("The step, short."), "status": {"type": "string", "enum": ["todo", "doing", "done"]}}}}})),
        spec(TASK, "Let a helper look into something and report back. It can read, search and fetch but change nothing, and it knows only \
            what you write here. Good for wide searches whose details you do not need. Several can run at once.",
            &["title", "prompt"], json!({"title": s("A few words."), "prompt": s("Everything the helper needs to know, and what to answer.")})),
    ]
}

/// The tools that only look.
pub fn looks(name: &str) -> bool {
    matches!(name, "read" | "grep" | "glob" | "ls" | "web_fetch")
}

/// A call that has been understood.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Read { path: PathBuf, from: usize, limit: usize },
    Edit { path: PathBuf, old: String, new: String, all: bool },
    Write { path: PathBuf, content: String },
    Bash { command: String, timeout: Duration },
    Grep { pattern: String, path: PathBuf, glob: Option<String>, ignore_case: bool, files: bool },
    Glob { pattern: String, path: PathBuf },
    Ls { path: PathBuf },
    Fetch { url: reqwest::Url },
    Plan(Vec<Step>),
    Task { title: String, prompt: String },
}

/// What came of it.
#[derive(Debug, Default, PartialEq)]
pub struct Outcome {
    pub text: String,
    pub failed: bool,
    pub change: Option<Change>,
}

impl Outcome {
    fn ok(text: impl Into<String>) -> Self {
        Self { text: text.into(), ..Default::default() }
    }

    pub fn failed(text: impl Into<String>) -> Self {
        Self { text: text.into(), failed: true, change: None }
    }
}

/// The files as the model last saw them, so that it does not write over
/// something it has not read.
#[derive(Debug, Default, Clone)]
pub struct Seen(Arc<Mutex<HashMap<PathBuf, u64>>>);

impl Seen {
    fn saw(&self, path: &Path, content: &[u8]) {
        self.0.lock().unwrap().insert(path.into(), hash(content));
    }

    fn knows(&self, path: &Path, content: &[u8]) -> bool {
        self.0.lock().unwrap().get(path) == Some(&hash(content))
    }
}

fn hash(content: &[u8]) -> u64 {
    let mut h = DefaultHasher::new();
    content.hash(&mut h);
    h.finish()
}

impl Action {
    pub fn parse(name: &str, args: &Value, cwd: &Path) -> Result<Self, String> {
        if let Some(raw) = args.get(UNREADABLE) {
            let end: String = raw.as_str().unwrap_or_default().chars().rev().take(80).collect::<Vec<_>>().into_iter().rev().collect();
            return Err(format!("the arguments are not valid JSON (they end with: {end:?}). Nothing was done. Try again, with less at a time."));
        }
        // Models have learnt other names in other places.
        let get = |k: &str| {
            let other: &[&str] = match k {
                "path" => &["file_path", "filePath", "filename", "file", "directory", "dir"],
                "old" => &["old_string", "oldString", "old_str", "old_text", "search"],
                "new" => &["new_string", "newString", "new_str", "new_text", "replace"],
                "all" => &["replace_all", "replaceAll"],
                "content" => &["contents", "file_text", "text"],
                "command" => &["cmd", "script"],
                "from" => &["offset", "start_line", "start"],
                "pattern" => &["query", "regex"],
                "glob" => &["include"],
                "files" => &["files_only"],
                "ignore_case" => &["case_insensitive", "-i"],
                _ => &[],
            };
            args.get(k).or_else(|| other.iter().find_map(|o| args.get(o)))
        };
        let text = |k: &str| match get(k) {
            Some(Value::String(s)) => Ok(s.clone()),
            Some(Value::Null) | None => {
                let given: Vec<&str> = args.as_object().into_iter().flat_map(|a| a.keys().map(String::as_str)).collect();
                let given = if given.is_empty() { "nothing".into() } else { given.join(", ") };
                Err(format!("{k} is missing: the call had {given}. Nothing was done. Call {name} again with all it needs."))
            }
            Some(v) => Ok(v.to_string()),
        };
        let some = |k: &str| get(k).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
        // Small models write numbers and truths as text.
        let number = |k: &str| get(k).and_then(|v| v.as_u64().or_else(|| v.as_str()?.parse().ok()));
        let truth = |k: &str| get(k).is_some_and(|v| v == true || v == "true");
        let path = || {
            text("path").and_then(|p| {
                if p.is_empty() { Err("path is empty".to_string()) } else { Ok(real(cwd, &p)) }
            })
        };
        let place = || real(cwd, some("path").as_deref().unwrap_or("."));
        Ok(match name {
            "read" => Action::Read {
                path: path()?,
                from: number("from").unwrap_or(1).max(1) as usize,
                limit: number("limit").unwrap_or(MOST_LINES as u64).clamp(1, MOST_LINES as u64) as usize,
            },
            "edit" => Action::Edit { path: path()?, old: text("old")?, new: text("new")?, all: truth("all") },
            "write" => Action::Write { path: path()?, content: text("content")? },
            "bash" => {
                let command = text("command")?;
                if command.trim().is_empty() {
                    return Err("command is empty".into());
                }
                Action::Bash { command, timeout: Duration::from_secs(number("timeout").unwrap_or(120).clamp(1, 600)) }
            }
            "grep" => Action::Grep {
                pattern: text("pattern")?,
                path: place(),
                glob: some("glob"),
                ignore_case: truth("ignore_case"),
                files: truth("files"),
            },
            "glob" => Action::Glob { pattern: text("pattern")?, path: place() },
            "ls" => Action::Ls { path: place() },
            "web_fetch" => {
                let url = reqwest::Url::parse(text("url")?.trim()).map_err(|e| format!("url: {e}"))?;
                if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
                    return Err("url: only http and https".into());
                }
                Action::Fetch { url }
            }
            PLAN => {
                let steps = args.get("steps").and_then(Value::as_array).ok_or("steps is missing")?;
                let step = |s: &Value| {
                    let text = s.get("text").or_else(|| s.get("content")).and_then(Value::as_str).or(s.as_str())?;
                    let status = match s.get("status").and_then(Value::as_str) {
                        Some("doing" | "in_progress") => StepStatus::Doing,
                        Some("done" | "completed") => StepStatus::Done,
                        _ => StepStatus::Todo,
                    };
                    Some(Step { text: text.into(), status })
                };
                Action::Plan(steps.iter().filter_map(step).collect())
            }
            TASK => Action::Task { title: some("title").unwrap_or_else(|| "…".into()), prompt: text("prompt")? },
            other => return Err(format!("there is no tool called {other}. Look at the names of those you have.")),
        })
    }

    pub fn access(&self) -> Access {
        match self {
            Action::Read { path, .. } | Action::Ls { path } | Action::Grep { path, .. } | Action::Glob { path, .. } => {
                Access::Read(path.clone())
            }
            Action::Edit { path, .. } | Action::Write { path, .. } => Access::Write(path.clone()),
            Action::Bash { command, .. } => Access::Run(command.clone()),
            Action::Fetch { url } => Access::Web(url.host_str().unwrap_or_default().into()),
            Action::Plan(_) | Action::Task { .. } => Access::None,
        }
    }

    pub fn kind(&self) -> Kind {
        match self {
            Action::Read { .. } | Action::Ls { .. } => Kind::Read,
            Action::Edit { .. } | Action::Write { .. } => Kind::Edit,
            Action::Bash { .. } => Kind::Run,
            Action::Grep { .. } | Action::Glob { .. } => Kind::Search,
            Action::Fetch { .. } => Kind::Web,
            Action::Task { .. } => Kind::Agent,
            Action::Plan(_) => Kind::Other,
        }
    }

    /// One line for the user.
    pub fn title(&self, cwd: &Path) -> String {
        let short = |p: &Path| match p.strip_prefix(cwd) {
            Ok(r) if r.as_os_str().is_empty() => ".".to_string(),
            Ok(r) => r.display().to_string(),
            Err(_) => crate::paths::short(p),
        };
        let at = |p: &Path| if p == cwd { String::new() } else { format!("  {}", short(p)) };
        match self {
            Action::Read { path, from, .. } if *from > 1 => format!("{}:{from}", short(path)),
            Action::Read { path, .. } | Action::Edit { path, .. } | Action::Write { path, .. } | Action::Ls { path } => short(path),
            Action::Bash { command, .. } => {
                let mut lines = command.trim().lines();
                let first = lines.next().unwrap_or_default().to_string();
                if lines.next().is_some() { format!("{first} …") } else { first }
            }
            Action::Grep { pattern, path, glob, .. } => {
                format!("{pattern}{}{}", at(path), glob.as_ref().map(|g| format!("  {g}")).unwrap_or_default())
            }
            Action::Glob { pattern, path } => format!("{pattern}{}", at(path)),
            Action::Fetch { url } => url.to_string(),
            Action::Plan(steps) => format!("{}", steps.len()),
            Action::Task { title, .. } => title.clone(),
        }
    }

    /// The file as it would become: for the question, before anything is done.
    pub fn preview(&self, seen: &Seen) -> Result<Option<Change>, String> {
        Ok(self.change(seen)?.map(|c| c.0))
    }

    /// The change, and the lines where an edit ends up.
    #[allow(clippy::type_complexity)]
    fn change(&self, seen: &Seen) -> Result<Option<(Change, Option<(usize, usize)>)>, String> {
        let (path, before) = match self {
            Action::Edit { path, .. } | Action::Write { path, .. } => match fs::metadata(path) {
                Ok(m) if m.is_dir() => return Err(format!("{} is a folder", path.display())),
                Ok(m) if m.len() > MOST_FILE => return Err("the file is too large".into()),
                Ok(_) => (path, Some(fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => (path, None),
                Err(e) => return Err(format!("{}: {e}", path.display())),
            },
            _ => return Ok(None),
        };
        let before = match before {
            Some(b) => {
                let known = seen.knows(path, &b);
                let text = String::from_utf8(b).map_err(|_| "the file is not text (UTF-8)")?;
                if matches!(self, Action::Write { .. }) && !known && !text.is_empty() {
                    return Err("the file exists and has not been read, or has changed since. Read it first.".into());
                }
                Some(text)
            }
            None => None,
        };
        let mut place = None;
        let after = match self {
            Action::Write { content, .. } => content.clone(),
            Action::Edit { old, new, all, .. } => {
                let text = before.as_deref().ok_or("there is no such file")?;
                let (after, line, count) = edit::replace(text, old, new, *all)?;
                place = Some((line, count));
                after
            }
            _ => unreachable!(),
        };
        if before.as_deref() == Some(after.as_str()) {
            return Err("that changes nothing".into());
        }
        Ok(Some((Change { path: path.display().to_string(), before, after }, place)))
    }

    /// Do it. `more` hears the output of a command as it comes. A call that is
    /// dropped half way takes its processes with it.
    pub async fn run(self, cwd: &Path, seen: &Seen, more: &(dyn Fn(&str) + Send + Sync)) -> Outcome {
        match self {
            Action::Bash { command, timeout } => bash(&command, cwd, timeout, more).await,
            Action::Fetch { url } => fetch(url).await,
            Action::Plan(_) => Outcome::ok("The user sees the plan."),
            Action::Task { .. } => Outcome::failed("not possible here"),
            quiet => {
                let (cwd, seen) = (cwd.to_path_buf(), seen.clone());
                let mut done = tokio::task::spawn_blocking(move || quiet.on_disk(&cwd, &seen))
                    .await
                    .unwrap_or_else(|e| Outcome::failed(e.to_string()));
                if let Some(c) = &done.change
                    && let Some(why) = check::trouble(Path::new(&c.path), &c.after).await
                {
                    done.text.push_str(&format!("\nBut it is not valid as it is now: {why}"));
                }
                done
            }
        }
    }

    fn on_disk(self, cwd: &Path, seen: &Seen) -> Outcome {
        let done = match &self {
            Action::Read { path, from, limit } => read(path, *from, *limit, seen),
            Action::Ls { path } => ls(path),
            Action::Grep { pattern, path, glob, ignore_case, files } => {
                grep(cwd, pattern, path, glob.as_deref(), *ignore_case, *files)
            }
            Action::Glob { pattern, path } => glob(cwd, pattern, path),
            Action::Edit { .. } | Action::Write { .. } => {
                // Looked at again: the file may have changed while the user thought.
                let (change, place) = match self.change(seen) {
                    Ok(Some(c)) => c,
                    Ok(None) => return Outcome::failed("nothing to do"),
                    Err(e) => return Outcome::failed(e),
                };
                return match put(Path::new(&change.path), &change.after) {
                    Ok(()) => {
                        seen.saw(Path::new(&change.path), change.after.as_bytes());
                        let mut text = String::from(if change.before.is_none() { "The file was created." } else { "The file was changed." });
                        // Saves the model from reading it again to be sure.
                        if let Some((line, count)) = place {
                            let from = line.saturating_sub(2).max(1);
                            text.push_str(&format!(" It says now:\n{}", edit::numbered(&change.after, from, line - from + count + 2)));
                        }
                        if let Some(note) = change.before.as_ref().and_then(|b| edit::lost(b, &change.after)) {
                            text.push_str(&format!("\n{note}"));
                        }
                        Outcome { text, failed: false, change: Some(change) }
                    }
                    Err(e) => Outcome::failed(format!("{}: {e}", change.path)),
                };
            }
            _ => Err("not possible here".into()),
        };
        match done {
            Ok(text) => Outcome::ok(text),
            Err(e) => Outcome::failed(e),
        }
    }
}

// --- files --------------------------------------------------------------------------

/// Write in place, so that links, owner and mode stay as they are.
pub fn put(path: &Path, content: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, content)
}

/// A unified diff, as git shows it.
pub fn diff(c: &Change) -> String {
    let before = c.before.as_deref().unwrap_or_default();
    TextDiff::configure()
        .timeout(Duration::from_millis(500))
        .diff_lines(before, &c.after)
        .unified_diff()
        .context_radius(3)
        .missing_newline_hint(false)
        .to_string()
}

/// How many lines came and went.
pub fn count_lines(before: &str, after: &str) -> (usize, usize) {
    let diff = TextDiff::configure().timeout(Duration::from_millis(200)).diff_lines(before, after);
    diff.ops().iter().fold((0, 0), |(plus, minus), op| match op.tag() {
        DiffTag::Equal => (plus, minus),
        _ => (plus + op.new_range().len(), minus + op.old_range().len()),
    })
}

fn read(path: &Path, from: usize, limit: usize, seen: &Seen) -> Result<String, String> {
    let err = |e: std::io::Error| format!("{}: {e}", path.display());
    let meta = fs::metadata(path).map_err(err)?;
    if meta.is_dir() {
        return ls(path);
    }
    if !meta.is_file() {
        return Err("not an ordinary file".into());
    }
    if meta.len() > MOST_FILE {
        return Err(format!("the file is {} MB: search it with grep, or cut out a part with bash", meta.len() >> 20));
    }
    let bytes = fs::read(path).map_err(err)?;
    if bytes.iter().take(8000).any(|b| *b == 0) {
        return Err("a binary file".into());
    }
    seen.saw(path, &bytes);
    let text = String::from_utf8_lossy(&bytes);
    let total = text.lines().count();
    if total == 0 {
        return Ok("(the file is empty)".into());
    }
    if from > total {
        return Err(format!("the file has only {total} lines"));
    }
    let mut out = String::new();
    let mut last = from;
    for (n, line) in text.lines().enumerate().skip(from - 1).take(limit) {
        let line = cut(line, 2000);
        if out.len() + line.len() > MOST && !out.is_empty() {
            break;
        }
        out.push_str(&format!("{}\t{line}\n", n + 1));
        last = n + 1;
    }
    if last < total {
        out.push_str(&format!("(lines {from}-{last} of {total}; go on with from = {})\n", last + 1));
    }
    Ok(out)
}

fn cut(line: &str, most: usize) -> std::borrow::Cow<'_, str> {
    match line.char_indices().nth(most) {
        Some((i, _)) => format!("{} … ({} more bytes)", &line[..i], line.len() - i).into(),
        None => line.into(),
    }
}

fn ls(path: &Path) -> Result<String, String> {
    let mut names = Vec::new();
    for e in fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))?.flatten() {
        let mut name = e.file_name().to_string_lossy().into_owned();
        if e.path().is_dir() {
            name.push('/');
        }
        names.push(name);
    }
    names.sort_by_key(|n| (!n.ends_with('/'), n.to_lowercase()));
    let total = names.len();
    names.truncate(500);
    let mut out = names.join("\n");
    if total > names.len() {
        out.push_str(&format!("\n({} more)", total - names.len()));
    }
    Ok(if out.is_empty() { "(empty)".into() } else { out })
}

/// All files under a folder, but for what .gitignore lists.
fn walk(path: &Path, glob: Option<&str>) -> Result<WalkBuilder, String> {
    if !path.exists() {
        return Err(format!("{}: there is no such file or folder", path.display()));
    }
    let mut b = WalkBuilder::new(path);
    b.hidden(false).require_git(false).filter_entry(|e| e.file_name() != ".git");
    if let Some(g) = glob {
        let mut o = ignore::overrides::OverrideBuilder::new(path);
        o.add(g).map_err(|e| format!("glob: {e}"))?;
        b.overrides(o.build().map_err(|e| format!("glob: {e}"))?);
    }
    Ok(b)
}

fn shown(p: &Path, cwd: &Path) -> String {
    p.strip_prefix(cwd).unwrap_or(p).display().to_string()
}

/// Read a file into the same room as the one before it. False: it is not text,
/// or too large.
fn text_of(path: &Path, bytes: &mut Vec<u8>) -> bool {
    use std::io::Read;
    bytes.clear();
    let Ok(f) = fs::File::open(path) else { return false };
    let read = f.take(MOST_FILE + 1).read_to_end(bytes);
    read.is_ok() && bytes.len() as u64 <= MOST_FILE && memchr::memchr(0, &bytes[..bytes.len().min(8000)]).is_none()
}

/// The lines where the expression is found, with their numbers. The text is
/// searched as a whole, which is much faster than line by line.
fn matching(find: &regex::bytes::Regex, bytes: &[u8]) -> Vec<String> {
    let mut lines = Vec::new();
    let (mut at, mut number, mut counted) = (0, 1, 0);
    while let Some(m) = find.find_at(bytes, at) {
        // The end of the last line is not a line.
        if m.start() == bytes.len() && bytes.last().is_none_or(|b| *b == b'\n') {
            break;
        }
        let from = memchr::memrchr(b'\n', &bytes[..m.start()]).map_or(0, |i| i + 1);
        let to = memchr::memchr(b'\n', &bytes[m.start()..]).map_or(bytes.len(), |i| m.start() + i);
        number += memchr::memchr_iter(b'\n', &bytes[counted..from]).count();
        counted = from;
        // What reaches over the end of a line has to be found in the line itself.
        if m.end() <= to || find.is_match(&bytes[from..to]) {
            lines.push(format!("{number}: {}", cut(String::from_utf8_lossy(&bytes[from..to]).trim_end(), 300)));
        }
        at = to + 1;
        if at > bytes.len() || lines.len() > MOST_FOUND * 20 {
            break;
        }
    }
    lines
}

fn grep(cwd: &Path, pattern: &str, path: &Path, glob: Option<&str>, ignore_case: bool, files: bool) -> Result<String, String> {
    let find = regex::bytes::RegexBuilder::new(pattern)
        .case_insensitive(ignore_case)
        .multi_line(true)
        .build()
        .map_err(|e| format!("pattern: {e}"))?;
    let found: Mutex<Vec<(PathBuf, Vec<String>)>> = Mutex::default();
    let count = std::sync::atomic::AtomicUsize::new(0);
    walk(path, glob)?.build_parallel().run(|| {
        // Each thread has its own expression and room for a file, and uses them again.
        let (find, mut bytes, found, count) = (find.clone(), Vec::new(), &found, &count);
        Box::new(move |entry| {
            use std::sync::atomic::Ordering::Relaxed;
            if count.load(Relaxed) > MOST_FOUND * 20 {
                return WalkState::Quit;
            }
            let Ok(entry) = entry else { return WalkState::Continue };
            if !entry.file_type().is_some_and(|t| t.is_file()) || !text_of(entry.path(), &mut bytes) {
                return WalkState::Continue;
            }
            let lines = if files { find.is_match(&bytes).then(Vec::new) } else { Some(matching(&find, &bytes)).filter(|l| !l.is_empty()) };
            if let Some(lines) = lines {
                count.fetch_add(lines.len().max(1), Relaxed);
                found.lock().unwrap().push((entry.into_path(), lines));
            }
            WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap();
    if found.is_empty() {
        return Ok("(nothing found)".into());
    }
    found.sort();
    let total: usize = found.iter().map(|(_, l)| l.len().max(1)).sum();
    let mut out = String::new();
    let mut shown_lines = 0;
    'all: for (p, lines) in &found {
        out.push_str(&shown(p, cwd));
        out.push('\n');
        if files {
            shown_lines += 1;
        }
        for l in lines {
            if shown_lines >= MOST_FOUND || out.len() > MOST {
                break 'all;
            }
            out.push_str(&format!("  {l}\n"));
            shown_lines += 1;
        }
        if shown_lines >= MOST_FOUND || out.len() > MOST {
            break;
        }
    }
    if shown_lines < total {
        out.push_str(&format!("({shown_lines} of {total} or more shown: narrow the search)\n"));
    }
    Ok(out)
}

fn glob(cwd: &Path, pattern: &str, path: &Path) -> Result<String, String> {
    let find = globset::GlobBuilder::new(pattern.trim_start_matches("./"))
        .literal_separator(true)
        .build()
        .map_err(|e| format!("pattern: {e}"))?
        .compile_matcher();
    let found: Mutex<Vec<(SystemTime, PathBuf)>> = Mutex::default();
    walk(path, None)?.build_parallel().run(|| {
        Box::new(|e| {
            let Ok(e) = e else { return WalkState::Continue };
            let p = e.path();
            if e.file_type().is_some_and(|t| t.is_file())
                && (find.is_match(p.strip_prefix(path).unwrap_or(p)) || find.is_match(p))
            {
                let time = e.metadata().ok().and_then(|m| m.modified().ok()).unwrap_or(SystemTime::UNIX_EPOCH);
                found.lock().unwrap().push((time, e.into_path()));
            }
            WalkState::Continue
        })
    });
    let mut found = found.into_inner().unwrap();
    if found.is_empty() {
        return Ok("(nothing found)".into());
    }
    found.sort_by(|a, b| b.cmp(a));
    let total = found.len();
    let mut out: Vec<String> = found.iter().take(MOST_FOUND).map(|(_, p)| shown(p, cwd)).collect();
    if total > out.len() {
        out.push(format!("({} more)", total - out.len()));
    }
    Ok(out.join("\n"))
}

// --- commands -------------------------------------------------------------------------

/// Takes the whole family of processes with it when dropped.
pub struct Family(pub i32);

impl Drop for Family {
    fn drop(&mut self) {
        // SAFETY: a signal to the group that we made for the command.
        unsafe { libc::killpg(self.0, libc::SIGKILL) };
    }
}

async fn bash(command: &str, cwd: &Path, timeout: Duration, more: &(dyn Fn(&str) + Send + Sync)) -> Outcome {
    // One pipe for both, so that errors come where they belong in the output.
    let (reader, writer) = match std::io::pipe() {
        Ok(p) => p,
        Err(e) => return Outcome::failed(e.to_string()),
    };
    let other = match writer.try_clone() {
        Ok(w) => w,
        Err(e) => return Outcome::failed(e.to_string()),
    };
    let child = {
        let mut c = tokio::process::Command::new("bash");
        c.args(["-c", command])
            .current_dir(cwd)
            .stdin(Stdio::null())
            .stdout(writer)
            .stderr(other)
            .envs([("PAGER", "cat"), ("GIT_PAGER", "cat"), ("GIT_TERMINAL_PROMPT", "0"), ("TERM", "dumb"), ("NO_COLOR", "1")])
            .process_group(0)
            .kill_on_drop(true);
        c.spawn()
    };
    let mut child = match child {
        Ok(c) => c,
        Err(e) => return Outcome::failed(format!("bash: {e}")),
    };
    let family = child.id().map(|id| Family(id as i32));
    let reader = std::os::fd::OwnedFd::from(reader);
    let mut reader = match tokio::net::unix::pipe::Receiver::from_owned_fd(reader) {
        Ok(r) => r,
        Err(e) => return Outcome::failed(e.to_string()),
    };
    let mut kept = Kept::default();
    let mut letters = Letters::default();
    let mut buffer = vec![0u8; 16 << 10];
    let late = tokio::time::sleep(timeout);
    tokio::pin!(late);
    let mut status = None;
    let mut open = true;
    // A process left behind may hold the pipe: do not wait for that one.
    let mut grace: Option<tokio::time::Instant> = None;
    let timed_out = loop {
        if status.is_some() && !open {
            break false;
        }
        let end = grace.unwrap_or_else(|| tokio::time::Instant::now() + Duration::from_secs(3600));
        tokio::select! {
            r = reader.read(&mut buffer), if open => match r {
                Ok(0) | Err(_) => open = false,
                Ok(n) => {
                    let text = letters.push(&buffer[..n]);
                    more(&text);
                    kept.push(&text);
                }
            },
            s = child.wait(), if status.is_none() => {
                status = Some(s);
                grace = Some(tokio::time::Instant::now() + Duration::from_millis(300));
            }
            () = tokio::time::sleep_until(end), if grace.is_some() => break false,
            () = &mut late => break true,
        }
    };
    drop(family);
    let mut text = kept.end();
    if timed_out {
        text.push_str(&format!(
            "\n(It was not done after {} s and was stopped, with all it had started. If it needs longer, set timeout; if it never ends, \
            like a server, start it with & and use it in the same command.)",
            timeout.as_secs()
        ));
        return Outcome::failed(text.trim_start().to_string());
    }
    let status = match status {
        Some(Ok(s)) => s,
        Some(Err(e)) => return Outcome::failed(e.to_string()),
        None => return Outcome::failed("it never ended"),
    };
    if status.success() {
        return Outcome::ok(if text.trim().is_empty() { "(no output)".into() } else { text });
    }
    let why = match status.code() {
        Some(c) => format!("exit status {c}"),
        None => format!("{status}"),
    };
    Outcome::failed(format!("{}\n({why})", text.trim_end()).trim_start().to_string())
}

/// Bytes to text, though a letter may be cut in two.
#[derive(Default)]
struct Letters(Vec<u8>);

impl Letters {
    fn push(&mut self, bytes: &[u8]) -> String {
        self.0.extend_from_slice(bytes);
        let keep = match std::str::from_utf8(&self.0) {
            Err(e) if e.error_len().is_none() => self.0.len() - e.valid_up_to(),
            _ => 0,
        };
        let rest = self.0.split_off(self.0.len() - keep);
        
        String::from_utf8_lossy(&std::mem::replace(&mut self.0, rest)).into_owned()
    }
}

/// The beginning and the end of a long output: the end says how it went.
#[derive(Default)]
struct Kept {
    head: String,
    tail: String,
    lost: usize,
}

impl Kept {
    fn push(&mut self, text: &str) {
        let room = (MOST / 4).saturating_sub(self.head.len());
        let split = floor(text, room);
        let split = if self.tail.is_empty() { split } else { 0 };
        self.head.push_str(&text[..split]);
        self.tail.push_str(&text[split..]);
        let most = MOST * 3 / 4;
        if self.tail.len() > most * 2 {
            let from = ceil(&self.tail, self.tail.len() - most);
            self.lost += from;
            self.tail.drain(..from);
        }
    }

    fn end(mut self) -> String {
        let most = MOST * 3 / 4;
        if self.tail.len() > most {
            let from = ceil(&self.tail, self.tail.len() - most);
            self.lost += from;
            self.tail.drain(..from);
        }
        let middle = if self.lost > 0 { format!("\n… ({} bytes left out) …\n", self.lost) } else { String::new() };
        plain(&[self.head, middle, self.tail].concat())
    }
}

fn floor(s: &str, mut i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

fn ceil(s: &str, mut i: usize) -> usize {
    while i < s.len() && !s.is_char_boundary(i) {
        i += 1;
    }
    i.min(s.len())
}

/// Without colours and other orders to a terminal, and with only the last of
/// each line that was drawn over and over.
pub fn plain(text: &str) -> String {
    static CODES: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let codes = CODES.get_or_init(|| {
        regex::Regex::new(r"\x1b(\[[0-9;?]*[ -/]*[@-~]|\][^\x07\x1b]*(\x07|\x1b\\)|[@-Z\\-_])").expect("a fixed expression")
    });
    let text = codes.replace_all(text, "");
    if !text.contains('\r') {
        return text.into_owned();
    }
    let line = |l: &str| l.trim_end_matches('\r').rsplit('\r').next().unwrap_or_default().to_string();
    text.split('\n').map(line).collect::<Vec<_>>().join("\n")
}

// --- the web ----------------------------------------------------------------------------

async fn fetch(url: reqwest::Url) -> Outcome {
    const MOST_BYTES: usize = 3 << 20;
    let near = url.host_str().is_some_and(crate::providers::is_near);
    let host = url.host_str().map(str::to_string);
    let client = reqwest::Client::builder()
        .user_agent(concat!("Mozilla/5.0 (compatible; Loriner/", env!("CARGO_PKG_VERSION"), ")"))
        .timeout(Duration::from_secs(40))
        // The user said yes to one site: another one is a new question.
        .redirect(reqwest::redirect::Policy::custom(move |a| {
            if a.previous().len() > 8 || a.url().host_str().map(str::to_string) != host { a.stop() } else { a.follow() }
        }));
    let client = if near { client.no_proxy() } else { client };
    let reply = match client.build() {
        Ok(c) => c.get(url).send().await,
        Err(e) => return Outcome::failed(e.to_string()),
    };
    let mut reply = match reply {
        Ok(r) => r,
        Err(e) => return Outcome::failed(crate::wire::explain(&e)),
    };
    let status = reply.status();
    if status.is_redirection() {
        let to = reply.headers().get("location").and_then(|l| l.to_str().ok()).unwrap_or_default();
        let to = reply.url().join(to).map(|u| u.to_string()).unwrap_or_default();
        return Outcome::failed(format!("the page has moved to {to}: fetch that instead"));
    }
    let kind = reply.headers().get("content-type").and_then(|v| v.to_str().ok()).unwrap_or_default().to_lowercase();
    let mut bytes = Vec::new();
    while let Ok(Some(c)) = reply.chunk().await {
        bytes.extend_from_slice(&c);
        if bytes.len() > MOST_BYTES {
            break;
        }
    }
    if bytes.iter().take(4000).any(|b| *b == 0) {
        return Outcome::failed(format!("not text ({kind})"));
    }
    let text = String::from_utf8_lossy(&bytes);
    let html = kind.contains("html") || text.trim_start().get(..9).is_some_and(|t| t.eq_ignore_ascii_case("<!doctype"));
    let text = if html { page_text(&text) } else { text.into_owned() };
    let end = floor(&text, MOST);
    let mut out = text[..end].to_string();
    if end < text.len() {
        out.push_str("\n(cut here)");
    }
    if status.is_success() { Outcome::ok(out) } else { Outcome::failed(format!("{status}\n{}", &out[..floor(&out, 2000)])) }
}

/// The readable part of a web page, with its links.
fn page_text(html: &str) -> String {
    let mut out = String::new();
    let mut rest = html;
    let mut href: Option<String> = None;
    let mut pre = 0usize;
    while let Some(at) = rest.find('<') {
        words(&rest[..at], pre > 0, &mut out);
        rest = &rest[at..];
        if rest.starts_with("<!--") {
            rest = rest.find("-->").map_or("", |e| &rest[e + 3..]);
            continue;
        }
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        rest = &rest[end + 1..];
        let closing = tag.starts_with('/');
        let name: String =
            tag.trim_start_matches('/').chars().take_while(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        if !closing && ["script", "style", "svg", "noscript", "template", "head"].contains(&name.as_str()) && !tag.ends_with('/') {
            let close = format!("</{name}");
            let low = rest.to_ascii_lowercase();
            rest = low.find(&close).map_or("", |e| &rest[e..]);
            continue;
        }
        match (name.as_str(), closing) {
            ("a", false) => href = attribute(tag, "href").filter(|h| h.starts_with("http")),
            ("a", true) => {
                if let Some(h) = href.take() {
                    out.push_str(&format!(" ({h})"));
                }
            }
            ("h1" | "h2" | "h3" | "h4", false) => {
                out.push_str("\n\n");
                out.push_str(&"#".repeat(name[1..].parse().unwrap_or(1)));
                out.push(' ');
            }
            ("li", false) => out.push_str("\n- "),
            ("td" | "th", true) => out.push_str(" | "),
            ("pre", false) => {
                pre += 1;
                out.push_str("\n```\n");
            }
            ("pre", true) => {
                pre = pre.saturating_sub(1);
                out.push_str("\n```\n");
            }
            ("p" | "div" | "br" | "tr" | "section" | "article" | "h1" | "h2" | "h3" | "h4" | "ul" | "ol" | "table" | "header", _) => {
                out.push('\n');
            }
            _ => {}
        }
    }
    words(rest, false, &mut out);
    // No more than one empty line in a row.
    let mut lines: Vec<&str> = Vec::new();
    for l in out.lines().map(str::trim_end) {
        if !(l.trim().is_empty() && lines.last().is_none_or(|p| p.trim().is_empty())) {
            lines.push(l);
        }
    }
    lines.join("\n")
}

fn attribute(tag: &str, name: &str) -> Option<String> {
    let from = tag.find(&format!("{name}=\""))? + name.len() + 2;
    let len = tag[from..].find('"')?;
    Some(tag[from..from + len].replace("&amp;", "&"))
}

fn words(text: &str, as_is: bool, out: &mut String) {
    let mut t = text.to_string();
    if t.contains('&') {
        for (a, b) in [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&#39;", "'"), ("&#x27;", "'"), ("&nbsp;", " "),
            ("&auml;", "ä"), ("&aring;", "å"), ("&ouml;", "ö"), ("&ndash;", "–"), ("&mdash;", "—"), ("&amp;", "&")]
        {
            t = t.replace(a, b);
        }
    }
    if as_is {
        out.push_str(&t);
        return;
    }
    for c in t.chars() {
        if !c.is_whitespace() {
            out.push(c);
        } else if !out.ends_with(char::is_whitespace) && !out.is_empty() {
            out.push(' ');
        }
    }
}

/// Read a picture for the model, as large as providers take.
pub fn image(path: &Path) -> Result<crate::event::Image, String> {
    let mut file = fs::File::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let size = file.metadata().map_err(|e| e.to_string())?.len();
    if size > 5 << 20 {
        return Err(format!("{}: {} MB, 5 MB at most", path.display(), size >> 20));
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    image_of(&bytes).ok_or_else(|| format!("{}: only PNG, JPEG, GIF and WebP", path.display()))
}

/// The same for one that is not a file: pasted.
pub fn image_of(bytes: &[u8]) -> Option<crate::event::Image> {
    let media = match bytes.get(..12) {
        Some([0x89, b'P', b'N', b'G', ..]) => "image/png",
        Some([0xff, 0xd8, 0xff, ..]) => "image/jpeg",
        Some([b'G', b'I', b'F', b'8', ..]) => "image/gif",
        Some([b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P']) => "image/webp",
        _ => return None,
    };
    Some(crate::event::Image { media: media.into(), base64: base64(bytes) })
}

fn base64(bytes: &[u8]) -> String {
    const LETTERS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = u32::from(c[0]) << 16 | u32::from(*c.get(1).unwrap_or(&0)) << 8 | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(LETTERS[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn run(name: &str, args: Value, cwd: &Path, seen: &Seen) -> Outcome {
        match Action::parse(name, &args, cwd) {
            Ok(a) => a.run(cwd, seen, &|_| {}).await,
            Err(e) => Outcome::failed(e),
        }
    }

    #[tokio::test]
    async fn files() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let seen = Seen::default();
        let made = run("write", json!({"path": "a/b.txt", "content": "ett\ntvå\ntre\n"}), &cwd, &seen).await;
        assert!(!made.failed, "{made:?}");
        assert_eq!(run("read", json!({"path": "a/b.txt", "from": 2, "limit": "1"}), &cwd, &seen).await.text,
            "2\ttvå\n(lines 2-2 of 3; go on with from = 3)\n");
        let edit = run("edit", json!({"path": "a/b.txt", "old": "två", "new": "2"}), &cwd, &seen).await;
        assert_eq!(diff(edit.change.as_ref().unwrap()), "@@ -1,3 +1,3 @@\n ett\n-två\n+2\n tre\n");
        assert!(run("edit", json!({"path": "a/b.txt", "old": "t", "new": "T"}), &cwd, &seen).await.text.contains("3 times"));
        fs::write(cwd.join("a/b.txt"), "ändrad av någon annan").unwrap();
        assert!(run("write", json!({"path": "a/b.txt", "content": "x"}), &cwd, &seen).await.failed);
        fs::write(cwd.join("w.txt"), "a\r\nb\r\n").unwrap();
        run("edit", json!({"path": "w.txt", "old": "a\nb", "new": "c\nd"}), &cwd, &seen).await;
        assert_eq!(fs::read_to_string(cwd.join("w.txt")).unwrap(), "c\r\nd\r\n");
    }

    #[tokio::test]
    async fn searching() {
        let dir = tempfile::tempdir().unwrap();
        let cwd = dir.path().canonicalize().unwrap();
        let seen = Seen::default();
        fs::create_dir_all(cwd.join("src/x")).unwrap();
        fs::write(cwd.join(".gitignore"), "target\n").unwrap();
        fs::create_dir(cwd.join("target")).unwrap();
        fs::write(cwd.join("target/a.rs"), "hemlig").unwrap();
        fs::write(cwd.join("src/x/a.rs"), "fn hemlig() {}\nfn b() {}\n").unwrap();
        fs::write(cwd.join("src/b.md"), "hemlig").unwrap();
        assert_eq!(run("grep", json!({"pattern": "^fn hem"}), &cwd, &seen).await.text, "src/x/a.rs\n  1: fn hemlig() {}\n");
        assert_eq!(run("grep", json!({"pattern": "HEMLIG", "glob": "*.md", "ignore_case": true}), &cwd, &seen).await.text, "src/b.md\n  1: hemlig\n");
        assert_eq!(run("grep", json!({"pattern": "hemlig", "files": true}), &cwd, &seen).await.text, "src/b.md\nsrc/x/a.rs\n");
        assert_eq!(run("glob", json!({"pattern": "**/*.rs"}), &cwd, &seen).await.text, "src/x/a.rs");
        assert_eq!(run("ls", json!({}), &cwd, &seen).await.text, "src/\ntarget/\n.gitignore");
        assert!(run("grep", json!({"pattern": "("}), &cwd, &seen).await.failed);
    }

    #[tokio::test]
    async fn commands() {
        let cwd = std::env::temp_dir();
        let seen = Seen::default();
        assert_eq!(run("bash", json!({"command": "echo å; echo fel >&2"}), &cwd, &seen).await.text, "å\nfel\n");
        let bad = run("bash", json!({"command": "echo x; exit 3"}), &cwd, &seen).await;
        assert_eq!((bad.failed, bad.text.as_str()), (true, "x\n(exit status 3)"));
        let start = std::time::Instant::now();
        let late = run("bash", json!({"command": "echo före; sleep 30", "timeout": 1}), &cwd, &seen).await;
        assert!(late.failed && late.text.contains("före") && late.text.contains("not done after 1 s"));
        // One left behind neither holds us up nor lives on.
        let left = run("bash", json!({"command": "sleep 31.4159 & echo klar"}), &cwd, &seen).await;
        assert_eq!(left.text, "klar\n");
        assert!(start.elapsed() < Duration::from_secs(5));
        tokio::time::sleep(Duration::from_millis(100)).await;
        let look = std::process::Command::new("pgrep").args(["-f", "^sleep 31.4159"]).output().unwrap();
        assert!(look.stdout.is_empty());
        let long = run("bash", json!({"command": "seq 1 100000"}), &cwd, &seen).await.text;
        assert!(long.len() < MOST + 200 && long.starts_with("1\n2\n") && long.ends_with("100000\n") && long.contains("left out"));
    }

    #[test]
    fn matching_is_the_same_as_line_by_line() {
        let texts = ["", "\n", "a", "a\n", "ab\nxa\n\na b\r\nlast a", "\n\na\n\n", "å a\nä\n"];
        for expression in ["a", "^a", "a$", "^$", "x|b", "[^a]$", "", "a.*b"] {
            let find = regex::bytes::RegexBuilder::new(expression).multi_line(true).build().unwrap();
            for t in texts {
                let slow: Vec<String> = t
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| find.is_match(l.as_bytes()))
                    .map(|(n, l)| format!("{}: {}", n + 1, l.trim_end()))
                    .collect();
                // With \r\n a line has one letter more than lines() says.
                if !t.contains('\r') || !expression.contains('$') {
                    assert_eq!(matching(&find, t.as_bytes()), slow, "{expression:?} in {t:?}");
                }
            }
        }
    }

    #[test]
    fn what_a_terminal_would_show() {
        assert_eq!(plain("\x1b[1;32mok\x1b[0m\n10%\r50%\r100%\r\nslut"), "ok\n100%\nslut");
        let mut l = Letters::default();
        assert_eq!(l.push(&"å".as_bytes()[..1]) + &l.push(&"å".as_bytes()[1..]), "å");
    }

    #[test]
    fn pages() {
        let html = "<!doctype html><head><title>x</title></head><body><script>if (a < b) {}</script><h2>Rubrik</h2>\
            <p>Text &amp; <a href=\"https://a.se\">länk</a></p><ul><li>ett<li>två</ul><pre>a  b\n c</pre></body>";
        assert_eq!(page_text(html), "## Rubrik\n\nText & länk (https://a.se)\n\n- ett\n- två\n\n```\na  b\n c\n```");
    }

    #[test]
    fn broken_calls_are_explained() {
        let cwd = Path::new("/");
        assert!(Action::parse("write", &json!({UNREADABLE: "{\"path\": \"a"}), cwd).unwrap_err().contains("not valid JSON"));
        let e = Action::parse("edit", &json!({"old_string": "a", "new_string": "b"}), cwd).unwrap_err();
        assert!(e.starts_with("path is missing: the call had old_string, new_string."), "{e}");
        let other = json!({"file_path": "a", "old_string": "x", "new_string": "y", "replace_all": "true"});
        let same = Action::Edit { path: "/a".into(), old: "x".into(), new: "y".into(), all: true };
        assert_eq!(Action::parse("edit", &other, cwd), Ok(same));
    }

    #[test]
    fn base64_is_right() {
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"Man"), "TWFu");
    }
}
