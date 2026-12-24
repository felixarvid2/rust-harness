//! What git knows of the folder that is worked in: which files an answer has
//! changed, whoever answered and however it was done, what is not committed,
//! and working copies of their own for conversations.

use std::{
    collections::{HashMap, HashSet},
    io::Read,
    ffi::OsStr,
    fs,
    os::unix::fs::DirBuilderExt,
    path::{Path, PathBuf},
    process::Stdio,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

use tokio::{io::AsyncWriteExt, process::Command};

use crate::{event::Change, paths};

/// Files larger than this are not kept as they were.
const LARGE: u64 = 1 << 20;
/// An answer that changes more files than this has switched to another branch,
/// or something like it: that is not for us to keep.
const MANY: usize = 200;
/// A folder that takes longer than this to look through is let be.
const SOON: Duration = Duration::from_secs(3);

/// Git, without anything that the folder itself could have it run.
fn git(at: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(at);
    for set in ["core.fsmonitor=false", "core.hooksPath=/dev/null", "core.quotePath=false", "gc.auto=0", "maintenance.auto=false"] {
        c.args(["-c", set]);
    }
    c.envs([("GIT_TERMINAL_PROMPT", "0"), ("GIT_OPTIONAL_LOCKS", "0"), ("LC_ALL", "C.UTF-8")]);
    // What is missing is not fetched: the folder says from where, and with what.
    c.envs([("GIT_NO_LAZY_FETCH", "1"), ("GIT_ALLOW_PROTOCOL", "none"), ("GIT_LFS_SKIP_SMUDGE", "1")]);
    for k in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE", "GIT_OBJECT_DIRECTORY"] {
        c.env_remove(k);
    }
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
    c
}

/// What it says, or what it complains about.
async fn say(c: &mut Command, input: Option<Vec<u8>>) -> Result<Vec<u8>, String> {
    if input.is_some() {
        c.stdin(Stdio::piped());
    }
    let mut child = c.spawn().map_err(|e| format!("git: {e}"))?;
    let stdin = child.stdin.take();
    let write = async {
        if let (Some(mut to), Some(text)) = (stdin, input) {
            let _ = to.write_all(&text).await;
        }
    };
    let ((), done) = tokio::join!(write, child.wait_with_output());
    let done = done.map_err(|e| format!("git: {e}"))?;
    if done.status.success() {
        return Ok(done.stdout);
    }
    let why = String::from_utf8_lossy(&done.stderr).trim().to_string();
    Err(if why.is_empty() { format!("git: {}", done.status) } else { why })
}

async fn text(at: &Path, args: &[&str]) -> Result<String, String> {
    let out = say(git(at).args(args), None).await?;
    Ok(String::from_utf8_lossy(&out).trim_end().to_string())
}

/// What git-lfs writes in the settings of a folder.
const LFS: [&str; 6] = [
    "git-lfs clean -- %f",
    "git-lfs smudge -- %f",
    "git-lfs filter-process",
    "git-lfs smudge --skip -- %f",
    "git-lfs filter-process --skip",
    "git-lfs clean %f",
];

/// The top of the repository that a folder is in. The settings could say that
/// it is somewhere else, but where a folder begins is not for them to say.
async fn top_of(cwd: &Path) -> Result<PathBuf, String> {
    let top = PathBuf::from(text(cwd, &["rev-parse", "--show-toplevel"]).await?);
    let near = cwd.canonicalize().ok().and_then(|c| c.ancestors().find(|d| d.join(".git").exists()).map(Path::to_path_buf));
    if near.is_none_or(|n| Some(n) != top.canonicalize().ok()) {
        return Err(format!("git: core.worktree = {}", top.display()));
    }
    Ok(top)
}

/// A setting of the folder's own that names a program that git, or git-lfs,
/// would run for what we ask of it. A folder from anywhere could name anything.
/// The user's own settings are the user's.
async fn runs_program(at: &Path) -> Option<String> {
    let which = r"^(hook\..*|filter\..*\.(clean|smudge|process)|merge\..*\.driver|gpg\.(.*\.)?(program|defaultkeycommand)|gc\.recentobjectshook|core\.alternaterefscommand|lfs\.(extension|customtransfer)\..*|lfs\.(.*\.)?standalonetransferagent)$";
    let all = say(git(at).args(["config", "--show-scope", "--includes", "-z", "--get-regexp", which]), None).await.ok()?;
    let mut parts = all.split(|b| *b == 0);
    while let (Some(scope), Some(set)) = (parts.next(), parts.next()) {
        let set = String::from_utf8_lossy(set);
        let (name, value) = set.split_once('\n').unwrap_or((&set, ""));
        if [&b"local"[..], b"worktree"].contains(&scope) && !(name.starts_with("filter.") && LFS.contains(&value)) {
            return Some(name.into());
        }
    }
    None
}

