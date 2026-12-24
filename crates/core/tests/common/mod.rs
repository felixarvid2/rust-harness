//! A pretend model and empty folders. They come from the environment, which
//! belongs to the whole program, so each file of tests has one test.
#![allow(dead_code)] // Not all of them use all of it.

use std::{
    io::{BufRead, BufReader},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::Duration,
};

pub struct Here {
    /// Every request to the model.
    pub log: PathBuf,
    _dir: tempfile::TempDir,
    _stop: Stop,
}

struct Stop(std::process::Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub async fn until<T>(what: &str, f: impl Fn() -> Option<T>) -> T {
    for _ in 0..200 {
        if let Some(t) = f() {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never happened: {what}");
}

pub fn start() -> Here {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fake_llm.py");
    let mut child = Command::new("python3").arg(script).args(["0", "-d"]).arg(&log).stdout(Stdio::piped()).spawn().expect("python3");
    let mut port = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut port).unwrap();
    let stop = Stop(child);

    let config = dir.path().join("config/loriner");
    std::fs::create_dir_all(&config).unwrap();
    let text = format!(
        "[choice]\nengine = \"fake\"\nmodel = \"fake-large\"\n[provider.fake]\nname = \"Fake\"\nbase = \"http://127.0.0.1:{}/v1\"\n",
        port.trim()
    );
    std::fs::write(config.join("config.toml"), text).unwrap();
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("XDG_CONFIG_HOME", dir.path().join("config"));
        std::env::set_var("XDG_DATA_HOME", dir.path().join("data"));
        std::env::set_var("XDG_CACHE_HOME", dir.path().join("cache"));
    }
    Here { log, _dir: dir, _stop: stop }
}
