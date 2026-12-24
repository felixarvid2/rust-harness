//! Accounts that are signed in to in the browser: Claude, ChatGPT (Codex) and
//! Google (Antigravity).
//!
//! The makers let only their own programs use such accounts, so it is their
//! programs that sign in, keep the tokens and speak with the models. Loriner
//! starts them, shows how it goes, and never sees a token.

use std::{
    env, fs,
    path::PathBuf,
    process::Stdio,
    time::Duration,
};

use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
    sync::mpsc,
};

use crate::{codex, engine, paths::home, tools::Family, words::tr};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Account {
    Claude,
    Codex,
    Google,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    NotInstalled,
    SignedOut,
    /// With what is known of the account.
    SignedIn(String),
    Unknown(String),
}

impl Account {
    pub const ALL: [Account; 3] = [Account::Claude, Account::Codex, Account::Google];

    pub fn engine(self) -> &'static str {
        match self {
            Account::Claude => engine::CLAUDE,
            Account::Codex => engine::CODEX,
            Account::Google => engine::GOOGLE,
        }
    }

    pub fn from_engine(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|a| a.engine() == id)
    }

    pub fn name(self) -> &'static str {
        match self {
            Account::Claude => "Claude",
            Account::Codex => "ChatGPT / Codex",
            Account::Google => "Google Antigravity",
        }
    }

    fn binary(self) -> &'static str {
        match self {
            Account::Claude => "claude",
            Account::Codex => "codex",
            Account::Google => "agy",
        }
    }

    /// The maker's own way of installing its program, for this user only.
    pub fn install_command(self) -> &'static str {
        match self {
            Account::Claude => "curl -fsSL https://claude.ai/install.sh | bash",
            Account::Codex => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            Account::Google => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
        }
    }
}

/// Where the program is, if it is installed.
pub fn find(a: Account) -> Option<PathBuf> {
    find_program(a.binary())
}

pub fn find_program(name: &str) -> Option<PathBuf> {
    let mut folders: Vec<PathBuf> = env::var_os("PATH").map(|p| env::split_paths(&p).collect()).unwrap_or_default();
    // An app started from the panel may not have the shell's PATH.
    folders.extend([".local/bin", ".codex/bin", ".npm-global/bin", ".bun/bin", ".cargo/bin"].map(|f| home().join(f)));
    folders.push("/usr/local/bin".into());
    folders.into_iter().filter(|f| f.is_absolute()).map(|f| f.join(name)).find(|p| p.is_file())
}

pub fn program(a: Account) -> Result<PathBuf, String> {
    find(a).ok_or_else(|| {
        format!("{} {}", a.binary(), tr("är inte installerat: öppna Inställningar → Konton", "is not installed: open Settings → Accounts"))
    })
}

/// Whether Claude Code has an account of its own to use.
pub fn claude_signed_in() -> bool {
    let folder = env::var_os("CLAUDE_CONFIG_DIR").map_or_else(|| home().join(".claude"), PathBuf::from);
    fs::metadata(folder.join(".credentials.json")).is_ok_and(|m| m.len() > 2)
}

fn quiet(program: PathBuf) -> Command {
    let mut c = Command::new(program);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).current_dir(home()).process_group(0).kill_on_drop(true);
    c
}

pub async fn status(a: Account) -> Status {
    let Some(program) = find(a) else { return Status::NotInstalled };
    let look = async {
        match a {
            Account::Claude => {
                let out = quiet(program)
                    .args(["auth", "status"])
                    .env_remove("ANTHROPIC_API_KEY")
                    .env_remove("ANTHROPIC_AUTH_TOKEN")
                    .output()
                    .await
                    .map_err(|e| e.to_string())?;
                Ok(claude_status(&serde_json::from_slice(&out.stdout).unwrap_or_default()))
            }
            Account::Codex => {
                let (peer, _heard) = codex::connect().await?;
                Ok(codex_status(&peer.ask("account/read", json!({})).await?))
            }
            Account::Google => {
                let out = quiet(program).args(["login", "--status"]).output().await.map_err(|e| e.to_string())?;
                let said = String::from_utf8_lossy(&out.stdout).trim().lines().next().unwrap_or_default().to_string();
                Ok(if out.status.success() { Status::SignedIn(said) } else { Status::SignedOut })
            }
        }
    };
    match tokio::time::timeout(Duration::from_secs(30), look).await {
        Ok(Ok(s)) => s,
        Ok(Err(e)) => Status::Unknown(e),
        Err(_) => Status::Unknown(tr("inget svar", "no answer").into()),
    }
}