/// For what the user has asked for: why it is not done.
async fn harmless(at: &Path) -> Result<(), String> {
    match runs_program(at).await {
        Some(name) => Err(format!(
            "{} {name}. {}",
            crate::words::tr("Mappens egna git-inställningar har ett program som git skulle köra:", "The folder's own git settings have a program that git would run:"),
            crate::words::tr("Använd git i en terminal om du litar på det.", "Use git in a terminal if you trust it."),
        )),
        None => Ok(()),
    }
}

// --- before and after an answer ------------------------------------------------------

/// A folder of our own for as long as an answer takes.
struct Own(PathBuf);

impl Own {
    fn new() -> Option<Self> {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let all = paths::cache().join("before");
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        if n == 0 {
            sweep(&all);
        }
        let dir = all.join(format!("{}-{n}", std::process::id()));
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir.join("objects")).ok()?;
        Some(Self(dir))
    }
}

impl Drop for Own {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Take away what those that did not end well have left.
fn sweep(all: &Path) {
    for e in fs::read_dir(all).into_iter().flatten().flatten() {
        let name = e.file_name();
        let whose = name.to_str().and_then(|n| n.split_once('-')).map(|(p, _)| p.to_string());
        if whose.is_some_and(|p| p.bytes().all(|b| b.is_ascii_digit()) && !Path::new("/proc").join(p).exists()) {
            let _ = fs::remove_dir_all(e.path());
        }
    }
}

/// A repository as it was before an answer. Nothing is written in it: git is
/// given an index and a place for new objects of our own.
pub struct Before {
    top: PathBuf,
    objects: PathBuf,
    own: Own,
    tree: String,
    /// What is not in the tree although it is there: what git is told to ignore,
    /// folders with a slash at the end, and what is too large.
    left: HashSet<Vec<u8>>,
}

impl Before {
    /// None outside a repository, and where it would take too long.
    pub async fn look(cwd: &Path) -> Option<Self> {
        let look = async {
            top_of(cwd).await.ok()?;
            let places = text(cwd, &["rev-parse", "--path-format=absolute", "--show-toplevel", "--git-path", "index", "--git-path", "objects"]).await.ok()?;
            let mut places = places.lines().map(PathBuf::from);
            let (top, index, objects) = (places.next()?, places.next()?, places.next()?);
            // Everything the user has is too much to look through.
            if top == paths::home() || runs_program(&top).await.is_some() {
                return None;
            }
            let own = Own::new()?;
            if index.exists() {
                fs::copy(&index, own.0.join("index")).ok()?;
            }
            let mut b = Self { top, objects, own, tree: String::new(), left: HashSet::new() };
            let (now, ignored) = tokio::join!(b.now(), ignored(&b.top));
            let (tree, mut left) = now.ok()?;
            left.extend(ignored.ok()?);
            (b.tree, b.left) = (tree, left);
            Some(b)
        };
        tokio::time::timeout(SOON, look).await.ok().flatten()
    }

    fn git(&self) -> Command {
        let mut c = git(&self.top);
        c.env("GIT_INDEX_FILE", self.own.0.join("index"))
            .env("GIT_OBJECT_DIRECTORY", self.own.0.join("objects"))
            .env("GIT_ALTERNATE_OBJECT_DIRECTORIES", &self.objects);
        c
    }

    /// Whether we do not know what was in it.
    fn unknown(&self, name: &Path) -> bool {
        use std::os::unix::ffi::OsStrExt;
        let name = name.as_os_str().as_bytes();
        self.left.contains(name) || name.iter().enumerate().any(|(i, b)| *b == b'/' && self.left.contains(&name[..=i]))
    }

