//! The user's Gmail, for the agents: one tool on top of Himalaya, which speaks
//! with the mail servers. A letter is written out in full before the user is
//! asked, and what was shown is, byte for byte, what is sent.

use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Mutex,
    time::Duration,
};

use futures::future::join_all;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::AsyncWriteExt;

use crate::{
    accounts::{self, Steps},
    config::{Config, Keys},
    event::Kind,
    paths,
    permission::{Access, real, secret},
    tools::{Family, Outcome, floor, page_text},
    wire::Spec,
    words::tr,
};

pub const NAME: &str = "mail";
/// Where Google lets one make a password for a program.
pub const PASSWORD_PAGE: &str = "https://myaccount.google.com/apppasswords";
const IMAP: &str = "imaps://imap.gmail.com:993";
const SMTP: &str = "smtps://smtp.gmail.com:465";
/// Himalaya is given the password in this, and never in a file or an argument.
const KEY: &str = "LORINER_MAIL_KEY";
/// Its settings and answers change between the great versions.
const VERSION: &str = "3";
const MOST: usize = 30_000;
const PAGE: &str = "30";
const PATIENCE: Duration = Duration::from_secs(90);

/// A mailbox that has been connected, by its address.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Mailbox {
    /// The sender's name in the letters.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// Servers other than Gmail's.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub imap: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub smtp: String,
}

/// The name of its password among the keys.
pub fn key_name(address: &str) -> String {
    format!("mail:{address}")
}

/// Google shows it in groups of four, with spaces.
pub fn password(typed: &str) -> String {
    typed.split_whitespace().collect()
}

/// An address as it is written down: the same however it was typed.
pub fn address(typed: &str) -> Result<String, String> {
    let a = typed.trim().to_lowercase();
    let good = a.split_once('@').is_some_and(|(who, at)| !who.is_empty() && at.contains('.') && !at.contains('@'))
        && !a.contains(|c: char| c.is_whitespace() || c.is_control() || "\"'<>,;:()[]\\".contains(c));
    if good { Ok(a) } else { Err(tr("det ser inte ut som en e-postadress", "that does not look like a mail address").into()) }
}

// --- the program --------------------------------------------------------------------

/// Himalaya, if it is installed.
pub fn program() -> Option<PathBuf> {
    accounts::find_program("himalaya")
}

/// Fetches the version that this was made for, checks that it is the right
/// file, and puts it where the user's own programs are.
pub fn install_command() -> String {
    let (machine, sum) = match env::consts::ARCH {
        "x86_64" => ("x86_64-linux", "508514408465f03578b36d2c57e7ad5bbcfd023193931d7524a3a36664a2128b"),
        "aarch64" => ("aarch64-linux", "2045bb610f8c6829866a5f89f5e0e91606c3612c66533ff93c7eebbf36c1815f"),
        _ => return "cargo install --locked himalaya@3.0.0".into(),
    };
    let file = format!("himalaya.{machine}.tgz");
    format!(
        "cd \"$(mktemp -d)\" && curl -fsSLO https://github.com/pimalaya/himalaya/releases/download/v3.0.0/{file} && \
        echo \"{sum}  {file}\" | sha256sum -c && mkdir -p ~/.local/bin && tar -xzf {file} -C ~/.local/bin himalaya"
    )
}

pub async fn install(steps: Steps) -> Result<(), String> {
    accounts::run_shown(&install_command(), steps).await?;
    program().map(|_| ()).ok_or_else(missing)
}

fn missing() -> String {
    tr("Himalaya är inte installerat: öppna Inställningar → E-post", "Himalaya is not installed: open Settings → Mail").into()
}

/// The addresses that can be used right now.
pub fn usable() -> Vec<String> {
    let Ok(config) = Config::load() else { return Vec::new() };
    if config.mail.is_empty() || program().is_none() {
        return Vec::new();
    }
    let keys = Keys::load().unwrap_or_default();
    config.mail.into_keys().filter(|a| keys.named(&key_name(a)).is_some()).collect()
}

/// One mailbox, and all that is needed to reach it.
struct Post {
    program: PathBuf,
    settings: PathBuf,
    address: String,
    password: String,
}

