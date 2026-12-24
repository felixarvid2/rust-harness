//! Whole conversations with a pretend model (tools/fake_llm.py), in each of
//! the four protocols.

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Child, Command, Stdio},
    time::Duration,
};

use loriner_core::{
    config::Config,
    engine::{self, Choice, Secret, Source},
    event::{self, Command as Do, Event},
    models,
    permission::Mode,
    providers::{Provider, Wire},
    session::Session,
    transcript::{Entry, State},
    wire::Effort,
};

struct Fake {
    child: Child,
    port: u16,
    log: tempfile::TempDir,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn fake() -> Fake {
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fake_llm.py");
    let log = tempfile::tempdir().unwrap();
    let mut child = Command::new("python3")
        .arg(script)
        .args(["0", "-d"])
        .arg(log.path().join("log.jsonl"))
        .stdout(Stdio::piped())
        .spawn()
        .expect("python3");
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut line).unwrap();
    Fake { child, port: line.trim().parse().expect("a port"), log }
}

impl Fake {
    fn source(&self, wire: Wire) -> Source {
        let provider = Provider {
            id: "fake".into(),
            name: "Fake".into(),
            wire,
            base: format!("http://127.0.0.1:{}/{}", self.port, if wire == Wire::Gemini { "v1beta" } else { "v1" }),
            env: vec![],
            key_page: None,
            local: true,
            custom: true,
        };
        Source { provider, key: Some(Secret("k".into())), model: models::guess("fake", "fake-large") }
    }

    /// What was sent, request by request.
    fn requests(&self) -> Vec<serde_json::Value> {
        let text = std::fs::read_to_string(self.log.path().join("log.jsonl")).unwrap_or_default();
        text.lines().map(|l| serde_json::from_str(l).unwrap()).collect()
    }
}

/// Runs one question to its end, with the same answer to all of its own.
async fn turn(s: &mut Session, h: &Talk, text: &str, source: Source, answer: event::Choice) -> usize {
    let p = s.ask(text.into(), vec![], Some(source), &Config::default()).unwrap();
    h.0.send(Do::Prompt(Box::new(p)));
    let mut asked = 0;
    let mut rx = h.1.lock().await;
    loop {
        let e = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("in time").expect("an event");
        if let Event::Ask(a) = &e {
            asked += 1;
            h.0.send(Do::Answer { id: a.id.clone(), choice: answer });
        }
        s.apply(&e).unwrap();
        if matches!(e, Event::Done | Event::Failed(_) | Event::Stopped) {
            return asked;
        }
    }
}

struct Talk(engine::Handle, tokio::sync::Mutex<tokio::sync::mpsc::UnboundedReceiver<Event>>);

fn talk() -> Talk {
    let (h, rx) = engine::spawn("own");
    Talk(h, tokio::sync::Mutex::new(rx))
}

fn session(dir: &Path, mode: Mode) -> Session {
    Session::new(dir.to_path_buf(), Choice { effort: Effort::High, ..Choice::new("fake", "fake-large") }, mode)
}

/// Everything of the user's goes to a folder of its own.
fn home() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        let dir = tempfile::tempdir().unwrap().keep();
        // SAFETY: before anything else in this program looks at them.
        unsafe {
            std::env::set_var("HOME", &dir);
            for k in ["XDG_DATA_HOME", "XDG_CONFIG_HOME", "XDG_CACHE_HOME"] {
                std::env::remove_var(k);
            }
        }
    });
}

async fn whole(wire: Wire) {
    home();
    let fake = fake();
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path(), Mode::Ask);
    let t = talk();
    let list = models::fetch(&fake.source(wire).provider, Some("k")).await.unwrap();
    assert!(list.iter().any(|m| m.id == "fake-large"), "{list:?}");

    // A tool, with a question, and the answer after it.
    assert_eq!(turn(&mut s, &t, "run: echo hej > a.txt; cat a.txt", fake.source(wire), event::Choice::Once).await, 1);
    let e = &s.transcript.entries;
    assert!(
        e.iter().any(|e| matches!(e, Entry::Tool { state: State::Ok, output, .. } if output == "hej\n")),
        "{wire:?}: {e:#?}"
    );
    assert!(e.iter().any(|e| matches!(e, Entry::Text(t) if t.contains("Klart"))), "{e:#?}");
    assert!(matches!(e.last(), Some(Entry::End { usage, .. }) if usage.input > 0 && usage.output > 0), "{e:#?}");

    // Again, but the user says no: the file stays as it is.
    assert_eq!(turn(&mut s, &t, "write: a.txt", fake.source(wire), event::Choice::Deny).await, 0, "not read, so not asked");
    assert_eq!(turn(&mut s, &t, "write: b.txt", fake.source(wire), event::Choice::Deny).await, 1);
    assert!(!dir.path().join("b.txt").exists());
    s.meta.mode = Mode::Edits;
    assert_eq!(turn(&mut s, &t, "write: b.txt", fake.source(wire), event::Choice::Deny).await, 0);
    assert!(dir.path().join("b.txt").exists());
    assert_eq!(s.changed_files().len(), 1);

    // Each request is the one before it with something added at the end.
    let all = fake.requests();
    let key = match wire {
        Wire::Gemini => "contents",
        Wire::Responses => "input",
        _ => "messages",
    };
    let list = |v: &serde_json::Value| -> Vec<String> {
        let clean = |m: &serde_json::Value| {
            let mut m = m.clone();
            for c in m["content"].as_array_mut().into_iter().flatten() {
                c.as_object_mut().map(|o| o.remove("cache_control"));
            }
            m.to_string()
        };
        v["body"][key].as_array().into_iter().flatten().map(clean).collect()
    };
    let asked: Vec<Vec<String>> = all.iter().map(list).filter(|l| !l.is_empty()).collect();
    assert_eq!(asked.len(), 8);
    for w in asked.windows(2) {
        assert_eq!(w[0][..], w[1][..w[0].len()], "{wire:?}");
    }
    loriner_core::session::delete(&s.meta.id).unwrap();
}