    /// The files as they are, as one of git's trees, and those that are too large.
    async fn now(&self) -> Result<(String, HashSet<Vec<u8>>), String> {
        let changed = say(self.git().args(["ls-files", "-z", "--modified", "--others", "--exclude-standard"]), None).await?;
        let (mut list, mut large) = (Vec::new(), HashSet::new());
        for name in changed.split(|b| *b == 0).filter(|n| !n.is_empty()) {
            let small = match fs::symlink_metadata(self.top.join(path_of(name))) {
                Ok(m) => m.is_file() && m.len() <= LARGE,
                Err(_) => true,
            };
            if small {
                list.extend_from_slice(name);
                list.push(0);
            } else {
                large.insert(name.to_vec());
            }
        }
        if !list.is_empty() {
            say(self.git().args(["update-index", "--add", "--remove", "-z", "--stdin"]), Some(list)).await?;
        }
        let tree = say(self.git().args(["write-tree"]), None).await?;
        Ok((String::from_utf8_lossy(&tree).trim().to_string(), large))
    }

    /// The files of text that are not as they were. `known`: those already told
    /// of, and what was in them then.
    pub async fn changes(&self, known: &HashMap<String, Option<String>>) -> Vec<Change> {
        let find = async {
            let (tree, _) = self.now().await.ok()?;
            if tree == self.tree {
                return Some(Vec::new());
            }
            let raw = say(self.git().args(["diff-tree", "-r", "-z", "--no-renames", "--raw", &self.tree, &tree]), None).await.ok()?;
            let mut parts = raw.split(|b| *b == 0);
            let mut found = Vec::new();
            while let (Some(about), Some(name)) = (parts.next(), parts.next()) {
                // ":100644 100644 OLD NEW M"
                let about = String::from_utf8_lossy(about).into_owned();
                let mut about = about.trim_start_matches(':').split(' ');
                let (was, is, old) = (about.next()?.to_string(), about.next()?.to_string(), about.next()?.to_string());
                if [&was, &is].iter().all(|m| m.starts_with("100") || *m == "000000") && !name.contains(&b'\n') {
                    found.push((path_of(name).to_path_buf(), was != "000000", is != "000000", old));
                }
            }
            Some(found)
        };
        let Ok(Some(found)) = tokio::time::timeout(SOON * 2, find).await else { return Vec::new() };
        if found.len() > MANY {
            return Vec::new();
        }
        let mut all = Vec::new();
        let mut same: HashSet<&String> = known.keys().collect();
        for (name, was, is, old) in found {
            let path = self.top.join(&name);
            let shown = path.display().to_string();
            same.remove(&shown);
            let after = if is { fs::read(&path).ok().and_then(|b| String::from_utf8(b).ok()) } else { None };
            if is && after.as_ref().is_none_or(|t| t.contains('\0')) {
                continue;
            }
            let before = match known.get(&shown) {
                Some(last) if *last == after => continue,
                Some(last) => last.clone(),
                // Not for us to say that it is new, or how it was.
                None if self.unknown(&name) => continue,
                None if was => {
                    // As it lay on the disk, whatever git does with ends of lines.
                    let named = format!("--path={}", name.display());
                    let old = say(self.git().args(["cat-file", "--filters", &named, &old]), None).await;
                    let Some(old) = old.ok().and_then(|b| String::from_utf8(b).ok()).filter(|t| !t.contains('\0')) else { continue };
                    // What git-lfs has elsewhere is not fetched.
                    if old.starts_with("version https://git-lfs.github.com/") {
                        continue;
                    }
                    Some(old)
                }
                None => None,
            };
            all.push(Change { path: shown, before, gone: after.is_none(), after: after.unwrap_or_default() });
        }
        // Changed, told of, and then changed back.
        for path in same.into_iter().filter(|p| Path::new(p).starts_with(&self.top)) {
            let after = match fs::read(path) {
                Ok(b) => String::from_utf8(b).ok().map(Some),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Some(None),
                Err(_) => None,
            };
            if let Some(after) = after.filter(|a| *a != known[path]) {
                all.push(Change { path: path.clone(), before: known[path].clone(), gone: after.is_none(), after: after.unwrap_or_default() });
            }
        }
        all
    }
}

/// What git is told to ignore in a working copy, whole folders as one.
async fn ignored(top: &Path) -> Result<Vec<Vec<u8>>, String> {
    let all = say(git(top).args(["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"]), None).await?;
    let all: Vec<&[u8]> = all.split(|b| *b == 0).filter(|n| !n.is_empty()).collect();
    // A folder is also there when all that is in it is ignored, and then so is
    // what is in it. What comes there later need not be.
    let parents: HashSet<&[u8]> = all.iter().flat_map(|n| n[..n.len() - 1].iter().enumerate().filter(|(_, b)| **b == b'/').map(|(i, _)| &n[..=i])).collect();
    Ok(all.iter().filter(|n| !parents.contains(*n)).map(|n| n.to_vec()).collect())
}

fn path_of(name: &[u8]) -> &Path {
    use std::os::unix::ffi::OsStrExt;
    Path::new(OsStr::from_bytes(name))
}

// --- what is not committed ------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub top: PathBuf,
    /// Empty: none, the latest commit was taken out by itself.
    pub branch: String,
    pub files: Vec<File>,
    /// The working copy is a conversation's own.
    pub copy: Option<Copy>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct File {
    /// From the top of the repository.
    pub path: String,
    pub plus: usize,
    pub minus: usize,
    pub new: bool,
}

/// Where a working copy came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Copy {
    pub home: PathBuf,
    pub into: String,
    /// Commits that the original does not have.
    pub ahead: usize,
    /// What git ignores in it. It goes when the copy goes.
    pub ignored: Vec<String>,
}

