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

/// What the user has said yes to for the rest of the conversation.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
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
    Tool(String),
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
            Rule::Tool(t) => t.clone(),
        }
    }
}

#[derive(Debug, Default)]
pub struct Rules(HashSet<Rule>);

impl Rules {
    pub fn add(&mut self, r: Rule) {
        self.0.insert(r);
    }

    pub fn judge(&self, mode: Mode, cwd: &Path, access: &Access) -> Verdict {
        if mode == Mode::Plan && matches!(access, Access::Write(_)) {
            return Verdict::Refuse("the user has chosen plan mode: nothing may be changed. Present the plan instead.");
        }
        if mode == Mode::Auto || matches!(access, Access::None) {
            return Verdict::Allow;
        }
        let rule = match access {
            Access::None => None,
            Access::Read(p) if secret(p) => None,
            Access::Read(p) if within(p, cwd) => return Verdict::Allow,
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
            Access::Write(p) if !within(p, cwd) || secret(p) || runs_later(p) => None,
            Access::Write(_) if mode == Mode::Edits => return Verdict::Allow,
            Access::Write(_) => Some(Rule::Edits),
            Access::Run(c) => command_rule(c),
            Access::Web(h) => Some(Rule::Host(h.clone())),
            Access::Other(_, true) => return Verdict::Allow,
            Access::Other(n, false) => Some(Rule::Tool(n.clone())),
        };
        match rule {
            Some(r) if self.0.contains(&r) => Verdict::Allow,
            r => Verdict::Ask(r),
        }
    }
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
fn secret(p: &Path) -> bool {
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

/// "Always" for a command: its first word or two, for a plain command. One
/// that chains, redirects or expands is only itself.
fn command_rule(command: &str) -> Option<Rule> {
    let command = command.trim();
    if command.is_empty() || command.len() > 200 || command.contains('\n') {
        return None;
    }
    let exactly = Some(Rule::Exactly(command.into()));
    if command.contains(['|', '&', ';', '<', '>', '$', '`', '(', ')', '{', '}', '*', '?', '[', '~', '\\', '"', '\'', '#', '!']) {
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
