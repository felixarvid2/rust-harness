//! What the user, or a project, has written once to be used again: prompts,
//! which are sent with "/name", and skills, instructions for certain tasks that
//! the agent reads when it needs them. They are files, in the places that other
//! agents look in too.

use std::{
    fs,
    path::{Path, PathBuf},
};

use crate::{paths, permission};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ready {
    pub name: String,
    pub about: String,
    pub path: PathBuf,
    pub skill: bool,
}

/// Those that come with the program. One with the same name goes before.
const OURS: [(&str, &str, &str, &str); 2] = [
    (
        "review",
        "Granska det som inte är sparat i en commit",
        "Review what has not been committed",
        "Review the changes in this repository that are not committed yet, or the latest commit if there are none. Look for faults that would do harm, \
         and check each one before you report it. Change nothing. $ARGUMENTS",
    ),
    (
        "init",
        "Skriv en AGENTS.md om projektet",
        "Write an AGENTS.md about the project",
        "Write AGENTS.md at the top of this project, or improve the one that is there: how to build, test and check it, and what someone who works in it \
         has to know and cannot see from the code. Try the commands. Keep it short. $ARGUMENTS",
    ),
];

/// So many skills, and so much about each, fit in what the agent is told.
const MANY: usize = 80;
const ABOUT: usize = 400;

/// From the folder up to the top of its repository.
fn up(cwd: &Path) -> Vec<&Path> {
    match cwd.ancestors().find(|d| d.join(".git").exists()) {
        Some(top) => cwd.ancestors().take_while(|d| d.starts_with(top)).collect(),
        None => vec![cwd],
    }
}

/// A folder with such files. Those in a project come from anywhere, so links in
/// them must not lead out of it. The user's own may lead where they like.
struct Folder {
    at: PathBuf,
    inside: Option<PathBuf>,
}

impl Folder {
    fn read(&self, name: &str) -> Option<(PathBuf, String)> {
        let path = self.at.join(name);
        if let Some(top) = &self.inside {
            let real = path.canonicalize().ok()?;
            if !real.starts_with(top) || permission::secret(&real) {
                return None;
            }
        }
        let text = fs::read_to_string(&path).ok()?;
        Some((path, text))
    }
}

/// These in the project, the nearest first, and then these of the user's.
fn folders(cwd: &Path, near: [&str; 2], own: Vec<PathBuf>) -> Vec<Folder> {
    let up = up(cwd);
    let top = up.last().and_then(|t| t.canonicalize().ok());
    let mut all = Vec::new();
    if let Some(top) = top {
        all.extend(up.iter().flat_map(|d| near.map(|s| Folder { at: d.join(s), inside: Some(top.clone()) })));
    }
    all.extend(own.into_iter().map(|at| Folder { at, inside: None }));
    all
}

fn skill_folders(cwd: &Path) -> Vec<Folder> {
    let (config, home) = (paths::config(), paths::home());
    folders(cwd, [".agents/skills", ".claude/skills"], vec![config.join("skills"), home.join(".agents/skills"), home.join(".claude/skills")])
}

pub fn skills(cwd: &Path) -> Vec<Ready> {
    let mut all: Vec<Ready> = Vec::new();
    for folder in skill_folders(cwd) {
        for name in names(&folder.at) {
            let Some((path, text)) = folder.read(&format!("{name}/SKILL.md")) else { continue };
            let (head, _) = head(&text);
            let name = value(head, "name").unwrap_or(name);
            if !all.iter().any(|s| s.name == name) && all.len() < MANY {
                let about = short(&value(head, "description").unwrap_or_default());
                all.push(Ready { name, about, path, skill: true });
            }
        }
    }
    all
}

/// Whether a file belongs to a skill, so that it may be read without asking.
pub fn is_skill(cwd: &Path, path: &Path) -> bool {
    skill_folders(cwd).iter().any(|f| {
        let real = f.at.canonicalize().ok().filter(|r| f.inside.as_ref().is_none_or(|top| r.starts_with(top)));
        real.is_some_and(|r| path.starts_with(r))
    })
}

/// What "/" offers: the prompts, and then the skills.
pub fn ready(cwd: &Path) -> Vec<Ready> {
    let own = vec![paths::config().join("prompts"), paths::home().join(".claude/commands")];
    let mut all: Vec<Ready> = Vec::new();
    for folder in folders(cwd, [".loriner/prompts", ".claude/commands"], own) {
        for name in names(&folder.at) {
            let Some(short_name) = name.strip_suffix(".md") else { continue };
            let Some((path, text)) = folder.read(&name) else { continue };
            let (head, body) = head(&text);
            let first = || body.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default().trim_start_matches(['#', ' ']).to_string();
            let about = short(&value(head, "description").unwrap_or_else(first));
            if !all.iter().any(|r| r.name == short_name) {
                all.push(Ready { name: short_name.into(), about, path, skill: false });
            }
        }
    }
    let ours = OURS.iter().map(|(name, sv, en, _)| Ready { name: (*name).into(), about: crate::words::tr(sv, en).into(), path: PathBuf::new(), skill: false });
    for r in ours.chain(skills(cwd)) {
        if !all.iter().any(|o| o.name == r.name) {
            all.push(r);
        }
    }
    all
}