/// What Himalaya is to know. The mailboxes for what is sent and thrown away
/// are not named: in Gmail their names are in the user's language, and the
/// server tells which is which.
fn settings(address: &str, m: &Mailbox) -> String {
    let or = |own: &str, usual: &str| if own.is_empty() { usual.to_string() } else { own.to_string() };
    let sasl = json!({"plain": {"username": address, "password": {"command": ["printenv", KEY]}}});
    let mut account = json!({
        "default": true,
        "email": address,
        "imap": {"server": or(&m.imap, IMAP), "sasl": sasl},
        "smtp": {"server": or(&m.smtp, SMTP), "sasl": sasl},
    });
    if !m.name.is_empty() {
        account["display-name"] = json!(m.name);
    }
    toml::to_string(&json!({"accounts": {address: account}})).expect("only text")
}

impl Post {
    fn new(address: &str, m: &Mailbox, password: String) -> Result<Self, String> {
        static ONE: Mutex<()> = Mutex::new(());
        let program = program().ok_or_else(missing)?;
        let settings_file = paths::data().join("mail").join(format!("{address}.toml").replace('/', "_"));
        let text = settings(address, m);
        let _one = ONE.lock().unwrap();
        if fs::read_to_string(&settings_file).ok().as_deref() != Some(&text) {
            paths::write_private(&settings_file, text.as_bytes()).map_err(|e| format!("{}: {e}", settings_file.display()))?;
        }
        Ok(Self { program, settings: settings_file, address: address.into(), password })
    }

    /// The one that was asked for, or the only one there is.
    fn find(wanted: Option<&str>) -> Result<Self, String> {
        let config = Config::load()?;
        let all = usable();
        let address = match wanted {
            Some(w) => all.iter().find(|a| a.eq_ignore_ascii_case(w)),
            None if all.len() > 1 => None,
            None => all.first(),
        };
        let address = address.ok_or_else(|| match all.is_empty() {
            true => "no mailbox is connected".to_string(),
            false => format!("say which `account`: {}", all.join(", ")),
        })?;
        let password = Keys::load()?.named(&key_name(address)).unwrap_or_default().to_string();
        Self::new(address, &config.mail[address], password)
    }

    async fn run(&self, args: &[String], input: &[u8]) -> Result<(bool, Vec<u8>), String> {
        let mut c = tokio::process::Command::new(&self.program);
        c.arg("-c").arg(&self.settings).args(args).env(KEY, &self.password).env_remove("RUST_LOG");
        c.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
        let mut child = c.spawn().map_err(|e| format!("himalaya: {e}"))?;
        let _family = child.id().map(|id| Family(id as i32));
        let mut stdin = child.stdin.take().expect("piped");
        let work = async {
            // One that ends at once does not read what it is given.
            let give = async move {
                let _ = stdin.write_all(input).await;
                drop(stdin);
            };
            tokio::join!(give, child.wait_with_output()).1
        };
        match tokio::time::timeout(PATIENCE, work).await {
            Ok(Ok(out)) => {
                let mut said = out.stdout;
                if !out.status.success() {
                    said.extend(out.stderr);
                }
                Ok((out.status.success(), said))
            }
            Ok(Err(e)) => Err(format!("himalaya: {e}")),
            Err(_) => Err(format!("the mail server did not answer in {} s", PATIENCE.as_secs())),
        }
    }

    /// An answer as it is made to be read by programs.
    async fn ask(&self, args: &[String], input: &[u8]) -> Result<Value, String> {
        let mut all = vec!["--json".to_string()];
        all.extend_from_slice(args);
        let (_, said) = self.run(&all, input).await?;
        let v: Value = serde_json::from_slice(&said).map_err(|_| complaint(&said))?;
        match v["error"].as_str() {
            Some(e) => Err(std::iter::once(e).chain(v["sources"].as_array().into_iter().flatten().filter_map(Value::as_str)).collect::<Vec<_>>().join(": ")),
            None => Ok(v),
        }
    }

    /// A letter, or something else that is given as it is.
    async fn bytes(&self, args: &[String], input: &[u8]) -> Result<Vec<u8>, String> {
        match self.run(args, input).await? {
            (true, said) => Ok(said),
            (false, said) => Err(complaint(&said)),
        }
    }
}