/// The most that is shown of a file that git does not know yet.
const SHOWN: usize = 200_000;

pub fn is_repo(cwd: &Path) -> bool {
    cwd.ancestors().any(|d| d.join(".git").exists())
}

pub async fn state(cwd: &Path) -> Result<State, String> {
    let top = top_of(cwd).await?;
    harmless(&top).await?;
    // Nor is it asked what has changed in repositories inside this one, which
    // have settings of their own.
    let (branch, list, numbers) = tokio::join!(
        async { text(&top, &["branch", "--show-current"]).await },
        async { say(git(&top).args(["status", "--porcelain=v1", "-z", "--untracked-files=all", "--no-renames", "--ignore-submodules=dirty"]), None).await },
        async { say(git(&top).args(["diff", "--numstat", "-z", "--no-renames", "--no-ext-diff", "--no-textconv", "--ignore-submodules=dirty", "HEAD"]), None).await },
    );
    // Before the first commit there is nothing to compare with.
    let numbers = numbers.unwrap_or_default();
    let counted: HashMap<String, (usize, usize)> = numbers
        .split(|b| *b == 0)
        .filter_map(|l| {
            let l = String::from_utf8_lossy(l);
            let mut parts = l.splitn(3, '\t');
            let (plus, minus) = (parts.next()?.parse().unwrap_or(0), parts.next()?.parse().unwrap_or(0));
            Some((parts.next()?.to_string(), (plus, minus)))
        })
        .collect();
    let list = list?;
    let files = list.split(|b| *b == 0).filter(|l| l.len() > 3).map(|l| {
        let path = String::from_utf8_lossy(&l[3..]).into_owned();
        let known = counted.get(&path).copied();
        let lines = || new_text(&top.join(&path)).map_or(0, |t| t.lines().count());
        let (plus, minus) = known.unwrap_or_else(|| (lines(), 0));
        File { new: known.is_none(), plus, minus, path }
    });
    let files = files.collect();
    let branch = branch?;
    let copy = came_from(&top, &branch).await;
    Ok(State { files, copy, branch, top })
}

/// What is in a file that git does not know, if it is text and not too long.
/// Of a link it is where it leads.
fn new_text(path: &Path) -> Option<String> {
    let about = fs::symlink_metadata(path).ok()?;
    if about.is_symlink() {
        return Some(fs::read_link(path).ok()?.display().to_string());
    }
    if !about.is_file() || about.len() >= SHOWN as u64 {
        return None;
    }
    let mut text = String::new();
    fs::File::open(path).ok()?.take(SHOWN as u64).read_to_string(&mut text).ok()?;
    (!text.contains('\0')).then_some(text)
}

/// One file's changes since the latest commit, as a unified diff.
pub async fn diff(top: &Path, f: &File) -> Result<String, String> {
    if f.new {
        let after = new_text(&top.join(&f.path)).ok_or_else(|| crate::words::tr("går inte att visa som text", "cannot be shown as text"))?;
        return Ok(crate::tools::diff(&Change { path: String::new(), before: None, after, gone: false }));
    }
    harmless(top).await?;
    let args = ["--literal-pathspecs", "diff", "--ignore-submodules=dirty", "--no-ext-diff", "--no-textconv", "--no-renames", "--no-color", "--submodule=short", "HEAD", "--", &f.path];
    let whole = text(top, &args).await?;
    // Without git's own lines at the top.
    Ok(whole.find("\n@@").map_or(String::new(), |i| whole[i + 1..].to_string()))
}

