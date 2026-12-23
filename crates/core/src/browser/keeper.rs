//! Keeps one browser going for all who use it: the runs of an agent, and the
//! window that shows it. It is a process of its own (`loriner browser FOLDER`)
//! and is started by whoever needs it first. It speaks to Chromium through a
//! pipe, since a port could be used by anyone on the computer, and listens on a
//! socket in the profile's own folder. It ends by itself when nobody has asked
//! for anything for a while.

use std::{
    collections::HashMap,
    fs, io,
    os::fd::{AsRawFd, FromRawFd, OwnedFd},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::{UnixListener, UnixStream, unix::pipe},
    process::Command,
    sync::mpsc,
};

use super::{SIZE, downloads, socket, why};

/// Nobody has asked for anything for so long.
pub const IDLE: Duration = Duration::from_secs(600);
/// How long one may take to start.
const READY: Duration = Duration::from_secs(20);
pub const HELD: &str = "the user has taken over the browser";

enum Heard {
    Browser(Value),
    BrowserGone,
    New(UnixStream),
    From(u64, Value),
    Left(u64),
}

struct Client {
    out: mpsc::UnboundedSender<String>,
    /// The conversation or the run that it works for. None: it is a window.
    who: Option<String>,
}

struct Tab {
    id: String,
    who: Option<String>,
    url: String,
    title: String,
}

/// What a reply from the browser is for.
enum For {
    Client(u64, Value),
    /// A tab that was made for a client.
    NewTab(u64, Value, String),
    Nobody,
}

struct Keeper {
    browser: mpsc::UnboundedSender<Value>,
    clients: HashMap<u64, Client>,
    tabs: Vec<Tab>,
    /// Who hears what is said in a session.
    sessions: HashMap<String, u64>,
    waiting: HashMap<u64, For>,
    next: u64,
    /// The window from which the user drives it.
    held: Option<u64>,
    until_free: Vec<(u64, Value)>,
}

/// Until the browser has ended or `idle` has passed. An error also when someone
/// else keeps this one.
pub async fn run(profile: &Path, programs: &[PathBuf], idle: Duration) -> Result<(), String> {
    let at = |e: io::Error| format!("{}: {e}", profile.display());
    fs::create_dir_all(profile).map_err(at)?;
    fs::set_permissions(profile, std::os::unix::fs::PermissionsExt::from_mode(0o700)).map_err(at)?;
    let lock = fs::File::create(profile.join("lock")).map_err(at)?;
    lock.try_lock().map_err(|_| "somebody keeps it already")?;
    let _ = fs::remove_file(socket(profile));

    let saved = downloads(profile);
    fs::create_dir_all(&saved).map_err(|e| format!("{}: {e}", saved.display()))?;
    let mut whys = Vec::new();
    for p in programs {
        match keep(profile, p, idle, &saved).await {
            Ok(()) => return Ok(()),
            Err(e) => whys.push(format!("{}: {e}", p.display())),
        }
    }
    let all = whys.join("\n");
    // In one piece, for the one who waits for it.
    let part = profile.join("why.part");
    let _ = fs::write(&part, &all).and_then(|()| fs::rename(&part, why(profile)));
    Err(all)
}