/// What it says when something is wrong, without its advice.
fn complaint(said: &[u8]) -> String {
    let text = crate::tools::plain(&String::from_utf8_lossy(said));
    let text = text.split("\nSuggestions:").next().unwrap_or_default().trim();
    let text = text.strip_prefix("Error: ").unwrap_or(text);
    if text.is_empty() { "himalaya failed without a word".into() } else { text.into() }
}

/// Sign in to both servers, before anything is saved. The error is for the user.
pub async fn check(address: &str, m: &Mailbox, password: &str) -> Result<(), String> {
    let post = Post::new(address, m, password.into())?;
    let version = String::from_utf8_lossy(&post.bytes(&words(["--version"]), b"").await?).into_owned();
    // "himalaya v3.0.0 +imap …"
    let number = version.split_whitespace().nth(1).unwrap_or_default().trim_start_matches('v');
    if number.split('.').next() != Some(VERSION) {
        return Err(format!("{} {VERSION}: {number}", tr("fel version av Himalaya, här behövs", "the wrong version of Himalaya, this needs")));
    }
    let v = post.ask(&words(["account", "check"]), b"").await?;
    let wrong = v["accounts"][0]["backends"].as_array().into_iter().flatten().find(|b| b["ok"] != true);
    let Some(wrong) = wrong else { return Ok(()) };
    let why = wrong["error"].as_str().unwrap_or("?");
    // What the servers say of a wrong password is not for people.
    Err(if why.contains(" AUTH") {
        tr(
            "Servern godtog inte adressen och applösenordet. Kontots vanliga lösenord duger inte här.",
            "The server did not accept the address and the app password. The account's usual password will not do here.",
        )
        .into()
    } else {
        why.into()
    })
}

/// Forget a mailbox that is no longer in the settings.
pub fn forget(address: &str) {
    let _ = fs::remove_file(paths::data().join("mail").join(format!("{address}.toml").replace('/', "_")));
}

/// Where attachments are put.
pub fn files() -> PathBuf {
    paths::cache().join("mail")
}

fn words<const N: usize>(w: [&str; N]) -> Vec<String> {
    w.map(String::from).to_vec()
}

// --- the tool -----------------------------------------------------------------------