#[tokio::test]
async fn chat() {
    whole(Wire::Chat).await;
}

#[tokio::test]
async fn responses() {
    whole(Wire::Responses).await;
}

#[tokio::test]
async fn anthropic() {
    whole(Wire::Anthropic).await;
}

#[tokio::test]
async fn gemini() {
    whole(Wire::Gemini).await;
}

#[tokio::test]
async fn stopped_and_gone_on_with() {
    home();
    let fake = fake();
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path(), Mode::Auto);
    let t = talk();
    let source = || fake.source(Wire::Anthropic);
    let p = s.ask("run: echo börjar; sleep 20".into(), vec![], Some(source()), &Config::default()).unwrap();
    t.0.send(Do::Prompt(Box::new(p)));
    let began = std::time::Instant::now();
    let mut rx = t.1.lock().await;
    loop {
        let e = rx.recv().await.unwrap();
        s.apply(&e).unwrap();
        match e {
            Event::ToolOutput { .. } => t.0.send(Do::Cancel),
            Event::Stopped => break,
            _ => {}
        }
    }
    drop(rx);
    assert!(began.elapsed() < Duration::from_secs(10));
    assert!(s.transcript.entries.iter().any(|e| matches!(e, Entry::Tool { state: State::Stopped, .. })));
    // The call that was stopped has an answer when the conversation goes on,
    // and so it does after having been read from disk again.
    let mut s = Session::load(&s.meta.id).unwrap();
    turn(&mut s, &t, "hej", source(), event::Choice::Deny).await;
    let last = fake.requests().pop().unwrap();
    let text = last["body"]["messages"].to_string();
    assert!(text.contains("tool_use_id") && text.contains("Stopped by the user"), "{text}");
    assert!(matches!(s.transcript.entries.last(), Some(Entry::End { stopped: false, .. })));
    assert!(!s.transcript.entries.iter().any(|e| matches!(e, Entry::Error(_))), "{:?}", s.transcript.entries);

    // And summed up.
    let p = s.sum_up(Some(source()), &Config::default());
    t.0.send(Do::Compact(Box::new(p)));
    let mut rx = t.1.lock().await;
    let mut summed = false;
    loop {
        let e = rx.recv().await.unwrap();
        s.apply(&e).unwrap();
        match e {
            Event::Compacted(m) => summed = m.len() == 1,
            Event::Done => break,
            Event::Failed(e) => panic!("{e}"),
            _ => {}
        }
    }
    assert!(summed);
}

#[tokio::test]
async fn the_last_word_is_the_models() {
    home();
    let fake = fake();
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path(), Mode::Auto);
    // A change that was never tried, and a file that was asked for and is not there.
    turn(&mut s, &talk(), "Write x.txt too.\nwrite: a.py", fake.source(Wire::Chat), event::Choice::Deny).await;
    assert!(dir.path().join("a.py").exists() && !dir.path().join("x.txt").exists());
    assert_eq!(fake.requests().iter().filter(|r| r["body"].get("messages").is_some()).count(), 2);
}

#[tokio::test]
async fn a_provider_out_of_order() {
    home();
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path(), Mode::Ask);
    let fake = fake();
    let mut source = fake.source(Wire::Chat);
    source.provider.base = format!("http://127.0.0.1:{}/nowhere", fake.port);
    turn(&mut s, &talk(), "hej", source, event::Choice::Deny).await;
    let e = &s.transcript.entries;
    assert!(e.iter().any(|e| matches!(e, Entry::Error(t) if t.contains("404"))), "{e:?}");
}

fn sh(at: &Path, command: &str) {
    let ok = Command::new("bash").args(["-ec", command]).current_dir(at).status().unwrap().success();
    assert!(ok, "{command}");
}

