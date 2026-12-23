//! A web browser that agents drive: one of their own, with a profile of its
//! own, so that what they are signed in to is kept until the next time and the
//! user's own browser is never touched. The user can look on in the window, and
//! take over to sign in somewhere.

use std::{
    collections::HashMap,
    fs, io,
    os::unix::process::CommandExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    net::UnixStream,
    sync::{mpsc, oneshot},
    time::{sleep, timeout},
};

use crate::{config::Config, paths};

pub mod keeper;
pub mod keys;
pub mod steps;

/// The page, in points.
pub const SIZE: (u32, u32) = (1280, 800);
const SOON: Duration = Duration::from_secs(30);

/// Those that speak Chromium's protocol, the freest first.
const PROGRAMS: [&str; 10] = [
    "chromium", "chromium-browser", "ungoogled-chromium", "google-chrome-stable", "google-chrome", "google-chrome-beta", "brave-browser", "brave",
    "microsoft-edge-stable", "vivaldi-stable",
];

/// The browser to use, if there is one.
pub fn program() -> Option<PathBuf> {
    programs().into_iter().next()
}

/// The one in the settings, or all that are installed. One that is installed
/// may still not start, and then the next is tried.
pub fn programs() -> Vec<PathBuf> {
    let wanted = Config::load().map(|c| c.browser).unwrap_or_default();
    match wanted.as_str() {
        "off" => Vec::new(),
        "" => {
            let path = std::env::var_os("PATH").unwrap_or_default();
            let all = PROGRAMS.iter().flat_map(|p| std::env::split_paths(&path).map(move |d| d.join(p)));
            let mut all: Vec<PathBuf> = all.filter(|p| p.is_file()).collect();
            all.sort_by_key(|p| is_snap(p));
            all
        }
        p => Some(paths::expand(p)).filter(|p| p.is_file()).into_iter().collect(),
    }
}

/// A snap may not read hidden folders, and the profiles lie in one.
fn is_snap(program: &Path) -> bool {
    let real = program.canonicalize().unwrap_or_default();
    let script = || fs::metadata(&real).is_ok_and(|m| m.len() < 10_000) && fs::read_to_string(&real).is_ok_and(|t| t.contains("/snap/bin/"));
    real.starts_with("/snap") || real.ends_with("bin/snap") || script()
}

/// Why it did not start the last time.
fn why(profile: &Path) -> PathBuf {
    profile.join("why")
}

/// The profile of all ordinary conversations. An agent has its own.
pub fn shared() -> PathBuf {
    paths::data().join("browser")
}

pub fn socket(profile: &Path) -> PathBuf {
    profile.join("socket")
}

/// What its pages save. Free to read for all agents.
pub fn all_downloads() -> PathBuf {
    paths::cache().join("downloads")
}

fn downloads(profile: &Path) -> PathBuf {
    // An agent's profile lies in the agent's folder.
    let name = if profile == shared() { None } else { profile.parent().and_then(Path::file_name) };
    all_downloads().join(name.unwrap_or("conversations".as_ref()))
}

pub fn is_going(profile: &Path) -> bool {
    // The socket of one that was killed is still there, and answers nobody.
    std::os::unix::net::UnixStream::connect(socket(profile)).is_ok()
}

/// One has been started or has ended.
fn news() {
    let _ = fs::write(paths::data().join(".browsers"), b"");
}

pub fn changed() -> Option<SystemTime> {
    fs::metadata(paths::data().join(".browsers")).and_then(|m| m.modified()).ok()
}