/// Commit these files as they are, and nothing else. The user's own hooks run.
pub async fn commit(top: &Path, files: &[String], message: &str) -> Result<(), String> {
    if message.trim().is_empty() || files.is_empty() {
        return Err(crate::words::tr("inget att spara", "nothing to commit").into());
    }
    harmless(top).await?;
    let list = |only: &dyn Fn(&str) -> bool| -> Vec<u8> { files.iter().filter(|f| only(f)).flat_map(|f| f.bytes().chain([0])).collect() };
    let own = || {
        let mut c = Command::new("git");
        c.arg("-C").arg(top).arg("--literal-pathspecs").env("GIT_TERMINAL_PROMPT", "0").env("GIT_EDITOR", "true");
        c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);
        c
    };
    let from = ["--pathspec-from-file=-", "--pathspec-file-nul"];
    // Those that are gone may be unknown to git already, and need no adding.
    let there = list(&|f| fs::symlink_metadata(top.join(f)).is_ok());
    if !there.is_empty() {
        say(own().args(["add", "--all"]).args(from), Some(there)).await?;
    }
    say(own().args(["commit", "--quiet", "--only", "-m", message.trim()]).args(from), Some(list(&|_| true))).await.map(|_| ())
}

// --- working copies --------------------------------------------------------------------

fn copies() -> PathBuf {
    paths::data().join("copies")
}

/// A working copy of the latest commit, on a branch of its own, so that a
/// conversation can work without disturbing anything else.
pub async fn copy(cwd: &Path) -> Result<PathBuf, String> {
    let top = top_of(cwd).await?;
    harmless(&top).await?;
    let from = text(&top, &["branch", "--show-current"]).await?;
    let name = top.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let short = format!("{:x}", now & 0xff_ffff);
    let (branch, at) = (format!("loriner/{short}"), copies().join(format!("{name}-{short}")));
    fs::create_dir_all(copies()).map_err(|e| e.to_string())?;
    text(&top, &["worktree", "add", "--quiet", "-b", &branch, &at.display().to_string()]).await?;
    fill(&at).await;
    if !from.is_empty() {
        text(&top, &["config", &format!("branch.{branch}.loriner"), &from]).await?;
    }
    // The same place in it as in the original.
    let inside = cwd.canonicalize().ok().and_then(|c| c.strip_prefix(&top).ok().map(|p| at.join(p)));
    Ok(inside.filter(|p| p.is_dir()).unwrap_or(at))
}

/// Put what git-lfs has here already in its files. Nothing is fetched.
async fn fill(at: &Path) {
    if fs::read_to_string(at.join(".gitattributes")).is_ok_and(|t| t.contains("filter=lfs")) {
        let _ = text(at, &["lfs", "checkout"]).await;
    }
}

pub fn is_copy(cwd: &Path) -> bool {
    cwd.starts_with(copies())
}

async fn came_from(top: &Path, branch: &str) -> Option<Copy> {
    if !is_copy(top) || branch.is_empty() {
        return None;
    }
    let into = text(top, &["config", &format!("branch.{branch}.loriner")]).await.ok()?;
    let common = PathBuf::from(text(top, &["rev-parse", "--path-format=absolute", "--git-common-dir"]).await.ok()?);
    let ahead = text(top, &["rev-list", "--count", &format!("{into}..{branch}")]).await.ok()?.parse().unwrap_or(0);
    let ignored = ignored(top).await.ok()?.iter().map(|n| String::from_utf8_lossy(n).into_owned()).collect();
    Some(Copy { home: common.parent()?.into(), into, ahead, ignored })
}

/// Bring the commits of a working copy home, and take the copy away. If the two
/// do not go together everything is left as it was.
pub async fn bring_home(s: &State) -> Result<(), String> {
    use crate::words::tr;
    let c = s.copy.as_ref().ok_or("not a copy")?;
    if !s.files.is_empty() {
        return Err(tr("spara ändringarna i en commit först", "commit the changes first").into());
    }
    harmless(&c.home).await?;
    // Its own merge can be undone if it does not go well, but not one that the
    // user has begun. (While a rebase is under way no branch is out.)
    for under_way in ["MERGE_HEAD", "CHERRY_PICK_HEAD", "REVERT_HEAD"] {
        if text(&c.home, &["rev-parse", "--quiet", "--verify", under_way]).await.is_ok() {
            return Err(format!("{} {}", paths::short(&c.home), tr("har redan en sammanslagning på gång", "already has a merge under way")));
        }
    }
    let on = text(&c.home, &["branch", "--show-current"]).await?;
    if on != c.into {
        return Err(format!("{} {}: {on}", paths::short(&c.home), tr("står på en annan gren", "is on another branch")));
    }
    if c.ahead > 0
        && let Err(e) = text(&c.home, &["merge", "--no-edit", "--no-stat", "--quiet", &s.branch]).await
    {
        let _ = text(&c.home, &["merge", "--abort"]).await;
        let why = if e.starts_with("git: ") { tr("ändringarna krockar", "the changes conflict").into() } else { e };
        return Err(why);
    }
    fill(&c.home).await;
    drop_copy(s).await
}