fn claude_status(v: &Value) -> Status {
    if v["loggedIn"] != true {
        return Status::SignedOut;
    }
    let known = ["email", "subscriptionType"].iter().filter_map(|k| v[k].as_str()).filter(|s| !s.is_empty());
    Status::SignedIn(known.collect::<Vec<_>>().join(" · "))
}

fn codex_status(v: &Value) -> Status {
    let a = &v["account"];
    match a["type"].as_str() {
        None => Status::SignedOut,
        Some("apiKey") => Status::SignedIn(tr("API-nyckel", "API key").into()),
        Some(_) => {
            let known = ["email", "planType"].iter().filter_map(|k| a[k].as_str()).filter(|s| !s.is_empty());
            Status::SignedIn(known.collect::<Vec<_>>().join(" · "))
        }
    }
}

/// How signing in or installing goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Step {
    /// Another line for the user.
    Said(String),
    /// The page, for when it did not open by itself.
    Page(String),
    /// It wants a code from the page.
    Code,
}

pub type Steps = mpsc::UnboundedSender<Step>;

/// Sign in. The page opens in the browser, and this waits until it is done.
/// A code that the page shows can be sent along. Dropping it gives up.
pub async fn sign_in(a: Account, steps: Steps, code: mpsc::UnboundedReceiver<String>) -> Result<(), String> {
    match a {
        Account::Codex => codex_sign_in(steps).await,
        _ => {
            let mut c = Command::new(program(a)?);
            c.args(if a == Account::Claude { &["auth", "login"][..] } else { &["login"][..] });
            c.env_remove("ANTHROPIC_API_KEY").env_remove("ANTHROPIC_AUTH_TOKEN");
            follow(c, steps, code).await
        }
    }
}

async fn codex_sign_in(steps: Steps) -> Result<(), String> {
    let (peer, mut heard) = codex::connect().await?;
    let r = peer.ask_soon("account/login/start", json!({"type": "chatgpt"}), Duration::from_secs(60)).await?;
    let page = r["authUrl"].as_str().filter(|u| u.starts_with("https://")).ok_or("codex: no address to sign in at")?;
    let _ = steps.send(Step::Page(page.into()));
    open(page);
    while let Some(said) = heard.recv().await {
        if said.method == "account/login/completed" {
            return if said.params["success"] == true {
                Ok(())
            } else {
                Err(said.params["error"].as_str().unwrap_or(tr("inloggningen avbröts", "signing in was called off")).into())
            };
        }
    }
    Err(peer.gone())
}

pub async fn sign_out(a: Account) -> Result<(), String> {
    if a == Account::Codex {
        let (peer, _heard) = codex::connect().await?;
        return peer.ask_soon("account/logout", json!({}), Duration::from_secs(30)).await.map(|_| ());
    }
    let args = if a == Account::Claude { &["auth", "logout"][..] } else { &["logout"][..] };
    let out = quiet(program(a)?).args(args).output().await.map_err(|e| e.to_string())?;
    if out.status.success() { Ok(()) } else { Err(crate::tools::plain(&String::from_utf8_lossy(&out.stderr)).trim().into()) }
}

/// Run the maker's own installer, as shown to the user before.
pub async fn install(a: Account, steps: Steps) -> Result<(), String> {
    run_shown(a.install_command(), steps).await?;
    program(a).map(|_| ())
}

/// A command that the user has seen and said yes to.
pub async fn run_shown(command: &str, steps: Steps) -> Result<(), String> {
    let mut c = Command::new("bash");
    c.args(["-c", &format!("set -o pipefail; {command}")]);
    let (_tx, code) = mpsc::unbounded_channel();
    follow(c, steps, code).await
}