const REPO: &str = "git init -q -b main; git config user.name x; git config user.email x@example.com; echo ett > a; git add a; git commit -qm a";

#[tokio::test]
async fn what_is_written_meanwhile_is_heard() {
    home();
    let fake = fake();
    let dir = tempfile::tempdir().unwrap();
    let mut s = session(dir.path(), Mode::Auto);
    let t = talk();
    let p = s.ask("run: sleep 0.5".into(), vec![], Some(fake.source(Wire::Anthropic)), &Config::default()).unwrap();
    t.0.send(Do::Prompt(Box::new(p)));
    let mut rx = t.1.lock().await;
    let mut heard = None;
    loop {
        let e = tokio::time::timeout(Duration::from_secs(20), rx.recv()).await.expect("in time").unwrap();
        s.apply(&e).unwrap();
        match e {
            Event::ToolStart(_) => {
                t.0.send(Do::Steer(Some("fel".into())));
                t.0.send(Do::Steer(Some("say: också det här".into())));
            }
            Event::Heard(text) => heard = Some(text),
            Event::Done => break,
            _ => {}
        }
    }
    assert_eq!(heard.as_deref(), Some("say: också det här"));
    let last = fake.requests().pop().unwrap()["body"]["messages"].as_array().unwrap().last().unwrap().clone();
    let kinds: Vec<&str> = last["content"].as_array().unwrap().iter().map(|c| c["type"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["tool_result", "text"]);
    let users = s.transcript.entries.iter().filter(|e| matches!(e, Entry::User { .. })).count();
    assert_eq!(users, 2);
    // Back to what was said in the middle: the call before it still has its answer.
    let at = s.transcript.entries.iter().rposition(|e| matches!(e, Entry::User { .. })).unwrap();
    s.back(at, true).unwrap();
    drop(rx);
    turn(&mut s, &t, "hej", fake.source(Wire::Anthropic), event::Choice::Deny).await;
    let text = fake.requests().pop().unwrap()["body"]["messages"].to_string();
    assert!(text.contains("tool_result") && !text.contains("också"), "{text}");
}

#[tokio::test]
async fn what_a_command_does_can_be_undone() {
    home();
    let fake = fake();
    let dir = tempfile::tempdir().unwrap();
    sh(dir.path(), REPO);
    let at = dir.path().canonicalize().unwrap();
    let mut s = session(&at, Mode::Auto);
    let t = talk();
    turn(&mut s, &t, "write: b", fake.source(Wire::Chat), event::Choice::Deny).await;
    turn(&mut s, &t, "run: echo två >> a; echo mer >> b; echo ny > c", fake.source(Wire::Chat), event::Choice::Deny).await;
    let files: Vec<String> = s.changed_files().iter().map(|f| f.path.rsplit('/').next().unwrap().to_string()).collect();
    assert_eq!(files, ["b", "a", "c"]);
    let read = |n: &str| std::fs::read_to_string(at.join(n)).ok();
    let second = s.transcript.entries.iter().rposition(|e| matches!(e, Entry::User { .. })).unwrap();
    assert_eq!(s.back(second, true).unwrap(), Vec::<String>::new());
    assert_eq!((read("a").as_deref(), read("b").as_deref(), read("c")), (Some("ett\n"), Some("rad ett\nrad två\nrad tre\n"), None));
    assert_eq!(s.back(0, true).unwrap(), Vec::<String>::new());
    assert_eq!(read("b"), None);
}

#[tokio::test]
async fn a_working_copy_of_its_own() {
    home();
    let dir = tempfile::tempdir().unwrap();
    sh(dir.path(), REPO);
    let at = dir.path().canonicalize().unwrap();
    use loriner_core::git;
    let copy = git::copy(&at).await.unwrap();
    assert!(git::is_copy(&copy) && copy.join("a").exists());
    std::fs::write(copy.join("a"), "två\n").unwrap();
    let s = git::state(&copy).await.unwrap();
    assert_eq!((s.files.len(), s.copy.as_ref().unwrap().home.as_path(), s.copy.as_ref().unwrap().into.as_str()), (1, at.as_path(), "main"));
    assert!(git::bring_home(&s).await.is_err() && git::drop_copy(&s).await.is_err());
    git::commit(&s.top, &["a".into()], "två").await.unwrap();
    // The original has changed in the same place meanwhile.
    sh(&at, "echo tre > a; git commit -qam tre");
    let s = git::state(&copy).await.unwrap();
    assert_eq!(s.copy.as_ref().unwrap().ahead, 1);
    git::bring_home(&s).await.unwrap_err();
    assert!(git::state(&at).await.unwrap().files.is_empty() && copy.exists());
    sh(&at, "git reset -q --hard HEAD~1");
    git::bring_home(&git::state(&copy).await.unwrap()).await.unwrap();
    assert_eq!(std::fs::read_to_string(at.join("a")).unwrap(), "två\n");
    assert!(!copy.exists());
}
