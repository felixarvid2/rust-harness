//! What a tool may do without asking.

use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Reading in the folder is free, the rest is asked about.
    #[default]
    Ask,
    /// Files in the folder may be changed too.
    Edits,
    /// Nothing is asked about.
    Auto,
    /// Look and think, change nothing.
    Plan,
}

impl Mode {
    pub const ALL: [Mode; 4] = [Mode::Ask, Mode::Edits, Mode::Auto, Mode::Plan];

    pub fn id(self) -> &'static str {
        match self {
            Mode::Ask => "ask",
            Mode::Edits => "edits",
            Mode::Auto => "auto",
            Mode::Plan => "plan",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.id() == id)
    }
}

/// What a call would touch.
#[derive(Debug, Clone, PartialEq)]
pub enum Access {
    None,
    Read(PathBuf),
    Write(PathBuf),
    Run(String),
    Web(String),
    /// The agent's own browser, and the sites that it is sent to by name.
    Browser(Vec<String>),
    /// The user's mailbox, to look in it or to sort it and write drafts.
    Mail { changes: bool },
    /// A letter in the user's name. With files: more than its words go out.
    Send { to: Vec<String>, files: bool },
    /// A tool from an MCP server, by its whole name. True: only looks.
    Other(String, bool),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Verdict {
    Allow,
    /// Ask. "Always" would add this rule, if there is a sensible one.
    Ask(Option<Rule>),
    Refuse(&'static str),
}

/// What the user has said yes to: for the rest of the conversation, or for as
/// long as a standing agent lives.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Rule {
    /// Reading in this folder.
    Folder(PathBuf),
    /// Changing files in the folder worked in.
    Edits,
    /// Commands that begin with these words.
    Command(String),
    /// Exactly this command.
    Exactly(String),
    Host(String),
    /// Every page on the internet, but nothing on the computer's own network.
    Web,
    /// The browser, but not to begin on the user's own network.
    Browser,
    /// Reading and sorting the mail, but not sending any.
    Mail,
    /// Letters to this address.
    Send(String),
    Tool(String),
}

/// As it is saved: "run:git status".
impl From<Rule> for String {
    fn from(r: Rule) -> Self {
        match r {
            Rule::Folder(p) => format!("folder:{}", p.display()),
            Rule::Edits => "edits".into(),
            Rule::Command(c) => format!("run:{c}"),
            Rule::Exactly(c) => format!("exactly:{c}"),
            Rule::Host(h) => format!("host:{h}"),
            Rule::Web => "web".into(),
            Rule::Browser => "browser".into(),
            Rule::Mail => "mail".into(),
            Rule::Send(to) => format!("send:{to}"),
            Rule::Tool(t) => format!("tool:{t}"),
        }
    }
}

impl TryFrom<String> for Rule {
    type Error = String;

    fn try_from(text: String) -> Result<Self, String> {
        Ok(match text.split_once(':') {
            None if text == "edits" => Rule::Edits,
            None if text == "web" => Rule::Web,
            None if text == "browser" => Rule::Browser,
            None if text == "mail" => Rule::Mail,
            Some(("folder", p)) => Rule::Folder(p.into()),
            Some(("run", c)) => Rule::Command(c.trim().into()),
            Some(("exactly", c)) => Rule::Exactly(c.into()),
            Some(("host", h)) => Rule::Host(h.into()),
            Some(("send", to)) => Rule::Send(to.trim().to_lowercase()),
            Some(("tool", t)) => Rule::Tool(t.into()),
            _ => return Err(format!("not a rule: {text}")),
        })
    }
}

impl Rule {
    /// As shown on the button: "always for …".
    pub fn words(&self) -> String {
        match self {
            Rule::Folder(p) => crate::paths::short(p),
            Rule::Edits => crate::words::tr("ändringar i mappen", "edits in the folder").into(),
            Rule::Command(c) => format!("{c} …"),
            Rule::Exactly(c) => c.clone(),
            Rule::Host(h) => h.clone(),
            Rule::Web => crate::words::tr("alla sidor på internet", "every page on the internet").into(),
            Rule::Browser => crate::words::tr("webbläsaren", "the browser").into(),
            Rule::Mail => crate::words::tr("att läsa och sortera e-posten", "reading and sorting the mail").into(),
            Rule::Send(to) => format!("{} {to}", crate::words::tr("brev till", "mail to")),
            Rule::Tool(t) => t.clone(),
        }
    }
}

impl FromIterator<Rule> for Rules {
    fn from_iter<I: IntoIterator<Item = Rule>>(all: I) -> Self {
        Self(all.into_iter().collect())
    }
}

#[derive(Debug, Default)]
pub struct Rules(HashSet<Rule>);

impl Rules {
    pub fn add(&mut self, r: Rule) {
        self.0.insert(r);
    }