/// One browser, from start to end. An error if it never was ready.
async fn keep(profile: &Path, program: &Path, idle: Duration, saved: &Path) -> Result<(), String> {
    let (mut child, to, from) = start(profile, program).map_err(|e| e.to_string())?;
    let words = Arc::new(Mutex::new(String::new()));
    let e = child.stderr.take();
    let listener = tokio::spawn({
        let words = words.clone();
        async move {
            let Some(e) = e else { return };
            let mut lines = BufReader::new(e).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let mut w = words.lock().unwrap();
                // What it dies of is worth more than what it complains about.
                if !l.trim().is_empty() && (l.contains("FATAL") || !w.contains("FATAL")) {
                    *w = l.chars().take(500).collect();
                }
            }
        }
    });
    let (tx, mut heard) = mpsc::unbounded_channel();
    let (browser, mut said) = mpsc::unbounded_channel::<Value>();
    let write = tokio::spawn(async move {
        let mut to = to;
        while let Some(v) = said.recv().await {
            let mut bytes = v.to_string().into_bytes();
            bytes.push(0);
            if to.write_all(&bytes).await.is_err() {
                break;
            }
        }
    });
    let tell = tx.clone();
    tokio::spawn(async move {
        let mut from = BufReader::new(from);
        let mut bytes = Vec::new();
        while from.read_until(0, &mut bytes).await.is_ok_and(|n| n > 0) {
            bytes.pop();
            if let Ok(v) = serde_json::from_slice(&bytes) {
                let _ = tell.send(Heard::Browser(v));
            }
            bytes.clear();
        }
        let _ = tell.send(Heard::BrowserGone);
    });

    let mut k = Keeper {
        browser,
        clients: HashMap::new(),
        tabs: Vec::new(),
        sessions: HashMap::new(),
        waiting: HashMap::new(),
        next: 1,
        held: None,
        until_free: Vec::new(),
    };
    k.ask(For::Nobody, None, "Browser.setDownloadBehavior", json!({"behavior": "allow", "downloadPath": saved, "eventsEnabled": true}));
    k.ask(For::Nobody, None, "Target.setDiscoverTargets", json!({"discover": true}));
    // The door is opened when the browser has answered: then it is ready.
    let mut open = false;
    let began = Instant::now();
    let mut latest = Instant::now();
    let mut number = 0;
    loop {
        let one = tokio::select! {
            one = heard.recv() => one,
            () = tokio::time::sleep(idle.min(Duration::from_secs(5))) => {
                if !open && began.elapsed() > READY {
                    break;
                }
                if latest.elapsed() < idle {
                    continue;
                }
                break;
            }
        };
        match one {
            None | Some(Heard::BrowserGone) => break,
            Some(Heard::Browser(v)) => {
                k.browser_said(v);
                if !open && !k.tabs.is_empty() {
                    open = true;
                    listen(&socket(profile), tx.clone()).map_err(|e| e.to_string())?;
                    super::news();
                }
            }
            Some(Heard::New(s)) => {
                number += 1;
                let out = serve(number, s, tx.clone());
                k.clients.insert(number, Client { out, who: None });
            }
            Some(Heard::From(c, v)) => {
                latest = Instant::now();
                if v["method"] == "Keeper.quit" {
                    break;
                }
                k.client_said(c, v);
            }
            Some(Heard::Left(c)) => k.left(c),
        }
    }
    let _ = fs::remove_file(socket(profile));
    // It is asked, so that it has time to save its cookies.
    k.ask(For::Nobody, None, "Browser.close", json!({}));
    let gone = tokio::time::timeout(Duration::from_secs(8), child.wait()).await;
    if gone.is_err() {
        let _ = child.kill().await;
    }
    write.abort();
    super::news();
    if open {
        return Ok(());
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), listener).await;
    let words = words.lock().unwrap().clone();
    Err(if words.is_empty() { "it said nothing".into() } else { words })
}

fn listen(socket: &Path, tx: mpsc::UnboundedSender<Heard>) -> io::Result<()> {
    let door = UnixListener::bind(socket)?;
    tokio::spawn(async move {
        while let Ok((s, _)) = door.accept().await {
            if tx.send(Heard::New(s)).is_err() {
                break;
            }
        }
    });
    Ok(())
}

/// Reads from one of those who use it, and writes to them.
fn serve(number: u64, s: UnixStream, tx: mpsc::UnboundedSender<Heard>) -> mpsc::UnboundedSender<String> {
    let (read, mut write) = s.into_split();
    let (out, mut lines) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(l) = lines.recv().await {
            if write.write_all(l.as_bytes()).await.is_err() {
                break;
            }
        }
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(read).lines();
        while let Ok(Some(l)) = lines.next_line().await {
            if let Ok(v) = serde_json::from_str(&l) {
                let _ = tx.send(Heard::From(number, v));
            }
        }
        let _ = tx.send(Heard::Left(number));
    });
    out
}