/// "/name the rest" as what it stands for. None: it stands for nothing here.
pub fn whole(cwd: &Path, text: &str) -> Option<String> {
    let (name, rest) = text.strip_prefix('/')?.split_once(char::is_whitespace).unwrap_or((&text[1..], ""));
    let rest = rest.trim();
    let r = ready(cwd).into_iter().find(|r| r.name == name)?;
    if r.skill {
        let more = if rest.is_empty() { String::new() } else { format!("\n\n{rest}") };
        return Some(format!("Use the skill in {}.{more}", r.path.display()));
    }
    let file = match OURS.iter().find(|o| r.path.as_os_str().is_empty() && o.0 == name) {
        Some(o) => o.3.to_string(),
        None => fs::read_to_string(&r.path).ok()?,
    };
    let body = head(&file).1.trim();
    Some(if body.contains("$ARGUMENTS") {
        body.replace("$ARGUMENTS", rest).trim_end().into()
    } else if rest.is_empty() {
        body.into()
    } else {
        format!("{body}\n\n{rest}")
    })
}

fn names(folder: &Path) -> Vec<String> {
    let mut all: Vec<String> = fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok()).collect();
    all.sort();
    all
}

fn short(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match flat.char_indices().nth(ABOUT) {
        Some((i, _)) => format!("{}…", &flat[..i]),
        None => flat,
    }
}

/// What is between the lines of dashes at the top, and what comes after.
fn head(text: &str) -> (&str, &str) {
    let text = text.trim_start_matches('\u{feff}');
    let Some(rest) = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n")) else { return ("", text) };
    let mut at = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end() == "---" {
            return (&rest[..at], &rest[at + line.len()..]);
        }
        at += line.len();
    }
    ("", text)
}

/// One value of the little YAML that is used there: on its line, in quotes, or
/// on the lines below, further in.
fn value(head: &str, key: &str) -> Option<String> {
    let mut lines = head.lines();
    let first = lines.find_map(|l| l.strip_prefix(key)?.trim_start().strip_prefix(':'))?.trim();
    let mut text = if matches!(first, "|" | ">" | "|-" | ">-" | "|+" | ">+") { String::new() } else { first.to_string() };
    for l in lines.take_while(|l| l.is_empty() || l.starts_with([' ', '\t'])) {
        text.push(' ');
        text.push_str(l.trim());
    }
    let text = text.trim();
    let bare = ['"', '\''].iter().find_map(|q| text.strip_prefix(*q)?.strip_suffix(*q)).unwrap_or(text);
    (!bare.is_empty()).then(|| bare.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heads() {
        let (h, b) = head("---\nname: a\ndescription: >-\n  one\n  two\nx: \"y: z\"\n---\nBody\n---\n");
        assert_eq!((value(h, "name").as_deref(), value(h, "description").as_deref(), b), (Some("a"), Some("one two"), "Body\n---\n"));
        assert_eq!((value(h, "x").as_deref(), value(h, "nam")), (Some("y: z"), None));
        assert_eq!(head("---\nno end"), ("", "---\nno end"));
        assert_eq!(head("text"), ("", "text"));
    }

    #[test]
    fn the_nearest_is_the_one() {
        let dir = tempfile::tempdir().unwrap();
        let put = |p: &str, t: &str| {
            let p = dir.path().join(p);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, t).unwrap();
        };
        fs::create_dir(dir.path().join(".git")).unwrap();
        put(".agents/skills/pdf/SKILL.md", "---\nname: pdf\ndescription: far\n---\n");
        put("sub/.claude/skills/pdf/SKILL.md", "---\nname: pdf\ndescription: near\n---\n");
        put(".claude/commands/fix.md", "---\ndescription: Fix it\n---\nFix $ARGUMENTS now.\n");
        put(".loriner/prompts/look.md", "# Look at this\n\nthoroughly");
        let cwd = dir.path().join("sub");
        let found = skills(&cwd);
        assert_eq!(found.iter().filter(|s| s.name == "pdf").map(|s| s.about.as_str()).collect::<Vec<_>>(), ["near"]);
        assert!(is_skill(&cwd, &found[0].path.canonicalize().unwrap()) && !is_skill(&cwd, &cwd.join("x")));
        let all = ready(&cwd);
        let about = |n: &str| all.iter().find(|r| r.name == n).map(|r| r.about.as_str());
        assert_eq!((about("fix"), about("look")), (Some("Fix it"), Some("Look at this")));
        assert_eq!(whole(&cwd, "/fix the bug").unwrap(), "Fix the bug now.");
        assert_eq!(whole(&cwd, "/look\nand here").unwrap(), "# Look at this\n\nthoroughly\n\nand here");
        assert!(whole(&cwd, "/pdf").unwrap().ends_with("pdf/SKILL.md."));
        assert!(whole(&cwd, "/review").unwrap().ends_with("Change nothing."));
        // What a project brings may not lead out of it.
        let out = tempfile::tempdir().unwrap();
        fs::write(out.path().join("key.md"), "hemligt").unwrap();
        std::os::unix::fs::symlink(out.path().join("key.md"), dir.path().join(".claude/commands/review.md")).unwrap();
        std::os::unix::fs::symlink(out.path(), dir.path().join(".claude/skills")).unwrap();
        assert!(whole(&cwd, "/review").unwrap().ends_with("Change nothing."));
        assert!(!is_skill(&cwd, &out.path().canonicalize().unwrap().join("key.md")));
        assert!(whole(&cwd, "/usr/bin is a folder").is_none() && whole(&cwd, "fix").is_none());
    }
}