    pub fn judge(&self, mode: Mode, cwd: &Path, access: &Access) -> Verdict {
        if mode == Mode::Plan && matches!(access, Access::Write(_) | Access::Mail { changes: true } | Access::Send { .. }) {
            return Verdict::Refuse("the user has chosen plan mode: nothing may be changed. Present the plan instead.");
        }
        if mode == Mode::Auto || matches!(access, Access::None) {
            return Verdict::Allow;
        }
        let rule = match access {
            Access::None => None,
            Access::Read(p) if secret(p) => None,
            Access::Read(p) if within(p, cwd) || within(p, &crate::browser::all_downloads()) => return Verdict::Allow,
            Access::Read(p) if crate::kit::is_skill(cwd, p) => return Verdict::Allow,
            Access::Read(p) if self.0.contains(&Rule::Mail) && within(p, &crate::mail::files()) => return Verdict::Allow,
            Access::Read(p) => {
                if self.0.iter().any(|r| matches!(r, Rule::Folder(f) if within(p, f))) {
                    return Verdict::Allow;
                }
                let folder = if p.is_dir() { Some(p.as_path()) } else { p.parent() };
                // Yes to all of / or of one's home is more than anyone means.
                folder
                    .filter(|f| f.components().count() > 2 && **f != crate::paths::home())
                    .map(|f| Rule::Folder(f.into()))
            }
            Access::Write(p) if !within(p, cwd) || secret(p) || runs_later(p) || ours(p, cwd) => None,
            Access::Write(_) if mode == Mode::Edits => return Verdict::Allow,
            Access::Write(_) => Some(Rule::Edits),
            Access::Run(c) if self.begins(c) => return Verdict::Allow,
            Access::Run(c) => command_rule(c),
            Access::Web(h) if self.0.contains(&Rule::Web) && !crate::providers::is_near(h) => return Verdict::Allow,
            Access::Web(h) => Some(Rule::Host(h.clone())),
            Access::Browser(hosts) => {
                // This computer is where pages under work are looked at.
                let mut near = hosts.iter().filter(|h| crate::providers::is_near(h) && !is_here(h));
                match near.find(|h| !self.0.contains(&Rule::Host((*h).clone()))) {
                    Some(h) => Some(Rule::Host(h.clone())),
                    None => Some(Rule::Browser),
                }
            }
            Access::Mail { .. } => Some(Rule::Mail),
            // Files, and several who are new to it, are looked at each time.
            Access::Send { files: true, .. } => None,
            Access::Send { to, .. } => {
                let mut new: Vec<Rule> = to.iter().map(|t| Rule::Send(t.clone())).filter(|r| !self.0.contains(r)).collect();
                match new.len() {
                    0 => return Verdict::Allow,
                    1 => new.pop(),
                    _ => None,
                }
            }
            Access::Other(_, true) => return Verdict::Allow,
            Access::Other(n, false) => Some(Rule::Tool(n.clone())),
        };
        match rule {
            Some(r) if self.0.contains(&r) => Verdict::Allow,
            r => Verdict::Ask(r),
        }
    }

