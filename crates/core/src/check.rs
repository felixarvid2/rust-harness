//! A look at a file that a model has just written: can it be read at all by
//! what it was written for? A missing bracket is found at once here, and not
//! several rounds later in the middle of a long error.

use std::{ffi::OsStr, path::Path, process::Stdio, time::Duration};

use tokio::{io::AsyncWriteExt, process::Command};

const PATIENCE: Duration = Duration::from_secs(3);

/// What is wrong with it. None: nothing, or there is no way to tell.
pub async fn trouble(path: &Path, content: &str) -> Option<String> {
    let why = match path.extension().and_then(OsStr::to_str)? {
        "json" => json(content),
        "toml" => toml::from_str::<toml::Table>(content).err().map(|e| e.to_string()),
        // Only read, never run.
        "py" => {
            let code = "import ast,sys\ntry: ast.parse(sys.stdin.buffer.read())\nexcept SyntaxError as e: sys.exit(f'line {e.lineno}: {e.msg}\\n{(e.text or str()).rstrip()}')";
            ask("python3", &["-I", "-W", "ignore", "-c", code], content).await
        }
        "sh" | "bash" => ask("bash", &["--norc", "-n"], content).await,
        "go" => ask("gofmt", &["-e"], content).await,
        "mjs" | "cjs" => {
            let kind = if path.extension().is_some_and(|e| e == "mjs") { "--input-type=module" } else { "--input-type=commonjs" };
            ask("node", &["--check", kind, "-"], content).await.map(|w| node(&w))
        }
        _ => None,
    }?;
    let why: String = why.trim().chars().take(500).collect();
    (!why.is_empty()).then_some(why)
}

fn json(content: &str) -> Option<String> {
    // Some programs allow remarks in theirs.
    if content.contains("//") || content.contains("/*") {
        return None;
    }
    serde_json::from_str::<serde::de::IgnoredAny>(content).err().map(|e| e.to_string())
}

/// Without where in node the error was found.
fn node(why: &str) -> String {
    why.lines().take_while(|l| !l.starts_with("    at ")).collect::<Vec<_>>().join("\n")
}

/// What the program says if it does not like it. None if there is none such.
async fn ask(program: &str, args: &[&str], content: &str) -> Option<String> {
    let mut child = Command::new(program)
        .args(args)
        .current_dir("/")
        .env_remove("NODE_OPTIONS")
        .env_remove("BASH_ENV")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .ok()?;
    let mut to = child.stdin.take()?;
    let done = async {
        let write = async {
            let _ = to.write_all(content.as_bytes()).await;
            drop(to);
        };
        tokio::join!(write, child.wait_with_output()).1
    };
    let done = tokio::time::timeout(PATIENCE, done).await.ok()?.ok()?;
    (!done.status.success()).then(|| String::from_utf8_lossy(&done.stderr).replace("<standard input>", ""))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn finds_what_cannot_be_read() {
        let is = async |name: &str, content: &str| trouble(Path::new(name), content).await;
        assert!(is("a.json", "{\"a\": 1,}").await.unwrap().contains("line 1"));
        assert_eq!(is("a.json", "{\"a\": 1} // one").await, None);
        assert!(is("a.toml", "a = ").await.is_some());
        assert_eq!(is("a.toml", "a = 1").await, None);
        assert!(is("a.sh", "if true; then\n").await.is_some());
        assert_eq!(is("a.sh", "exit 3").await, None);
        assert_eq!(is("a.txt", "if (").await, None);
        if std::process::Command::new("python3").arg("--version").output().is_ok() {
            assert!(is("a.py", "x = 1\ny = 'a\n").await.unwrap().starts_with("line 2: "));
            assert_eq!(is("a.py", "raise SystemExit(1)").await, None);
        }
    }
}