/// Chromium with a pipe in and one out, which it expects as its files 3 and 4.
fn start(profile: &Path, program: &Path) -> io::Result<(tokio::process::Child, pipe::Sender, pipe::Receiver)> {
    let (its_in, to) = pair()?;
    let (from, its_out) = pair()?;
    let mut c = Command::new(program);
    c.arg("--remote-debugging-pipe")
        .arg("--headless=new")
        .arg(format!("--user-data-dir={}", profile.join("profile").display()))
        .arg(format!("--window-size={},{}", SIZE.0, SIZE.1))
        // The keyring would ask for a password in the middle of the night.
        .args(["--password-store=basic", "--no-first-run", "--no-default-browser-check", "--mute-audio"])
        .args(["--disable-sync", "--hide-crash-restore-bubble", "--disable-dev-shm-usage"])
        // The address where rented machines keep their own keys.
        .arg("--host-resolver-rules=MAP 169.254.169.254 ~NOTFOUND, MAP metadata.google.internal ~NOTFOUND");
    // Its own sandbox does not work for root.
    if unsafe { libc::geteuid() } == 0 {
        c.arg("--no-sandbox");
    }
    c.arg("about:blank").stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped()).kill_on_drop(true);
    let (i, o) = (its_in.as_raw_fd(), its_out.as_raw_fd());
    // SAFETY: only calls that are allowed between fork and exec.
    unsafe {
        c.pre_exec(move || {
            // Out of the way first: one of them may be 3 or 4 itself.
            let (i, o) = (libc::fcntl(i, libc::F_DUPFD_CLOEXEC, 10), libc::fcntl(o, libc::F_DUPFD_CLOEXEC, 10));
            if i < 0 || o < 0 || libc::dup2(i, 3) < 0 || libc::dup2(o, 4) < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(())
        });
    }
    let child = c.spawn()?;
    Ok((child, pipe::Sender::from_owned_fd(to)?, pipe::Receiver::from_owned_fd(from)?))
}

/// The end that is read from and the end that is written to. Ours do not wait.
fn pair() -> io::Result<(OwnedFd, OwnedFd)> {
    let mut fds = [0; 2];
    // SAFETY: the two files are new and nobody else's.
    unsafe {
        if libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])))
    }
}

