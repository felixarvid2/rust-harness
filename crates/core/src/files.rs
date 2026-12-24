//! The names of the files in a folder, and the ones that someone who writes a
//! few letters is likely to mean.

use std::path::Path;

/// More than this is not kept: it is for writing names, not for searching.
const MANY: usize = 200_000;

/// All files below the folder, but not those that git is told to ignore. From
/// the folder, in order.
pub fn names(folder: &Path) -> Vec<String> {
    let all = std::sync::Mutex::new(Vec::new());
    let walk = ignore::WalkBuilder::new(folder).hidden(false).filter_entry(|e| e.file_name() != ".git").require_git(false).build_parallel();
    walk.run(|| {
        let mut mine = Mine { names: Vec::new(), all: &all };
        Box::new(move |e| {
            if let Ok(e) = e
                && e.file_type().is_some_and(|t| t.is_file())
                && let Some(name) = e.path().strip_prefix(folder).ok().and_then(Path::to_str)
            {
                mine.names.push(name.to_string());
                if mine.names.len() > MANY {
                    return ignore::WalkState::Quit;
                }
            }
            ignore::WalkState::Continue
        })
    });
    let mut all = all.into_inner().unwrap();
    all.sort_unstable();
    all.truncate(MANY);
    all
}

/// What one thread has found, handed over when it is done.
struct Mine<'a> {
    names: Vec<String>,
    all: &'a std::sync::Mutex<Vec<String>>,
}

impl Drop for Mine<'_> {
    fn drop(&mut self) {
        self.all.lock().unwrap().append(&mut self.names);
    }
}

/// The names that have all the letters in their order, the likeliest first.
pub fn likely<'a>(names: &'a [String], letters: &str, most: usize) -> Vec<&'a str> {
    let letters: Vec<char> = letters.to_lowercase().chars().collect();
    let mut all: Vec<(i32, &str)> = names.iter().filter_map(|n| Some((score(n, &letters)?, n.as_str()))).collect();
    let order = |a: &(i32, &str), b: &(i32, &str)| b.0.cmp(&a.0).then(a.1.len().cmp(&b.1.len())).then(a.1.cmp(b.1));
    if all.len() > most && most > 0 {
        all.select_nth_unstable_by(most - 1, order);
        all.truncate(most);
    }
    all.sort_unstable_by(order);
    all.into_iter().map(|(_, n)| n).collect()
}

/// Letters that follow each other, that begin a word and that are in the
/// file's own name count for more.
fn score(name: &str, letters: &[char]) -> Option<i32> {
    // From the end: the file's own name is what people write.
    let own = name.rfind('/').map_or(0, |i| i + 1);
    let mut left = letters.iter().rev().peekable();
    let (mut sum, mut last) = (0, usize::MAX);
    let mut after: Option<char> = None;
    let begins = |c: char, before: Option<char>| match before {
        None => true,
        Some(b) => !b.is_alphanumeric() || (b.is_lowercase() && c.is_uppercase()),
    };
    let mut all = name.char_indices().rev().peekable();
    while let Some((i, c)) = all.next() {
        let Some(want) = left.peek() else { break };
        if c.to_lowercase().next() != Some(**want) {
            after = Some(c);
            continue;
        }
        left.next();
        sum += 1;
        if after.is_none() && last != usize::MAX {
            sum += 6;
        }
        if i >= own {
            sum += 3;
        }
        if begins(c, all.peek().map(|(_, b)| *b)) {
            sum += 5;
        }
        last = i;
        after = None;
    }
    left.peek().is_none().then_some(sum)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_meant_comes_first() {
        let names: Vec<String> =
            ["crates/app/src/main.rs", "crates/app/src/mail.rs", "docs/maintenance.md", "crates/core/src/model/air.rs", "README.md"].map(String::from).to_vec();
        assert_eq!(likely(&names, "main", 9)[0], "crates/app/src/main.rs");
        assert_eq!(likely(&names, "readme", 9), ["README.md"]);
        assert_eq!(likely(&names, "app/ma", 9), ["crates/app/src/mail.rs", "crates/app/src/main.rs"]);
        assert_eq!(likely(&names, "", 2).len(), 2);
        assert!(likely(&names, "xyz", 9).is_empty());
    }

    #[test]
    fn ignored_files_are_not_there() {
        let dir = tempfile::tempdir().unwrap();
        let put = |p: &str| {
            let p = dir.path().join(p);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "x").unwrap();
        };
        ["a.rs", "d/b.rs", "target/c.rs", ".git/x", ".github/w.yml"].into_iter().for_each(put);
        std::fs::write(dir.path().join(".gitignore"), "target\n").unwrap();
        assert_eq!(names(dir.path()), [".github/w.yml", ".gitignore", "a.rs", "d/b.rs"]);
    }
}