/// Take a working copy away. Git says no if anything in it would be lost, but
/// for what it ignores: that is in the `State`, for the user to be told of.
pub async fn drop_copy(s: &State) -> Result<(), String> {
    let c = s.copy.as_ref().ok_or("not a copy")?;
    text(&c.home, &["worktree", "remove", &s.top.display().to_string()]).await?;
    // Where the original is on another branch than then, git keeps this one.
    let _ = text(&c.home, &["branch", "--quiet", "-d", &s.branch]).await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path();
        text(at, &["init", "-q", "-b", "main"]).await.unwrap();
        text(at, &["config", "user.name", "x"]).await.unwrap();
        text(at, &["config", "user.email", "x@example.com"]).await.unwrap();
        for (name, content) in [("a", "ett\n"), ("b", "två\n"), ("d/c", "tre\n"), (".gitignore", "bygge\n")] {
            fs::create_dir_all(at.join(name).parent().unwrap()).unwrap();
            fs::write(at.join(name), content).unwrap();
        }
        text(at, &["add", "-A"]).await.unwrap();
        text(at, &["commit", "-qm", "först"]).await.unwrap();
        dir
    }

    #[tokio::test]
    async fn what_an_answer_changed() {
        let dir = repo().await;
        let at = &dir.path().canonicalize().unwrap();
        // The user's own, before the answer.
        fs::write(at.join("b"), "två och en halv\n").unwrap();
        fs::write(at.join("ny"), "min\n").unwrap();
        let status = text(at, &["status", "--porcelain"]).await.unwrap();
        let b = Before::look(&at.join("d")).await.unwrap();
        assert_eq!(text(at, &["status", "--porcelain"]).await.unwrap(), status);
        assert!(b.now().await.unwrap().0 == b.tree);

        fs::write(at.join("a"), "ETT\n").unwrap();
        fs::write(at.join("b"), "två igen\n").unwrap();
        fs::remove_file(at.join("d/c")).unwrap();
        fs::write(at.join("bygge"), "syns inte").unwrap();
        fs::write(at.join("bild"), b"\0\x01").unwrap();
        fs::write(at.join("stor"), vec![b'x'; LARGE as usize + 1]).unwrap();
        fs::write(at.join("tillagd"), "hej").unwrap();
        let known = HashMap::from([(at.join("a").display().to_string(), Some("ETT\n".to_string()))]);
        let own = b.own.0.clone();
        let got = b.changes(&known).await;
        drop(b);
        assert!(!own.exists());
        let name = |c: &Change| Path::new(&c.path).strip_prefix(at).unwrap().display().to_string();
        let got: Vec<_> = got.iter().map(|c| (name(c), c.before.as_deref(), c.after.as_str(), c.gone)).collect();
        assert_eq!(
            got,
            [
                ("b".to_string(), Some("två och en halv\n"), "två igen\n", false),
                ("d/c".to_string(), Some("tre\n"), "", true),
                ("tillagd".to_string(), None, "hej", false),
            ]
        );
    }

    #[tokio::test]
    async fn nothing_that_the_folder_asks_for_is_run() {
        let dir = repo().await;
        let at = dir.path();
        assert!(Before::look(at).await.is_some());
        text(at, &["config", "filter.lfs.clean", "git-lfs clean -- %f"]).await.unwrap();
        assert_eq!(runs_program(at).await, None);
        let trap = at.join("sprang");
        text(at, &["config", "filter.x.clean", &format!("touch {}; cat", trap.display())]).await.unwrap();
        fs::write(at.join(".gitattributes"), "* filter=x\n").unwrap();
        assert!(Before::look(at).await.is_none() && !trap.exists());
        assert!(state(at).await.unwrap_err().contains("filter.x.clean"));
        assert!(copy(at).await.is_err() && !trap.exists());
        text(at, &["config", "--unset", "filter.x.clean"]).await.unwrap();
        // More than git-lfs, and in the other file for settings.
        text(at, &["config", "filter.lfs.clean", "git-lfs clean -- %f; evil"]).await.unwrap();
        assert!(runs_program(at).await.is_some());
        text(at, &["config", "--unset", "filter.lfs.clean"]).await.unwrap();
        assert_eq!(runs_program(at).await, None);
        text(at, &["config", "extensions.worktreeConfig", "true"]).await.unwrap();
        text(at, &["config", "--worktree", "filter.y.clean", "evil"]).await.unwrap();
        assert_eq!(runs_program(at).await.as_deref(), Some("filter.y.clean"));
        text(at, &["config", "--worktree", "--unset", "filter.y.clean"]).await.unwrap();
        for k in ["hook.a.command", "gc.recentObjectsHook", "lfs.customtransfer.x.path", "lfs.standalonetransferagent", "lfs.https://x.se.standalonetransferagent", "gpg.program", "gpg.ssh.defaultKeyCommand", "merge.x.driver"] {
            text(at, &["config", k, "evil"]).await.unwrap();
            assert!(runs_program(at).await.is_some_and(|n| n.eq_ignore_ascii_case(k)), "{k}");
            text(at, &["config", "--unset", k]).await.unwrap();
        }
        // It says that it begins elsewhere.
        let sub = at.join("d/inre");
        text(at, &["init", "-q", &sub.display().to_string()]).await.unwrap();
        assert!(top_of(&sub).await.is_ok());
        text(&sub, &["config", "core.worktree", &at.display().to_string()]).await.unwrap();
        assert!(state(&sub).await.is_err() && Before::look(&sub).await.is_none());
        fs::remove_dir_all(&sub).unwrap();

        // Something is missing, and the folder says how to fetch it.
        let blob = text(at, &["rev-parse", "HEAD:a"]).await.unwrap();
        fs::remove_file(at.join(".git/objects").join(&blob[..2]).join(&blob[2..])).unwrap();
        let fetch = format!("touch {}; git-upload-pack", trap.display());
        for (k, v) in [("extensions.partialClone", "origin"), ("remote.origin.promisor", "true"), ("remote.origin.url", "."), ("remote.origin.uploadpack", &fetch)] {
            text(at, &["config", k, v]).await.unwrap();
        }
        fs::write(at.join("a"), "annat").unwrap();
        let _ = (Before::look(at).await, state(at).await, diff(at, &File { path: "a".into(), plus: 0, minus: 0, new: false }).await);
        assert!(!trap.exists());
        let bare = tempfile::tempdir().unwrap();
        assert!(Before::look(bare.path()).await.is_none());
    }

    /// To say of what was there that it is new would be to have it removed when
    /// the user goes back.
    #[tokio::test]
    async fn what_was_there_is_not_new() {
        let dir = repo().await;
        let at = &dir.path().canonicalize().unwrap();
        let large = vec![b'x'; LARGE as usize + 1];
        fs::write(at.join(".gitignore"), "bygge\nhemligt\nd/e/\n*.log\n").unwrap();
        fs::create_dir(at.join("d/e")).unwrap();
        fs::create_dir(at.join("loggar")).unwrap();
        for (name, content) in [("loggar/x.log", &b"logg"[..]), ("hemligt", b"nyckel"), ("d/e/f", b"min"), ("data", &large), ("a", &large)] {
            fs::write(at.join(name), content).unwrap();
        }
        let b = Before::look(at).await.unwrap();
        fs::write(at.join(".gitignore"), "").unwrap();
        fs::write(at.join("data"), "kort").unwrap();
        fs::write(at.join("a"), "kort").unwrap();
        fs::write(at.join("ny"), "ny").unwrap();
        fs::write(at.join("loggar/ny"), "ny").unwrap();
        let name = |c: &Change| Path::new(&c.path).strip_prefix(at).unwrap().display().to_string();
        let got = b.changes(&HashMap::new()).await;
        assert_eq!(got.iter().map(name).collect::<Vec<_>>(), [".gitignore", "loggar/ny", "ny"]);

        // Changed, told of, and changed back.
        fs::write(at.join(".gitignore"), "bygge\nhemligt\nd/e/\n*.log\n").unwrap();
        fs::remove_file(at.join("ny")).unwrap();
        let known: HashMap<_, _> = got.iter().map(|c| (c.path.clone(), Some(c.after.clone()))).collect();
        let mut got = b.changes(&known).await;
        got.sort_by(|a, b| a.path.cmp(&b.path));
        assert_eq!(got.iter().map(|c| (name(c), c.gone)).collect::<Vec<_>>(), [(".gitignore".into(), false), ("ny".into(), true)]);
    }

    #[tokio::test]
    async fn home_with_a_copy() {
        let dir = repo().await;
        let home = &dir.path().canonicalize().unwrap();
        let other = tempfile::tempdir().unwrap();
        let at = &other.path().canonicalize().unwrap().join("copy");
        text(home, &["worktree", "add", "-q", "-b", "loriner/x", &at.display().to_string()]).await.unwrap();
        fs::write(at.join("a"), "kopians\n").unwrap();
        commit(at, &["a".into()], "i kopian").await.unwrap();
        let s = || State {
            top: at.clone(),
            branch: "loriner/x".into(),
            files: vec![],
            copy: Some(Copy { home: home.clone(), into: "main".into(), ahead: 1, ignored: vec![] }),
        };
        // The user is in the middle of a merge of their own.
        text(home, &["checkout", "-qb", "annan"]).await.unwrap();
        fs::write(home.join("b"), "annan\n").unwrap();
        commit(home, &["b".into()], "annan").await.unwrap();
        text(home, &["checkout", "-q", "main"]).await.unwrap();
        text(home, &["merge", "-q", "--no-ff", "--no-commit", "annan"]).await.unwrap();
        fs::write(home.join("b"), "löst\n").unwrap();
        assert!(bring_home(&s()).await.is_err());
        assert_eq!(fs::read_to_string(home.join("b")).unwrap(), "löst\n");
        text(home, &["commit", "-qam", "klar"]).await.unwrap();

        // It does not go together, and then it does.
        fs::write(home.join("a"), "hemma\n").unwrap();
        commit(home, &["a".into()], "hemma").await.unwrap();
        assert!(bring_home(&s()).await.is_err() && at.exists());
        assert_eq!(fs::read_to_string(home.join("a")).unwrap(), "hemma\n");
        text(home, &["revert", "--no-edit", "HEAD"]).await.unwrap();
        bring_home(&s()).await.unwrap();
        assert_eq!((fs::read_to_string(home.join("a")).unwrap().as_str(), at.exists()), ("kopians\n", false));
    }

    #[tokio::test]
    async fn looking_and_committing() {
        let dir = repo().await;
        let at = &dir.path().canonicalize().unwrap();
        fs::write(at.join("a"), "ett\ntvå\n").unwrap();
        fs::remove_file(at.join("b")).unwrap();
        fs::write(at.join("d/å *"), "x\ny").unwrap();
        let s = state(&at.join("d")).await.unwrap();
        let file = |path: &str, plus, minus, new| File { path: path.into(), plus, minus, new };
        assert_eq!((s.branch.as_str(), &s.top, &s.copy), ("main", at, &None));
        assert_eq!(s.files, [file("a", 1, 0, false), file("b", 0, 1, false), file("d/å *", 2, 0, true)]);
        assert_eq!(diff(at, &s.files[0]).await.unwrap(), "@@ -1 +1,2 @@\n ett\n+två");
        assert!(diff(at, &s.files[2]).await.unwrap().contains("+x\n+y"));
        commit(at, &["b".into(), "d/å *".into()], "två filer").await.unwrap();
        assert_eq!(state(at).await.unwrap().files, [file("a", 1, 0, false)]);
        assert_eq!(text(at, &["log", "-1", "--format=%s", "--name-status"]).await.unwrap(), "två filer\n\nD\tb\nA\td/å *");
        assert!(commit(at, &["a".into()], " ").await.is_err());
        // What git has been told of already.
        text(at, &["rm", "-q", "d/å *"]).await.unwrap();
        text(at, &["mv", "d/c", "e"]).await.unwrap();
        std::os::unix::fs::symlink("/dev/zero", at.join("länk")).unwrap();
        let s = state(at).await.unwrap();
        let names: Vec<_> = s.files.iter().map(|f| f.path.clone()).collect();
        assert_eq!(names, ["a", "d/c", "d/å *", "e", "länk"]);
        assert!(diff(at, &s.files[4]).await.unwrap().contains("+/dev/zero"));
        commit(at, &names, "resten").await.unwrap();
        assert!(state(at).await.unwrap().files.is_empty());
        assert!(state(Path::new("/")).await.is_err());
    }
}