    /// A plain command that begins with words that were said yes to.
    fn begins(&self, command: &str) -> bool {
        // `git log --output=FILE` writes over the file.
        if !plain(command) || command.contains("--output") {
            return false;
        }
        let command: Vec<&str> = command.split_whitespace().collect();
        self.0.iter().any(|r| {
            let Rule::Command(c) = r else { return false };
            let mut words = c.split_whitespace().peekable();
            words.peek().is_some() && command.starts_with(&words.collect::<Vec<_>>())
        })
    }
}

fn is_here(host: &str) -> bool {
    host == "localhost" || host.trim_matches(['[', ']']).parse::<std::net::IpAddr>().is_ok_and(|a| a.is_loopback())
}

/// Both without links and "..": see `real`.
fn within(p: &Path, folder: &Path) -> bool {
    p.starts_with(folder)
}

/// The path without links and "..", also when the file does not exist yet.
pub fn real(cwd: &Path, given: &str) -> PathBuf {
    let whole = cwd.join(crate::paths::expand(given));
    let mut plain = PathBuf::new();
    for c in whole.components() {
        match c {
            Component::ParentDir => {
                // ".." after a link goes where the link leads.
                plain = plain.canonicalize().unwrap_or(plain);
                plain.pop();
            }
            Component::CurDir => {}
            c => plain.push(c),
        }
    }
    let mut missing = Vec::new();
    let mut there = plain.clone();
    loop {
        if let Ok(p) = there.canonicalize() {
            return missing.iter().rev().fold(p, |p, name| p.join(name));
        }
        // A link that leads to nothing is followed by whoever writes to it.
        if let Ok(to) = std::fs::read_link(&there) {
            let to = there.parent().unwrap_or(Path::new("/")).join(to);
            return missing.iter().rev().fold(to, |p, name| p.join(name));
        }
        match (there.file_name().map(|n| n.to_os_string()), there.pop()) {
            (Some(name), true) => missing.push(name),
            _ => return plain,
        }
    }
}

/// Files that hold passwords and keys more often than not.
pub fn secret(p: &Path) -> bool {
    let name = p.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
    let sample = ["example", "sample", "template"].iter().any(|w| name.contains(w));
    let named = name == ".env" || name.starts_with(".env.") || name.starts_with("id_rsa") || name.starts_with("id_ed25519")
        || [".pem", ".key", ".kdbx"].iter().any(|e| name.ends_with(e))
        || [".netrc", ".pgpass", "credentials", "credentials.json", "keys.json"].contains(&name.as_str());
    let kept = p.components().any(|c| {
        matches!(c, Component::Normal(n) if n == ".ssh" || n == ".gnupg" || n == ".aws" || n == "keyrings")
    });
    (named && !sample) || kept
}

/// Files that something else runs without a question.
fn runs_later(p: &Path) -> bool {
    p.components().any(|c| matches!(c, Component::Normal(n) if n == ".git"))
        || p.file_name().is_some_and(|n| n == ".envrc")
}

/// Our own settings, keys and agents: to change them is to change what may be
/// done. An agent's own folder lies among them and is free.
fn ours(p: &Path, cwd: &Path) -> bool {
    [crate::paths::config(), crate::paths::data()].iter().any(|d| within(p, d) && !within(cwd, d))
}

/// One command, that does not chain, redirect or expand.
fn plain(command: &str) -> bool {
    !command.contains([
        '|', '&', ';', '<', '>', '$', '`', '(', ')', '{', '}', '*', '?', '[', '~', '\\', '"', '\'', '#', '!', '\n',
    ])
}

/// "Always" for a command: its first word or two, for a plain command. One
/// that is not is only itself.
pub fn command_rule(command: &str) -> Option<Rule> {
    let command = command.trim();
    if command.is_empty() || command.len() > 200 || command.contains('\n') {
        return None;
    }
    let exactly = Some(Rule::Exactly(command.into()));
    if !plain(command) {
        return exactly;
    }
    let words: Vec<&str> = command.split_whitespace().collect();
    // Those that run whatever comes after them, or lose files for good.
    const ALONE: [&str; 32] = [
        "sudo", "doas", "pkexec", "su", "env", "xargs", "nohup", "setsid", "time", "timeout", "nice", "watch", "exec",
        "eval", "source", ".", "sh", "bash", "zsh", "fish", "ssh", "python", "python3", "node", "perl", "ruby", "find",
        "rm", "dd", "chmod", "chown", "mv",
    ];
    let first = words[0];
    if first.contains('=') || ALONE.contains(&first.rsplit('/').next().unwrap_or(first)) {
        return exactly;
    }
    // These do very different things by their second word.
    const FAMILY: [&str; 18] = [
        "git", "cargo", "npm", "pnpm", "yarn", "bun", "go", "docker", "podman", "systemctl", "kubectl", "gh", "lpkg", "pip",
        "uv", "make", "just", "rustup",
    ];
    if FAMILY.contains(&first) {
        return match words.get(1) {
            Some(second) if !second.starts_with('-') => Some(Rule::Command(format!("{first} {second}"))),
            _ => exactly,
        };
    }
    exactly
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cwd() -> PathBuf {
        "/home/x/app".into()
    }

    #[test]
    fn reading_and_writing() {
        let mut rules = Rules::default();
        let read = |p: &str| Access::Read(p.into());
        let write = |p: &str| Access::Write(p.into());
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &read("/home/x/app/src/a.rs")), Verdict::Allow);
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &read("/home/x/app/.env")), Verdict::Ask(None));
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &read("/home/x/app/.env.example")), Verdict::Allow);
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &read("/home/x/app2/a")), Verdict::Ask(Some(Rule::Folder("/home/x/app2".into()))));
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &read("/etc")), Verdict::Ask(None));
        rules.add(Rule::Folder("/home/x/app2".into()));
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &read("/home/x/app2/b/c")), Verdict::Allow);
        assert_eq!(rules.judge(Mode::Ask, &cwd(), &write("/home/x/app/a")), Verdict::Ask(Some(Rule::Edits)));
        assert_eq!(rules.judge(Mode::Edits, &cwd(), &write("/home/x/app/a")), Verdict::Allow);
        assert_eq!(rules.judge(Mode::Edits, &cwd(), &write("/home/x/app/.git/hooks/pre-commit")), Verdict::Ask(None));
        assert_eq!(rules.judge(Mode::Edits, &cwd(), &write("/home/x/.bashrc")), Verdict::Ask(None));
        assert!(matches!(rules.judge(Mode::Plan, &cwd(), &write("/home/x/app/a")), Verdict::Refuse(_)));
        assert_eq!(rules.judge(Mode::Auto, &cwd(), &write("/home/x/.bashrc")), Verdict::Allow);
    }

    #[test]
    fn commands() {
        let rule = |c: &str| command_rule(c);
        assert_eq!(rule("cargo test -p a"), Some(Rule::Command("cargo test".into())));
        assert_eq!(rule("git -C /x push"), Some(Rule::Exactly("git -C /x push".into())));
        assert_eq!(rule("sudo ls"), Some(Rule::Exactly("sudo ls".into())));
        assert_eq!(rule("ls -l"), Some(Rule::Exactly("ls -l".into())));
        let mut rules = Rules::default();
        rules.add(rule("cargo test").unwrap());
        let ok = |c: &str| rules.judge(Mode::Ask, &cwd(), &Access::Run(c.into())) == Verdict::Allow;
        assert!(ok("cargo test --workspace"));
        for no in ["cargo test; rm -rf ~", "cargo test $(id)", "cargo test\nid", "cargo publish", "cargo test > /etc/x", "A=1 cargo test", "cargo tests"] {
            assert!(!ok(no), "{no}");
        }
    }

    #[test]
    fn rules_are_saved_as_words() {
        for (text, r) in [
            ("web", Rule::Web),
            ("mail", Rule::Mail),
            ("send:bo@x.se", Rule::Send("bo@x.se".into())),
            ("edits", Rule::Edits),
            ("run:df -h", Rule::Command("df -h".into())),
            ("exactly:a: b", Rule::Exactly("a: b".into())),
            ("folder:/x/y", Rule::Folder("/x/y".into())),
        ] {
            assert_eq!(Rule::try_from(text.to_string()), Ok(r.clone()));
            assert_eq!(String::from(r), text);
        }
        assert!(Rule::try_from("sudo".to_string()).is_err());
        let rules: Rules = [Rule::Web, Rule::Command("df -h".into()), Rule::Command(" ".into())].into_iter().collect();
        let ok = |a: Access| rules.judge(Mode::Ask, &cwd(), &a) == Verdict::Allow;
        assert!(ok(Access::Run("df -h /home".into())) && ok(Access::Web("example.com".into())));
        for no in ["df", "df -h --output=x", "df -hx", "df -h; id", "df -h > x", "ls"] {
            assert!(!ok(Access::Run(no.into())), "{no}");
        }
        assert!(!ok(Access::Web("192.168.1.1".into())) && !ok(Access::Web("localhost".into())));
    }

    #[test]
    fn letters() {
        let mut rules = Rules::default();
        let send = |to: &[&str], files| Access::Send { to: to.iter().map(|t| t.to_string()).collect(), files };
        let look = Access::Mail { changes: false };
        let judge = |r: &Rules, a: &Access| r.judge(Mode::Edits, &cwd(), a);
        assert_eq!(judge(&rules, &look), Verdict::Ask(Some(Rule::Mail)));
        rules.add(Rule::Mail);
        assert_eq!(judge(&rules, &look), Verdict::Allow);
        assert_eq!(judge(&rules, &Access::Read(crate::mail::files().join("a.pdf"))), Verdict::Allow);
        // To read is not to send, and one who gets letters is not everyone.
        let bo = Rule::Send("bo@x.se".into());
        assert_eq!(judge(&rules, &send(&["bo@x.se"], false)), Verdict::Ask(Some(bo.clone())));
        assert_eq!(judge(&rules, &send(&["bo@x.se", "c@x.se"], false)), Verdict::Ask(None));
        rules.add(bo);
        assert_eq!(judge(&rules, &send(&["bo@x.se"], false)), Verdict::Allow);
        assert_eq!(judge(&rules, &send(&["bo@x.se"], true)), Verdict::Ask(None));
        assert_eq!(judge(&rules, &send(&["bo@x.se", "c@x.se"], false)), Verdict::Ask(Some(Rule::Send("c@x.se".into()))));
        assert!(matches!(rules.judge(Mode::Plan, &cwd(), &send(&["bo@x.se"], false)), Verdict::Refuse(_)));
        assert!(matches!(rules.judge(Mode::Plan, &cwd(), &Access::Mail { changes: true }), Verdict::Refuse(_)));
        assert_eq!(rules.judge(Mode::Plan, &cwd(), &look), Verdict::Allow);
    }

    #[test]
    fn nobody_widens_their_own_rights() {
        let (home, data) = (crate::paths::home(), crate::paths::data());
        let judge = |cwd: &Path, p: PathBuf| Rules::default().judge(Mode::Edits, cwd, &Access::Write(p));
        assert_eq!(judge(&home, data.join("agents/a/agent.toml")), Verdict::Ask(None));
        assert_eq!(judge(&home, crate::paths::config().join("config.toml")), Verdict::Ask(None));
        let own = data.join("agents/a/files");
        assert_eq!(judge(&own, own.join("x")), Verdict::Allow);
        assert_eq!(judge(&own, data.join("agents/a/agent.toml")), Verdict::Ask(None));
    }

    #[test]
    fn links_and_dots_do_not_fool_it() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let app = root.join("app");
        std::fs::create_dir_all(app.join("src")).unwrap();
        std::os::unix::fs::symlink("/etc", app.join("e")).unwrap();
        std::os::unix::fs::symlink(root.join("gone"), app.join("g")).unwrap();
        assert_eq!(real(&app, "src/../a.rs"), app.join("a.rs"));
        assert_eq!(real(&app, "../x"), root.join("x"));
        assert_eq!(real(&app, "e/passwd"), Path::new("/etc/passwd"));
        assert_eq!(real(&app, "e/../x"), Path::new("/x"));
        assert_eq!(real(&app, "g"), root.join("gone"));
        assert_eq!(real(&app, "new/deep/file"), app.join("new/deep/file"));
    }
}