/// End it, before its profile is removed.
pub fn quit(profile: &Path) {
    use io::Write;
    if let Ok(mut s) = std::os::unix::net::UnixStream::connect(socket(profile)) {
        let _ = s.write_all(b"{\"method\":\"Keeper.quit\"}\n");
        let lock = fs::File::open(profile.join("lock"));
        for _ in 0..80 {
            if lock.as_ref().is_ok_and(|l| l.try_lock().is_ok()) {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

type Replies = Arc<Mutex<Option<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>>;

/// A line to the one who keeps the browser.
#[derive(Debug, Clone)]
pub struct Line {
    out: mpsc::UnboundedSender<String>,
    replies: Replies,
    next: Arc<std::sync::atomic::AtomicU64>,
}

impl Line {
    /// To the one that is going. What it says besides answers comes in the
    /// other end, which is closed when the browser is.
    pub async fn to(profile: &Path) -> io::Result<(Self, mpsc::UnboundedReceiver<Value>)> {
        let (read, mut write) = UnixStream::connect(socket(profile)).await?.into_split();
        let (out, mut lines) = mpsc::unbounded_channel::<String>();
        let (tell, events) = mpsc::unbounded_channel();
        let replies: Replies = Arc::new(Mutex::new(Some(HashMap::new())));
        tokio::spawn(async move {
            while let Some(l) = lines.recv().await {
                if write.write_all(l.as_bytes()).await.is_err() {
                    break;
                }
            }
        });
        let waiting = replies.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(read).lines();
            loop {
                let line = tokio::select! {
                    l = lines.next_line() => l,
                    // Nobody listens any more.
                    () = tell.closed() => break,
                };
                let Ok(Some(line)) = line else { break };
                let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
                match v["id"].as_u64() {
                    Some(id) => {
                        let to = waiting.lock().unwrap().as_mut().and_then(|w| w.remove(&id));
                        let answer = match v["error"]["message"].as_str() {
                            Some(e) => Err(e.to_string()),
                            None => Ok(v["result"].clone()),
                        };
                        to.map(|t| t.send(answer));
                    }
                    None => drop(tell.send(v)),
                }
            }
            // Those who wait are told, and those who come later.
            waiting.lock().unwrap().take();
        });
        Ok((Self { out, replies, next: Arc::default() }, events))
    }

    /// The same, and it is started if it has to be.
    pub async fn open(profile: &Path) -> Result<(Self, mpsc::UnboundedReceiver<Value>), String> {
        let mut started = false;
        for _ in 0..600 {
            if let Ok(l) = Self::to(profile).await {
                return Ok(l);
            }
            if !started {
                let _ = fs::remove_file(why(profile));
                start(profile)?;
                started = true;
            }
            if let Ok(e) = fs::read_to_string(why(profile)) {
                return Err(format!("the browser did not start: {e}"));
            }
            sleep(Duration::from_millis(100)).await;
        }
        Err("the browser did not start".into())
    }

    pub fn is_open(&self) -> bool {
        self.replies.lock().unwrap().is_some()
    }

    /// Without waiting for an answer.
    pub fn send(&self, session: Option<&str>, method: &str, params: Value) {
        self.post(0, session, method, params);
    }

    fn post(&self, id: u64, session: Option<&str>, method: &str, params: Value) {
        let mut v = json!({"id": id, "method": method, "params": params});
        if let Some(s) = session {
            v["sessionId"] = json!(s);
        }
        let _ = self.out.send(format!("{v}\n"));
    }

    pub async fn call(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        match timeout(SOON, self.patiently(session, method, params)).await {
            Ok(r) => r,
            Err(_) => Err(format!("{method}: no answer from the browser")),
        }
    }

    pub async fn patiently(&self, session: Option<&str>, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
        let (tx, rx) = oneshot::channel();
        const GONE: &str = "the browser has been closed";
        self.replies.lock().unwrap().as_mut().ok_or(GONE)?.insert(id, tx);
        self.post(id, session, method, params);
        rx.await.unwrap_or_else(|_| Err(GONE.into()))
    }
}

/// The process that keeps it. It is on its own: it outlives whoever started it.
fn start(profile: &Path) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let mut c = std::process::Command::new(me);
    c.arg("browser").arg(profile).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).process_group(0);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    std::thread::spawn(move || child.wait());
    Ok(())
}
