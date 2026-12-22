//! A standing agent from the first waking to the pause after too many
//! failures, with a pretend model. All in one test: the folders come from the
//! environment, which belongs to the whole program.

use std::{
    io::{BufRead, BufReader},
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::Duration,
};

use loriner_core::{
    bots::{
        Bot, Home,
        work::{self, Note, Said},
    },
    engine::Choice,
    event,
    permission::{Mode, Rule},
    session::{self, How, Meta, Session},
    transcript::Entry,
};

struct Stop(std::process::Child);

impl Drop for Stop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

async fn until<T>(what: &str, f: impl Fn() -> Option<T>) -> T {
    for _ in 0..200 {
        if let Some(t) = f() {
            return t;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("never happened: {what}");
}

/// The latest run, when there are so many and it is over.
fn run(n: usize) -> Option<Meta> {
    let all: Vec<Meta> = session::list().into_iter().filter(|m| m.agent.is_some()).collect();
    let working = all.iter().any(|m| m.run.as_ref().unwrap().how == How::Working);
    (all.len() == n && !working).then(|| all.into_iter().max_by_key(|m| m.id.clone()).unwrap())
}

#[test]
fn a_life() {
    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("log.jsonl");
    let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/fake_llm.py");
    let mut child = Command::new("python3").arg(script).args(["0", "-d"]).arg(&log).stdout(Stdio::piped()).spawn().expect("python3");
    let mut port = String::new();
    BufReader::new(child.stdout.take().unwrap()).read_line(&mut port).unwrap();
    let _stop = Stop(child);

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
    tokio::runtime::Runtime::new().unwrap().block_on(live(&log));
}

async fn live(log: &Path) {
    let home = Home::default();
    let notes: Arc<Mutex<Vec<Note>>> = Arc::default();
    let heard = notes.clone();
    let bot = Bot { name: "Ada".into(), instructions: "Vattna blommorna".into(), mode: Mode::Ask, ..Bot::default() };
    home.create(bot).unwrap();
    tokio::spawn(work::keep_going(home.clone(), Arc::new(move |n| heard.lock().unwrap().push(n))));
    let count = || notes.lock().unwrap().len();
    let last = || notes.lock().unwrap().last().cloned().unwrap().what;

    // It uses its own tools without asking, and is told who it is and why.
    home.tell("ada", "Minns", "call: remember {\"text\": \"gillar te\"}").unwrap();
    let m = until("the first run", || run(1)).await;
    let r = m.run.clone().unwrap();
    assert_eq!((r.how, r.news, m.title.as_str(), r.gist.as_str()), (How::Done, true, "Minns", "Klart: verktyget har körts."));
    assert_eq!(home.memory("ada"), "- gillar te");
    until("a note", || (count() == 1).then_some(())).await;
    assert_eq!(last(), Said::Done("Klart: verktyget har körts.".into()));
    assert_eq!(home.state("ada").runs, 1);
    let sent = std::fs::read_to_string(log).unwrap();
    assert!(sent.contains("You are Ada") && sent.contains("Vattna blommorna") && sent.contains("The user wants this done now"));
    // The user sees the task alone.
    let s = Session::load(&m.id).unwrap();
    assert_eq!(s.transcript.entries[0], Entry::User { text: "call: remember {\"text\": \"gillar te\"}".into(), images: 0 });

    // Nothing to say is not said.
    home.tell("ada", "Tyst", "say: [SILENT]").unwrap();
    assert_eq!(until("a silent run", || run(2)).await.run.unwrap().how, How::Quiet);
    assert_eq!(count(), 1);
    assert!(std::fs::read_to_string(log).unwrap().contains("Minns: Klart"));

    // It asks, waits, and what is always allowed is allowed the next time too.
    home.tell("ada", "Kör", "run: git init sak").unwrap();
    let ask = until("a question", || home.asks("ada").pop()).await;
    assert_eq!((ask.detail.as_str(), ask.always.clone()), ("git init sak", Some(Rule::Command("git init".into()))));
    let place = home.folder("ada").join("files");
    assert!(!place.join("sak").exists());
    home.answer("ada", &ask.id, event::Choice::Always).unwrap();
    until("the command", || run(3)).await;
    assert!(place.join("sak/.git").exists());
    assert_eq!(home.load("ada").unwrap().allow, [Rule::Command("git init".into())]);
    assert!(home.asks("ada").is_empty());
    until("notes of it", || (count() == 4).then_some(())).await;
    home.tell("ada", "Kör", "run: git init annan").unwrap();
    until("the second command", || run(4)).await;
    assert!(place.join("annan/.git").exists());

    // The user can stop it.
    home.tell("ada", "Långsam", "run: sleep 60").unwrap();
    until("a question", || home.asks("ada").pop()).await;
    home.stop("ada").unwrap();
    let r = until("the stop", || run(5)).await.run.unwrap();
    assert_eq!((r.how, r.gist.as_str()), (How::Failed, "was stopped by you"));
    assert_eq!((home.state("ada").fails, r.news), (0, false));
    assert!(home.asks("ada").is_empty());

    // Three failures in a row, and it rests. The stop was not one of them.
    let mut bot = home.load("ada").unwrap();
    bot.choice = Some(Choice::new("borta", "x"));
    home.save(&bot).unwrap();
    for n in 6..9 {
        assert!(!home.load("ada").unwrap().paused);
        home.tell("ada", "Trasig", "say: hej").unwrap();
        until("a failure", || run(n)).await;
    }
    until("the pause", || home.load("ada").unwrap().paused.then_some(())).await;
    until("the last note", || matches!(last(), Said::Failed(t) if t.contains("paused")).then_some(())).await;

    home.delete("ada").unwrap();
    assert!(session::list().is_empty());
}