impl Keeper {
    fn ask(&mut self, to: For, session: Option<&Value>, method: &str, params: Value) {
        let id = self.next;
        self.next += 1;
        self.waiting.insert(id, to);
        let mut v = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            v["sessionId"] = s.clone();
        }
        let _ = self.browser.send(v);
    }

    fn say(&self, c: u64, v: &Value) {
        if let Some(c) = self.clients.get(&c) {
            let _ = c.out.send(format!("{v}\n"));
        }
    }

    fn answer(&self, c: u64, id: &Value, result: Value) {
        self.say(c, &json!({"id": id, "result": result}));
    }

    fn browser_said(&mut self, v: Value) {
        if let Some(id) = v["id"].as_u64() {
            match self.waiting.remove(&id) {
                Some(For::Client(c, id)) => {
                    if let Some(s) = v["result"]["sessionId"].as_str() {
                        self.sessions.insert(s.into(), c);
                    }
                    let mut v = v;
                    v["id"] = id;
                    self.say(c, &v);
                }
                Some(For::NewTab(c, id, who)) => {
                    let new = v["result"]["targetId"].as_str().unwrap_or_default();
                    if let Some(t) = self.tabs.iter_mut().find(|t| t.id == new) {
                        t.who = Some(who.clone());
                    }
                    self.answer(c, &id, self.tabs_of(Some(&who)));
                    self.changed();
                }
                Some(For::Nobody) | None => {}
            }
            return;
        }
        let info = &v["params"]["targetInfo"];
        match v["method"].as_str().unwrap_or_default() {
            "Target.targetCreated" if info["type"] == "page" => {
                // One that a page opens belongs to those who have the page.
                let who = info["openerId"].as_str().and_then(|o| self.tabs.iter().find(|t| t.id == o)).and_then(|t| t.who.clone());
                let text = |k: &str| info[k].as_str().unwrap_or_default().to_string();
                self.tabs.push(Tab { id: text("targetId"), who, url: text("url"), title: text("title") });
                self.changed();
            }
            "Target.targetInfoChanged" => {
                if let Some(t) = self.tabs.iter_mut().find(|t| info["targetId"] == t.id.as_str()) {
                    t.url = info["url"].as_str().unwrap_or_default().into();
                    t.title = info["title"].as_str().unwrap_or_default().into();
                    self.changed();
                }
            }
            "Target.targetDestroyed" => {
                self.tabs.retain(|t| v["params"]["targetId"] != t.id.as_str());
                self.changed();
            }
            m if m.starts_with("Target.") => {}
            _ => match v["sessionId"].as_str() {
                Some(s) => {
                    if let Some(c) = self.sessions.get(s) {
                        self.say(*c, &v);
                    }
                }
                // What concerns all of the browser, such as a file that has been saved.
                None => self.clients.keys().for_each(|c| self.say(*c, &v)),
            },
        }
    }

    fn tabs_of(&self, who: Option<&str>) -> Value {
        let some = self.tabs.iter().filter(|t| who.is_none() || t.who.as_deref() == who);
        json!(some.map(|t| json!({"id": t.id, "who": t.who, "url": t.url, "title": t.title})).collect::<Vec<_>>())
    }

    /// The windows show the tabs as they are.
    fn changed(&self) {
        let v = json!({"method": "Keeper.tabs", "params": {"tabs": self.tabs_of(None), "held": self.held.is_some()}});
        self.clients.iter().filter(|(_, c)| c.who.is_none()).for_each(|(c, _)| self.say(*c, &v));
    }

    fn client_said(&mut self, c: u64, v: Value) {
        let (id, params) = (v["id"].clone(), v["params"].clone());
        let who = self.clients.get(&c).and_then(|c| c.who.clone());
        match v["method"].as_str().unwrap_or_default() {
            // An agent says who it is and is told which tabs it has.
            "Keeper.hello" => {
                let who = params["who"].as_str().unwrap_or_default().to_string();
                if let Some(c) = self.clients.get_mut(&c) {
                    c.who = Some(who.clone());
                }
                if !self.tabs.iter().any(|t| t.who.as_ref() == Some(&who)) {
                    match self.tabs.iter_mut().find(|t| t.who.is_none()) {
                        Some(t) => t.who = Some(who.clone()),
                        None => return self.ask(For::NewTab(c, id, who), None, "Target.createTarget", json!({"url": "about:blank"})),
                    }
                }
                self.answer(c, &id, self.tabs_of(Some(&who)));
                self.changed();
            }
            "Keeper.tabs" => self.answer(c, &id, self.tabs_of(who.as_deref())),
            "Keeper.new" => self.ask(For::NewTab(c, id, who.unwrap_or_default()), None, "Target.createTarget", json!({"url": "about:blank"})),
            "Keeper.wait" => match self.held {
                Some(_) => self.until_free.push((c, id)),
                None => self.answer(c, &id, json!({})),
            },
            "Keeper.hold" => {
                self.held = (params["on"] == true).then_some(c);
                self.freed();
                self.answer(c, &id, json!({}));
                self.changed();
            }
            _ if who.is_some() && self.held.is_some() => self.say(c, &json!({"id": id, "error": {"message": HELD}})),
            method => {
                let session = v.get("sessionId").cloned();
                let method = method.to_string();
                self.ask(For::Client(c, id), session.as_ref(), &method, params);
            }
        }
    }

    fn freed(&mut self) {
        if self.held.is_none() {
            for (c, id) in std::mem::take(&mut self.until_free) {
                self.answer(c, &id, json!({}));
            }
        }
    }

    fn left(&mut self, c: u64) {
        self.clients.remove(&c);
        let its: Vec<String> = self.sessions.iter().filter(|(_, o)| **o == c).map(|(s, _)| s.clone()).collect();
        for s in its {
            self.sessions.remove(&s);
            self.ask(For::Nobody, None, "Target.detachFromTarget", json!({"sessionId": s}));
        }
        if self.held == Some(c) {
            self.held = None;
            self.freed();
            self.changed();
        }
    }
}

/// Where the program was found, for the process that keeps it.
pub fn main(profile: &str) -> Result<(), String> {
    let programs = super::programs();
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())?;
    runtime.block_on(run(&PathBuf::from(profile), &programs, IDLE))
}