/// Run a program, tell what it says and give it what is typed.
async fn follow(mut c: Command, steps: Steps, mut code: mpsc::UnboundedReceiver<String>) -> Result<(), String> {
    c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).current_dir(home()).process_group(0).kill_on_drop(true);
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let _family = child.id().map(|id| Family(id as i32));
    let mut stdin = child.stdin.take().expect("piped");
    let (mut stdout, mut stderr) = (child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let (mut a, mut b) = (vec![0u8; 4096], vec![0u8; 4096]);
    let (mut a_open, mut b_open) = (true, true);
    let (mut all, mut errors) = (String::new(), String::new());
    let mut told = Told::default();
    while a_open || b_open {
        let text = tokio::select! {
            n = stdout.read(&mut a), if a_open => match n {
                Ok(n @ 1..) => String::from_utf8_lossy(&a[..n]).into_owned(),
                _ => { a_open = false; continue }
            },
            n = stderr.read(&mut b), if b_open => match n {
                Ok(n @ 1..) => {
                    let text = String::from_utf8_lossy(&b[..n]).into_owned();
                    errors.push_str(&text);
                    text
                }
                _ => { b_open = false; continue }
            },
            Some(c) = code.recv() => {
                let _ = stdin.write_all(format!("{}\n", c.trim()).as_bytes()).await;
                let _ = stdin.flush().await;
                // In a terminal the line of the question ends here.
                all.push('\n');
                continue;
            }
        };
        all.push_str(&text);
        for s in told.of(&crate::tools::plain(&all)) {
            let _ = steps.send(s);
        }
    }
    let status = child.wait().await.map_err(|e| e.to_string())?;
    if status.success() {
        return Ok(());
    }
    let why = crate::tools::plain(if errors.trim().is_empty() { &all } else { &errors });
    let last = why.lines().map(str::trim).rfind(|l| !l.is_empty()).unwrap_or_default();
    Err(if last.is_empty() { status.to_string() } else { last.into() })
}

/// What has been told of the output so far.
#[derive(Default)]
struct Told {
    lines: usize,
    page: bool,
    code: bool,
}

impl Told {
    fn of(&mut self, all: &str) -> Vec<Step> {
        let mut out = Vec::new();
        // The last line may not be whole yet.
        let whole = all.rfind('\n').map_or("", |i| &all[..i]);
        for l in whole.lines().skip(self.lines).map(str::trim) {
            self.lines += 1;
            match l.find("https://") {
                Some(i) if !self.page && l[i..].contains('?') => {
                    self.page = true;
                    out.push(Step::Page(l[i..].split_whitespace().next().unwrap_or_default().into()));
                }
                _ if !l.is_empty() => out.push(Step::Said(l.into())),
                _ => {}
            }
        }
        let low = all.to_lowercase();
        if !self.code && low.contains("paste") && low.contains("code") {
            self.code = true;
            out.push(Step::Code);
        }
        out
    }
}

/// Open a page in the user's browser.
pub fn open(page: &str) {
    if !(page.starts_with("https://") || page.starts_with("http://")) {
        return;
    }
    let mut c = std::process::Command::new("xdg-open");
    c.arg(page).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    if let Ok(mut child) = c.spawn() {
        // Someone has to see it off.
        std::thread::spawn(move || child.wait());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_they_say_of_accounts() {
        assert_eq!(claude_status(&json!({"loggedIn": false})), Status::SignedOut);
        assert_eq!(claude_status(&json!({"loggedIn": true, "email": "a@b.se", "subscriptionType": "max"})), Status::SignedIn("a@b.se · max".into()));
        assert_eq!(codex_status(&json!({"account": null, "requiresOpenaiAuth": true})), Status::SignedOut);
        assert_eq!(codex_status(&json!({"account": {"type": "chatgpt", "email": "a@b.se", "planType": "plus"}})), Status::SignedIn("a@b.se · plus".into()));
    }

    #[test]
    fn the_page_and_the_code() {
        let mut t = Told::default();
        assert_eq!(t.of("Opening browser to sign in…\nIf the bro"), [Step::Said("Opening browser to sign in…".into())]);
        let all = "Opening browser to sign in…\nIf the browser didn't open, visit:\nhttps://claude.ai/oauth/authorize?a=1\nPaste code here if prompted > ";
        assert_eq!(t.of(all), [
            Step::Said("If the browser didn't open, visit:".into()),
            Step::Page("https://claude.ai/oauth/authorize?a=1".into()),
            Step::Code,
        ]);
        assert!(t.of(all).is_empty());
    }

    #[tokio::test]
    async fn a_program_that_wants_a_code() {
        let mut c = Command::new("bash");
        c.args(["-c", "echo 'https://a.se/?x'; printf 'Paste the code: '; read c; [ $c = 123 ] && echo ok || { echo 'Wrong code' >&2; exit 1; }"]);
        let (tx, mut rx) = mpsc::unbounded_channel();
        let (code, codes) = mpsc::unbounded_channel();
        // As a person does: the code is typed once it has been asked for.
        let person = async {
            assert_eq!(rx.recv().await, Some(Step::Page("https://a.se/?x".into())));
            assert_eq!(rx.recv().await, Some(Step::Code));
            code.send(" 124 ".into()).unwrap();
            [rx.recv().await, rx.recv().await]
        };
        let (end, last) = tokio::join!(follow(c, tx, codes), person);
        assert_eq!(end, Err("Wrong code".into()));
        assert_eq!(last, ["Paste the code:", "Wrong code"].map(|l| Some(Step::Said(l.into()))));
    }
}