pub fn spec(usable: &[String]) -> Spec {
    let s = |d: &str| json!({"type": "string", "description": d});
    let b = |d: &str| json!({"type": "boolean", "description": d});
    let many = |d: &str| json!({"type": "array", "items": {"type": "string"}, "description": d});
    let mut properties = json!({
        "do": {"type": "string", "enum": ["search", "read", "attachments", "move", "mark", "mailboxes", "draft", "send"],
            "description": "`attachments` saves them as files. `draft` takes the same as `send`."},
        "in": s("The mailbox: inbox (if left out), all, sent, drafts, trash, spam, or the name of a label."),
        "query": s("For search, the latest first: from:ann subject:\"weekly sync\" is:unread has:attachment date:7d, date:2026-11.., \
            or, -word. Without it: everything."),
        "page": json!({"type": "integer", "description": "For search: 30 on each."}),
        "ids": many("For read, attachments, move and mark: from a search in the same mailbox."),
        "where": s("For move: a mailbox. From inbox to all is to archive."),
        "as": json!({"type": "string", "enum": ["read", "unread", "starred", "unstarred"], "description": "For mark."}),
        "to": many("Addresses. A reply finds its own."),
        "cc": many("Addresses."),
        "subject": s("A reply or a forward has one already."),
        "text": s("Plain text. What is replied to is quoted below it."),
        "files": many("Files in the working folder to attach."),
        "reply": s("The id of what is answered."),
        "everyone": b("Reply to all who got it."),
        "forward": s("The id of what is passed on, with its attachments."),
    });
    if usable.len() > 1 {
        properties["account"] = json!({"type": "string", "enum": usable});
    }
    Spec {
        name: NAME.into(),
        description: format!("Read, sort and send the user's mail, as {}.", usable.join(" or ")),
        schema: json!({"type": "object", "required": ["do"], "additionalProperties": false, "properties": properties}),
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    account: Option<String>,
    /// The mailbox it is done in.
    place: String,
    act: Act,
}

#[derive(Debug, Clone, PartialEq)]
enum Act {
    Search { query: String, page: u64 },
    Read(Vec<String>),
    Attachments(Vec<String>),
    Move { ids: Vec<String>, to: String },
    Mark { ids: Vec<String>, flag: &'static str, on: bool },
    Mailboxes,
    Letter(Letter),
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Letter {
    /// False: it is left among the drafts.
    send: bool,
    to: Vec<String>,
    cc: Vec<String>,
    subject: Option<String>,
    text: String,
    files: Vec<PathBuf>,
    reply: Option<String>,
    everyone: bool,
    forward: Option<String>,
}

pub fn parse(args: &Value, cwd: &Path) -> Result<Call, String> {
    // Ids are sometimes given as numbers, and one of something without a list.
    let word = |v: &Value| match v {
        Value::String(s) => Some(s.trim().to_string()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    };
    let one = |k: &str| args.get(k).and_then(word).filter(|s| !s.is_empty());
    let many = |k: &str| -> Vec<String> {
        match args.get(k) {
            Some(Value::Array(a)) => a.iter().filter_map(word).filter(|s| !s.is_empty()).collect(),
            Some(v) => word(v).filter(|s| !s.is_empty()).into_iter().collect(),
            None => Vec::new(),
        }
    };
    let ids = || Some(many("ids")).filter(|i| !i.is_empty()).ok_or("ids is missing");
    let what = one("do").ok_or("do is missing")?;
    let act = match what.as_str() {
        "search" => Act::Search { query: one("query").unwrap_or_default(), page: args["page"].as_u64().unwrap_or(1).max(1) },
        "read" => Act::Read(ids()?),
        "attachments" => Act::Attachments(ids()?),
        "move" => Act::Move { ids: ids()?, to: one("where").ok_or("where is missing")? },
        "mark" => {
            let (flag, on) = match one("as").as_deref() {
                Some("read") => ("seen", true),
                Some("unread") => ("seen", false),
                Some("starred") => ("flagged", true),
                Some("unstarred") => ("flagged", false),
                _ => return Err("as: read, unread, starred or unstarred".into()),
            };
            Act::Mark { ids: ids()?, flag, on }
        }
        "mailboxes" => Act::Mailboxes,
        "send" | "draft" => {
            let files = many("files").into_iter().map(|f| {
                let path = real(cwd, &f);
                // To send a file away is more than to read it.
                let near = [cwd, &crate::browser::all_downloads(), &files()].iter().any(|d| path.starts_with(d));
                if !near || secret(&path) {
                    return Err("files: only from the working folder, and none with keys".to_string());
                }
                if path.is_file() { Ok(path) } else { Err(format!("files: {}: no such file", path.display())) }
            });
            let l = Letter {
                send: what == "send",
                to: many("to"),
                cc: many("cc"),
                subject: one("subject"),
                text: args["text"].as_str().unwrap_or_default().into(),
                files: files.collect::<Result<_, _>>()?,
                reply: one("reply"),
                everyone: args["everyone"] == true,
                forward: one("forward"),
            };
            if l.reply.is_some() && l.forward.is_some() {
                return Err("either reply or forward".into());
            }
            if l.send && l.to.is_empty() && l.reply.is_none() {
                return Err("to is missing".into());
            }
            Act::Letter(l)
        }
        other => return Err(format!("do: there is no {other}")),
    };
    Ok(Call { account: one("account"), place: one("in").unwrap_or_else(|| "inbox".into()), act })
}

impl Call {
    pub fn kind(&self) -> Kind {
        match &self.act {
            Act::Letter(l) if l.send => Kind::Send,
            _ => Kind::Mail,
        }
    }

    /// One line for the user.
    pub fn title(&self) -> String {
        let place = if self.place == "inbox" { String::new() } else { format!("  {}", self.place) };
        let count = |ids: &[String]| match ids.len() {
            1 => tr("1 brev", "1 message").to_string(),
            n => format!("{n} {}", tr("brev", "messages")),
        };
        match &self.act {
            Act::Search { query, .. } if query.is_empty() => format!("{}{place}", tr("det senaste", "the latest")),
            Act::Search { query, .. } => format!("{query}{place}"),
            Act::Read(ids) => format!("{} {}{place}", tr("läsa", "read"), count(ids)),
            Act::Attachments(ids) => format!("{} {}{place}", tr("spara bilagor i", "save attachments of"), count(ids)),
            Act::Move { ids, to } => format!("{} {}{place} → {to}", tr("flytta", "move"), count(ids)),
            Act::Mark { ids, flag, on } => {
                let how = match (*flag, on) {
                    ("seen", true) => tr("läst", "read"),
                    ("seen", _) => tr("oläst", "unread"),
                    (_, true) => tr("stjärna", "starred"),
                    _ => tr("ingen stjärna", "not starred"),
                };
                format!("{} {}{place}: {how}", tr("märka", "mark"), count(ids))
            }
            Act::Mailboxes => tr("brevlådor", "mailboxes").into(),
            Act::Letter(l) => {
                let to = if l.to.is_empty() { tr("svar", "reply").to_string() } else { l.to.join(", ") };
                let what = if l.send { String::new() } else { format!("{}  ", tr("utkast", "draft")) };
                [format!("{what}{to}"), l.subject.clone().unwrap_or_default()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join("  ")
            }
        }
    }

    /// Everything but the doing: a letter is written, so that the user can see
    /// it and who it goes to.
    pub async fn ready(self) -> Result<Ready, String> {
        let post = Post::find(self.account.as_deref())?;
        let written = match &self.act {
            Act::Letter(l) => Some(write(&post, &self.place, l).await?),
            _ => None,
        };
        Ok(Ready { post, call: self, written })
    }
}

/// A letter as it will be sent.
struct Written {
    raw: Vec<u8>,
    /// Everyone that it goes to.
    to: Vec<String>,
    files: bool,
    shown: String,
}

async fn write(post: &Post, place: &str, l: &Letter) -> Result<Written, String> {
    let (verb, id) = match (&l.reply, &l.forward) {
        (Some(id), _) => ("reply", Some(id)),
        (_, Some(id)) => ("forward", Some(id)),
        _ => ("compose", None),
    };
    // Each value sits together with its name, so that none is taken for an option.
    let mut args = words(["message", verb]);
    let list = |name: &str, all: &[String]| all.iter().map(|a| format!("--{name}={a}")).collect::<Vec<_>>();
    args.extend(list("to", &l.to));
    args.extend(list("cc", &l.cc));
    args.extend(l.subject.iter().map(|s| format!("--subject={s}")));
    args.extend(l.files.iter().map(|f| format!("--attach={}", f.display())));
    if l.everyone && l.reply.is_some() {
        args.push("--all".into());
    }
    if let Some(id) = id {
        args.extend([format!("--mailbox={place}"), "--".into(), id.clone()]);
    }
    let raw = post.bytes(&args, l.text.as_bytes()).await?;
    // Read back from the letter itself: it says who gets it, not the model.
    let v = post.ask(&words(["message", "parse"]), &raw).await?;
    let h = &v["headers"];
    if h["invalid"].as_object().is_some_and(|i| i.values().any(|x| x.as_array().is_some_and(|x| !x.is_empty()))) {
        return Err(format!("not an address: {}", h["invalid"]));
    }
    let to: Vec<String> = ["to", "cc", "bcc"].iter().flat_map(|k| h[*k].as_array().into_iter().flatten()).filter_map(|a| a["email"].as_str()).map(str::to_lowercase).collect();
    if l.send && to.is_empty() {
        return Err("nobody to send it to".into());
    }
    let attached = attached(&v);
    let mut shown = String::new();
    let mut line = |name: &str, value: String| {
        if !value.is_empty() {
            shown.push_str(&format!("{name}: {value}\n"));
        }
    };
    line(tr("Från", "From"), people(&h["from"]));
    line(tr("Till", "To"), people(&h["to"]));
    line(tr("Kopia", "Cc"), people(&h["cc"]));
    line(tr("Dold kopia", "Bcc"), people(&h["bcc"]));
    line(tr("Ämne", "Subject"), h["subject"].as_str().unwrap_or_default().into());
    line(tr("Bilagor", "Attachments"), attached.join(", "));
    shown.push_str(&format!("\n{}", body(&v)));
    Ok(Written { raw, to, files: !attached.is_empty(), shown: shown.trim_end().into() })
}

/// "Bo Ek <bo@x.se>, c@x.se"
fn people(v: &Value) -> String {
    let one = |p: &Value| {
        let mail = p["email"].as_str().unwrap_or_default();
        match p["name"].as_str().filter(|n| !n.is_empty()) {
            Some(n) => format!("{n} <{mail}>"),
            None => mail.to_string(),
        }
    };
    v.as_array().into_iter().flatten().map(one).collect::<Vec<_>>().join(", ")
}

fn attached(v: &Value) -> Vec<String> {
    let parts = v["parts"].as_array().into_iter().flatten().filter(|p| p["role"] == "attachment");
    parts.map(|p| format!("{} ({}, {} B)", p["filename"].as_str().unwrap_or("?"), p["mime"].as_str().unwrap_or("?"), p["size"])).collect()
}

/// What it says, from its page where there is no plain text.
fn body(v: &Value) -> String {
    match v["text"].as_str().filter(|t| !t.trim().is_empty()) {
        Some(t) => t.replace("\r\n", "\n"),
        None => page_text(v["html"].as_str().unwrap_or_default()),
    }
}

/// A call that only waits for a yes.
pub struct Ready {
    post: Post,
    call: Call,
    written: Option<Written>,
}

impl Ready {
    pub fn access(&self) -> Access {
        match (&self.call.act, &self.written) {
            (Act::Letter(l), Some(w)) if l.send => Access::Send { to: w.to.clone(), files: w.files },
            (Act::Search { .. } | Act::Read(_) | Act::Attachments(_) | Act::Mailboxes, _) => Access::Mail { changes: false },
            _ => Access::Mail { changes: true },
        }
    }

    /// For the question.
    pub fn shown(&self) -> String {
        match &self.written {
            Some(w) => w.shown.clone(),
            None => format!("{}\n{}", self.post.address, self.call.title()),
        }
    }

    pub async fn go(self) -> Outcome {
        match self.done().await {
            Ok(text) => {
                let end = floor(&text, MOST);
                let text = if end < text.len() { format!("{}\n(cut here: {} bytes more)", &text[..end], text.len() - end) } else { text };
                Outcome { text, ..Outcome::default() }
            }
            Err(e) => Outcome::failed(e),
        }
    }

    async fn done(self) -> Result<String, String> {
        let post = &self.post;
        let place = format!("--mailbox={}", self.call.place);
        // To several messages at once, the ids last.
        let to_all = |verb: [&str; 2], more: &[String], ids: &[String]| {
            let mut args = words(verb);
            args.push(if verb[1] == "move" { format!("--from={}", self.call.place) } else { place.clone() });
            args.extend_from_slice(more);
            args.push("--".into());
            args.extend_from_slice(ids);
            args
        };
        match self.call.act {
            Act::Search { query, page } => {
                let mut args = words(["envelope", if query.is_empty() { "list" } else { "search" }]);
                args.extend([place, format!("--page={page}"), format!("--page-size={PAGE}")]);
                if !query.is_empty() {
                    args.extend(["--".into(), query]);
                }
                let v = post.ask(&args, b"").await?;
                Ok(listed(&v, &post.address, page) + &troubles(&v))
            }
            Act::Read(ids) => {
                let mut got = Vec::new();
                for some in ids.chunks(4) {
                    let some: Vec<_> = some.iter().map(|id| to_all(["message", "read"], &[], std::slice::from_ref(id))).collect();
                    got.extend(join_all(some.iter().map(|args| post.ask(args, b""))).await);
                }
                // One that is not there does not hide the others.
                if let [Err(e)] = &got[..] {
                    return Err(e.clone());
                }
                Ok(got.iter().map(|g| g.as_ref().map_or_else(|e| format!("({e})"), message)).collect::<Vec<_>>().join("\n\n---\n\n"))
            }
            Act::Attachments(ids) => {
                fs::create_dir_all(files()).map_err(|e| e.to_string())?;
                let mut out = Vec::new();
                for id in &ids {
                    let args = to_all(["attachment", "download"], &[format!("--dir={}", files().display())], std::slice::from_ref(id));
                    let v = post.ask(&args, b"").await?;
                    out.extend(v["attachments"].as_array().into_iter().flatten().filter_map(|a| a["path"].as_str()).map(str::to_string));
                }
                Ok(if out.is_empty() { "(no attachments)".into() } else { out.join("\n") })
            }
            Act::Move { ids, to } => {
                let v = post.ask(&to_all(["message", "move"], &[format!("--to={to}")], &ids), b"").await?;
                Ok(format!("Moved {}. In {to} they have other ids.{}", v["count"], troubles(&v)))
            }
            Act::Mark { ids, flag, on } => {
                let verb = if on { "add" } else { "remove" };
                let v = post.ask(&to_all(["flag", verb], &[format!("--flag={flag}")], &ids), b"").await?;
                Ok(format!("Marked {}.{}", v["count"], troubles(&v)))
            }
            Act::Mailboxes => {
                let v = post.ask(&words(["mailbox", "list"]), b"").await?;
                let one = |m: &Value| {
                    let role = m["role"].as_str().map(|r| format!("  ({r})")).unwrap_or_default();
                    format!("{}{role}", m["name"].as_str().unwrap_or_default())
                };
                Ok(v["mailboxes"].as_array().into_iter().flatten().map(one).collect::<Vec<_>>().join("\n"))
            }
            Act::Letter(l) => {
                let w = self.written.ok_or("nothing is written")?;
                if !l.send {
                    post.ask(&words(["message", "add", "--mailbox=drafts", "--flag=draft", "--flag=seen"]), &w.raw).await?;
                    return Ok("Saved among the drafts.".into());
                }
                // Gmail puts a copy among the sent by itself.
                let sent = post.ask(&words(["message", "send"]), &w.raw).await;
                let v = sent.map_err(|e| format!("{e}\nLook in `sent` before you send it again."))?;
                if let Some(id) = &l.reply {
                    let _ = post.ask(&to_all(["flag", "add"], &["--flag=answered".into()], std::slice::from_ref(id)), b"").await;
                }
                Ok(format!("Sent to {}.{}", w.to.join(", "), troubles(&v)))
            }
        }
    }
}

/// What went wrong with some of them.
fn troubles(v: &Value) -> String {
    let one = |e: &Value| format!("\n({}: {})", e["id"].as_str().unwrap_or("?"), e["error"].as_str().unwrap_or("?"));
    v["errors"].as_array().into_iter().flatten().map(one).collect()
}

fn listed(v: &Value, me: &str, page: u64) -> String {
    let one = |e: &Value| {
        let mine = e["from"][0]["email"].as_str().is_some_and(|m| m.eq_ignore_ascii_case(me));
        let who = if mine { format!("to {}", people(&e["to"])) } else { people(&e["from"]) };
        let has = |flag: &str| e["flags"].as_array().into_iter().flatten().any(|f| f["iana"].as_str().or(f.as_str()) == Some(flag));
        let marks = [(!has("seen"), "unread"), (has("flagged"), "starred"), (has("answered"), "answered")];
        let marks: Vec<&str> = marks.iter().filter(|(on, _)| *on).map(|(_, m)| *m).collect();
        let marks = if marks.is_empty() { String::new() } else { format!("  ({})", marks.join(", ")) };
        // "2026-12-22T10:00:00+01:00"
        let date = e["date"].as_str().unwrap_or("?").get(..16).unwrap_or("?").replace('T', " ");
        let line = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        format!("{}  {date}  {}  {}{marks}", e["id"].as_str().unwrap_or("?"), line(&who), line(e["subject"].as_str().unwrap_or("(no subject)")))
    };
    let mut lines: Vec<String> = v["envelopes"].as_array().into_iter().flatten().map(one).collect();
    if lines.is_empty() {
        return "(nothing)".into();
    }
    if !v["nextPage"].is_null() {
        lines.push(format!("(more on page {})", page + 1));
    }
    lines.join("\n")
}

fn message(v: &Value) -> String {
    let h = &v["headers"];
    let mut out = String::new();
    let mut line = |name: &str, value: String| {
        if !value.is_empty() {
            out.push_str(&format!("{name}: {value}\n"));
        }
    };
    line("Id", v["id"].as_str().unwrap_or_default().into());
    line("From", people(&h["from"]));
    // An answer goes there, whoever it says that it is from.
    line("Reply-To", people(&h["replyTo"]));
    line("To", people(&h["to"]));
    line("Cc", people(&h["cc"]));
    line("Date", h["date"].as_str().unwrap_or_default().into());
    line("Subject", h["subject"].as_str().unwrap_or_default().into());
    line("Attachments", attached(v).join(", "));
    format!("{out}\n{}", body(v).trim())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cwd() -> PathBuf {
        "/home/x/app".into()
    }

    #[test]
    fn what_himalaya_is_told() {
        let m = Mailbox { name: "Ada \"A\" Ek".into(), ..Mailbox::default() };
        let v: toml::Value = toml::from_str(&settings("ada@gmail.com", &m)).unwrap();
        let a = &v["accounts"]["ada@gmail.com"];
        assert_eq!(a["display-name"].as_str(), Some("Ada \"A\" Ek"));
        assert_eq!(a["imap"]["server"].as_str(), Some(IMAP));
        assert_eq!(a["smtp"]["sasl"]["plain"]["password"]["command"][1].as_str(), Some(KEY));
        // Gmail has other names for them in other languages.
        assert!(a.get("mailbox").is_none());
    }

    #[test]
    fn addresses_and_passwords() {
        assert_eq!(address(" Ada@Gmail.com "), Ok("ada@gmail.com".into()));
        for no in ["ada", "@gmail.com", "ada@gmail", "a b@x.se", "ada@x.se\nb@x.se", "a@b@x.se", "Ada <a@x.se>"] {
            assert!(address(no).is_err(), "{no}");
        }
        assert_eq!(password(" abcd efgh ijkl\tmnop\n"), "abcdefghijklmnop");
    }

    #[test]
    fn calls() {
        let p = |v: Value| parse(&v, &cwd());
        let c = p(json!({"do": "read", "ids": [4, "5"], "in": "all"})).unwrap();
        assert_eq!((c.place.as_str(), &c.act, c.kind()), ("all", &Act::Read(vec!["4".into(), "5".into()]), Kind::Mail));
        assert_eq!(p(json!({"do": "move", "ids": "7", "where": "trash"})).unwrap().act, Act::Move { ids: vec!["7".into()], to: "trash".into() });
        assert_eq!(p(json!({"do": "send", "to": "a@x.se", "text": "x"})).unwrap().kind(), Kind::Send);
        assert_eq!(p(json!({"do": "draft", "text": "x"})).unwrap().kind(), Kind::Mail);
        for no in [
            json!({}),
            json!({"do": "read"}),
            json!({"do": "burn"}),
            json!({"do": "mark", "ids": ["1"]}),
            json!({"do": "send", "text": "x"}),
            json!({"do": "send", "to": ["a@x.se"], "reply": "1", "forward": "2"}),
            json!({"do": "send", "to": ["a@x.se"], "files": ["/etc/passwd"]}),
            json!({"do": "send", "to": ["a@x.se"], "files": ["../x"]}),
            json!({"do": "send", "to": ["a@x.se"], "files": [".env"]}),
        ] {
            assert!(p(no.clone()).is_err(), "{no}");
        }
    }

    #[test]
    fn the_right_file_is_installed() {
        let c = install_command();
        assert!(c.contains("3.0.0") && (c.contains("sha256sum -c") || c.starts_with("cargo ")), "{c}");
    }

    #[test]
    fn complaints() {
        let said = b"Error: Message `9` not found\n\nCaused by:\n - no\n\nSuggestions:\n - Run with --log-level\n";
        assert_eq!(complaint(said), "Message `9` not found\n\nCaused by:\n - no");
    }

    #[test]
    fn a_page_is_read_as_text() {
        let v = json!({"id": "1", "headers": {"from": [{"name": null, "email": "a@x.se"}], "replyTo": [{"name": null, "email": "b@y.se"}], "subject": "S"},
            "text": null, "html": "<p>Hej <b>du</b></p>", "parts": [{"role": "body"}, {"role": "attachment", "filename": "a.txt", "mime": "text/plain", "size": 3}]});
        assert_eq!(message(&v), "Id: 1\nFrom: a@x.se\nReply-To: b@y.se\nSubject: S\nAttachments: a.txt (text/plain, 3 B)\n\nHej du");
    }
}
