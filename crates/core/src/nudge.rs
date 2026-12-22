//! What a person looking over the model's shoulder would say, and only when
//! it is a fact: that a file it was asked for is not there, that nothing has
//! been run since the last change, that it does the same thing over and over.
//! Each is said once. Strong models seldom hear any of it.

use std::{
    collections::HashMap,
    hash::{DefaultHasher, Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

use serde_json::Value;

use crate::{permission::Mode, tools::Outcome};

pub const DENIED: &str = "The user said no to this. Do not do it in another way: ask what they want, or go on without it.";

#[derive(Default)]
pub struct Shoulder(Mutex<State>);

#[derive(Default)]
struct State {
    /// A call, and how many times in a row it gave the same.
    calls: HashMap<u64, (u64, u32)>,
    /// Changed since a command was last run.
    unchecked: Vec<String>,
    worked: bool,
    /// The user has said no to something, and knows best.
    refused: bool,
    said_missing: bool,
    said_unchecked: bool,
    silent: u32,
    cut: u32,
}

/// So many times the same call may give the same before it is remarked on.
const AGAIN: u32 = 3;

fn hash(t: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    t.hash(&mut h);
    h.finish()
}

impl Shoulder {
    /// After a call. What is said is added to its result.
    pub fn saw(&self, name: &str, args: &Value, o: &mut Outcome) {
        let mut s = self.0.lock().unwrap();
        s.worked = true;
        s.refused |= o.failed && o.text == DENIED;
        if let Some(c) = &o.change {
            // Something has changed, so the same call may well give something else.
            s.calls.clear();
            if !s.unchecked.contains(&c.path) {
                s.unchecked.push(c.path.clone());
            }
        } else if name == "bash" {
            s.unchecked.clear();
        }
        let got = hash((&o.text, o.failed));
        let last = s.calls.entry(hash((name, args.to_string()))).or_insert((got, 0));
        *last = if last.0 == got { (got, last.1 + 1) } else { (got, 1) };
        if last.1 >= AGAIN {
            let n = last.1;
            o.text.push_str(&format!("\n(This is the same call with the same result, {n} times now. Try something else, or say what is in the way.)"));
        }
    }

    /// Before it stops: whether there is something it should know.
    pub fn before_the_end(&self, question: &str, cwd: &Path, mode: Mode, can_run: bool) -> Option<String> {
        let mut s = self.0.lock().unwrap();
        if mode == Mode::Plan || !s.worked || s.refused {
            return None;
        }
        if !s.said_missing {
            let missing = missing(question, cwd);
            if !missing.is_empty() {
                s.said_missing = true;
                return Some(format!(
                    "<check>The request names {}, and there is no such file. If you were to write it, do that now, with a tool: \
                    what you only say here does not end up in a file. If not, just finish.</check>",
                    missing.join(" and ")
                ));
            }
        }
        // Where every command is a question to the user, they decide.
        if mode == Mode::Auto && can_run && !s.said_unchecked && s.unchecked.iter().any(|p| is_code(p)) {
            s.said_unchecked = true;
            let names: Vec<String> =
                s.unchecked.iter().filter(|p| is_code(p)).take(5).map(|p| crate::paths::under(Path::new(p), cwd)).collect();
            return Some(format!(
                "<check>Nothing has been run since {} was changed. Try it out now, against each thing that was asked for, \
                and put right what is wrong. If it cannot be tried here, say so.</check>",
                names.join(", ")
            ));
        }
        None
    }

    /// It thought, but neither said nor did anything.
    pub fn silent(&self) -> Option<String> {
        let mut s = self.0.lock().unwrap();
        s.silent += 1;
        (s.silent <= 2).then(|| "<check>Nothing came but thoughts. Go on with the work, or give your answer.</check>".into())
    }

    /// The answer was cut at the longest that the model can write.
    pub fn cut(&self) -> Option<String> {
        let mut s = self.0.lock().unwrap();
        s.cut += 1;
        (s.cut <= 3).then(|| {
            "<check>Your answer was cut off at the longest you can write. Go on exactly where it stopped, without repeating anything.</check>".into()
        })
    }
}

const CODE: &[&str] = &[
    "py", "rs", "js", "mjs", "cjs", "ts", "tsx", "jsx", "go", "c", "h", "cc", "cpp", "hpp", "java", "kt", "rb", "php", "sh", "bash", "lua", "swift",
    "cs", "scala", "zig", "sql", "pl", "hs", "ex", "ml", "vue", "svelte",
];
const TEXT: &[&str] = &["json", "toml", "yaml", "yml", "md", "txt", "csv", "tsv", "html", "css", "xml", "svg", "ini", "conf", "tex"];

fn is_code(path: &str) -> bool {
    Path::new(path).extension().and_then(|e| e.to_str()).is_some_and(|e| CODE.contains(&e))
}

/// The files that are named in the question but cannot be found.
fn missing(question: &str, cwd: &Path) -> Vec<String> {
    static NAME: OnceLock<regex::Regex> = OnceLock::new();
    let find = NAME.get_or_init(|| regex::Regex::new(r"[\w~./:@*{}<>$%-]*\w\.([A-Za-z][A-Za-z0-9]{0,6})\b").expect("a fixed expression"));
    let mut names: Vec<&str> = Vec::new();
    for c in find.captures_iter(question) {
        let (name, end) = (&c[0], &c[1]);
        let known = CODE.contains(&end) || TEXT.contains(&end);
        // An address, a pattern, or a library that is called so: Node.js.
        let other = name.contains([':', '@', '*', '{', '<', '$', '%']) || (end == "js" && is_a_library(name));
        let name = c.get(0).map_or("", |m| m.as_str());
        if known && !other && !names.contains(&name) {
            names.push(name);
        }
    }
    names.retain(|n| {
        let direct: PathBuf = crate::permission::real(cwd, n);
        !direct.exists()
    });
    if names.is_empty() || names.len() > 6 {
        return Vec::new();
    }
    // It may lie further down.
    let mut left = names;
    for e in ignore::WalkBuilder::new(cwd).hidden(false).git_ignore(false).max_depth(Some(8)).build().take(50_000).flatten() {
        left.retain(|n| !e.path().ends_with(n.trim_start_matches("./")));
        if left.is_empty() {
            break;
        }
    }
    left.into_iter().map(str::to_string).collect()
}

fn is_a_library(name: &str) -> bool {
    let name = name.to_lowercase();
    ["node.js", "next.js", "vue.js", "nuxt.js", "react.js", "three.js", "express.js", "d3.js", "chart.js", "ember.js", "backbone.js", "alpine.js", "p5.js"]
        .contains(&name.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Change;
    use serde_json::json;
    use std::fs;

    fn changed(path: &Path) -> Outcome {
        let change = Change { path: path.display().to_string(), before: None, after: "x".into() };
        Outcome { text: "ok".into(), failed: false, change: Some(change) }
    }

    #[test]
    fn a_file_that_was_asked_for() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/a.py"), "").unwrap();
        let is = |q: &str| missing(q, dir.path());
        assert_eq!(is("Write answer.json: {…}."), ["answer.json"]);
        assert_eq!(is("Fix a.py and src/a.py"), Vec::<String>::new());
        assert_eq!(is("Put it in out/b.csv."), ["out/b.csv"]);
        assert_eq!(is("See https://example.com/a.html, and Node.js *.rs example.com foo.bar() 3.14"), Vec::<String>::new());
    }

    #[test]
    fn once_and_only_after_work() {
        let dir = tempfile::tempdir().unwrap();
        let s = Shoulder::default();
        let end = |s: &Shoulder, q: &str, m| s.before_the_end(q, dir.path(), m, true);
        assert_eq!(end(&s, "write x.py", Mode::Auto), None);
        s.saw("ls", &json!({}), &mut Outcome::default());
        assert_eq!(end(&s, "write x.py", Mode::Plan), None);
        assert!(end(&s, "write x.py", Mode::Ask).unwrap().contains("x.py"));
        assert_eq!(end(&s, "write x.py", Mode::Ask), None);
        let file = dir.path().join("x.py");
        fs::write(&file, "").unwrap();
        s.saw("write", &json!({}), &mut changed(&file));
        assert_eq!(end(&s, "write x.py", Mode::Ask), None);
        assert!(end(&s, "write x.py", Mode::Auto).unwrap().contains("since x.py was changed"));
        assert_eq!(end(&s, "write x.py", Mode::Auto), None);
    }

    #[test]
    fn a_change_that_was_tried() {
        let s = Shoulder::default();
        s.saw("write", &json!({}), &mut changed(Path::new("/w/x.py")));
        s.saw("bash", &json!({}), &mut Outcome::default());
        assert_eq!(s.before_the_end("fix it", Path::new("/w"), Mode::Auto, true), None);
        s.saw("write", &json!({}), &mut changed(Path::new("/w/notes.md")));
        assert_eq!(s.before_the_end("fix it", Path::new("/w"), Mode::Auto, true), None);
    }

    #[test]
    fn a_no_is_a_no() {
        let s = Shoulder::default();
        s.saw("write", &json!({}), &mut Outcome::failed(DENIED));
        assert_eq!(s.before_the_end("write x.py", Path::new("/w"), Mode::Ask, true), None);
    }

    #[test]
    fn the_same_again() {
        let s = Shoulder::default();
        let call = |args: &Value| {
            let mut o = Outcome::failed("no");
            s.saw("edit", args, &mut o);
            o.text
        };
        let a = json!({"path": "a"});
        assert_eq!((call(&a), call(&a)), ("no".into(), "no".into()));
        assert!(call(&a).contains("3 times now"));
        assert_eq!(call(&json!({"path": "b"})), "no");
    }
}
