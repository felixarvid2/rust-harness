//! How fast the engine is where it could be slow: many conversations, a very
//! long one, a large tree of files, a fast model. Nothing leaves the computer.
//!
//!   cargo run --release -p loriner-core --example speed [-- PART OF A NAME]
//!   … speed --home DIR     fills DIR with conversations to open the window with

use std::{
    fs,
    future::Future,
    hint::black_box,
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    time::{Duration, Instant},
};

use loriner_core::{
    config::Config,
    engine::{self, Choice, Secret, Source},
    event::{Change, Command, Event, Kind, Tool},
    models,
    permission::Mode,
    providers::{Provider, Wire},
    session::{self, Session},
    tools::{self, Action, Seen},
    wire::{self, Msg, Part, Request, Role},
};
use serde_json::{Value, json};

struct Bench {
    only: Option<String>,
    rt: tokio::runtime::Runtime,
}

impl Bench {
    /// The middle one of several times.
    fn time<T, F: Future<Output = T>>(&self, name: &str, mut f: impl FnMut() -> F) {
        if self.only.as_ref().is_some_and(|o| !name.contains(o.as_str())) {
            return;
        }
        let all = Instant::now();
        let mut took: Vec<Duration> = Vec::new();
        while took.len() < 3 || (took.len() < 200 && all.elapsed() < Duration::from_millis(1500)) {
            let t = Instant::now();
            black_box(self.rt.block_on(f()));
            took.push(t.elapsed());
        }
        took.sort();
        println!("{:>12.3} ms  {name}", took[took.len() / 2].as_secs_f64() * 1e3);
    }
}

fn line(i: usize) -> String {
    format!("    let value_{i} = compute(row[{i}], \"name {}\", {}); // step {i}\n", i % 97, i * 31 % 1009)
}

fn code(lines: usize) -> String {
    (0..lines).map(line).collect()
}

/// A conversation as it looks after days of work.
fn long_talk(dir: &Path, turns: usize) -> String {
    let c = Config::default();
    let mut s = Session::new(dir.into(), Choice::new("deepseek", "m"), Mode::Auto);
    let file = code(900);
    for t in 0..turns {
        s.ask(format!("Question {t}: change step {t}"), vec![], None, &c).unwrap();
        let mut e = vec![Event::History(vec![Msg::user(format!("Question {t}"))]), Event::Thinking("I should look at the file first. ".repeat(20))];
        for k in 0..6 {
            let id = format!("{t}-{k}");
            let tool = Tool { id: id.clone(), name: "read".into(), kind: Kind::Read, title: "src/main.rs".into() };
            e.push(Event::ToolStart(tool));
            e.push(Event::ToolEnd { id: id.clone(), ok: true, output: code(200), diff: None });
            let call = Part::Call { id: id.clone(), name: "read".into(), args: json!({"path": "src/main.rs"}), signature: None };
            let result = Part::Result { id, name: "read".into(), text: code(200), failed: false };
            e.push(Event::History(vec![Msg { role: Role::Assistant, parts: vec![call], from: Some("deepseek".into()) },
                Msg { role: Role::User, parts: vec![result], from: None }]));
        }
        e.push(Event::Changed(Change { path: format!("{}/f{}.rs", dir.display(), t % 9), before: Some(file.clone()), after: file.replacen("step 7", "step x", 1), gone: false }));
        e.push(Event::Text(format!("# Done\n\nI changed **step {t}**:\n\n```rust\n{}```\n\n- one\n- two\n", code(12))));
        e.push(Event::Done);
        for e in e {
            s.apply(&e).unwrap();
        }
    }
    s.meta.id
}

fn tree(dir: &Path) {
    for a in 0..40 {
        for b in 0..25 {
            let d = dir.join(format!("crate{a}/src/part{b}"));
            fs::create_dir_all(&d).unwrap();
            for f in 0..12 {
                let mut text = code(60 + f * 25);
                if (a, b, f) == (17, 3, 5) {
                    text.push_str("fn needle_in_the_hay() {}\n");
                }
                fs::write(d.join(format!("file{f}.rs")), text).unwrap();
            }
        }
    }
    fs::write(dir.join(".gitignore"), "target\n").unwrap();
}

/// Answers every request with the same stream of events.
fn server(answer: String) -> u16 {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let (mut c, answer) = (c.unwrap(), answer.clone());
            c.set_nodelay(true).unwrap();
            std::thread::spawn(move || {
                let (mut got, mut buf) = (Vec::new(), vec![0u8; 1 << 20]);
                loop {
                    let n = c.read(&mut buf).unwrap_or(0);
                    if n == 0 {
                        return;
                    }
                    got.extend_from_slice(&buf[..n]);
                    let Some(at) = got.windows(4).position(|w| w == b"\r\n\r\n") else { continue };
                    let head = String::from_utf8_lossy(&got[..at]).to_lowercase();
                    let size: usize = head.lines().find_map(|l| l.strip_prefix("content-length: ")?.parse().ok()).unwrap_or(0);
                    if got.len() < at + 4 + size {
                        continue;
                    }
                    got.clear();
                    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: text/event-stream\r\ncontent-length: {}\r\n\r\n", answer.len());
                    if c.write_all(head.as_bytes()).and_then(|()| c.write_all(answer.as_bytes())).is_err() {
                        return;
                    }
                }
            });
        }
    });
    port
}

fn events(words: usize) -> String {
    let mut out = String::new();
    let mut say = |v: Value| out.push_str(&format!("data: {v}\n\n"));
    for i in 0..words {
        say(json!({"id": "x", "object": "chat.completion.chunk", "model": "m", "choices": [{"index": 0, "delta": {"content": format!("word{i} ")}}]}));
    }
    say(json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}], "usage": {"prompt_tokens": 10, "completion_tokens": words}}));
    out + "data: [DONE]\n\n"
}

fn source(port: u16) -> Source {
    let provider = Provider { id: "here".into(), name: "Here".into(), wire: Wire::Chat, base: format!("http://127.0.0.1:{port}/v1"),
        env: vec![], key_page: None, local: true, custom: true };
    Source { provider, key: Some(Secret("k".into())), model: models::guess("here", "m") }
}

/// A home with many conversations and one that has gone on for days.
fn home(dir: &Path) {
    let work = dir.join("work");
    fs::create_dir_all(&work).unwrap();
    // SAFETY: nothing else runs yet.
    unsafe { std::env::set_var("XDG_DATA_HOME", dir.join(".local/share")) };
    let long = long_talk(&work, 60);
    let meta = fs::read_to_string(session::folder().join(format!("{long}.json"))).unwrap();
    for i in 0..1500 {
        let text = meta.replace(&long, &format!("s{i}")).replace("Question 0", &format!("Conversation {i}"));
        fs::write(session::folder().join(format!("s{i}.json")), text).unwrap();
    }
    println!("{long}");
}

fn main() {
    let mut args = std::env::args().skip(1);
    if let (Some("--home"), Some(dir)) = (args.next().as_deref(), args.next()) {
        return home(Path::new(&dir));
    }
    let top = tempfile::tempdir().unwrap();
    let work = top.path().join("work");
    fs::create_dir_all(&work).unwrap();
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("XDG_DATA_HOME", top.path());
        std::env::set_var("XDG_CONFIG_HOME", top.path());
    }
    let b = Bench { only: std::env::args().nth(1), rt: tokio::runtime::Runtime::new().unwrap() };
    let c = Config::default();

    // conversations
    let long = long_talk(&work, 300);
    let size = fs::metadata(session::folder().join(format!("{long}.jsonl"))).unwrap().len() >> 20;
    let meta = fs::read_to_string(session::folder().join(format!("{long}.json"))).unwrap();
    for i in 0..2000 {
        fs::write(session::folder().join(format!("s{i}.json")), meta.replace(&long, &format!("s{i}"))).unwrap();
    }
    b.time("session: list 2000 conversations", || async { session::list().len() });
    b.time(&format!("session: open one of {size} MB (300 questions)"), || async { Session::load(&long).unwrap().changes.len() });
    let mut s = Session::load(&long).unwrap();
    b.time("session: the changed files of the long one", || async { s.changed_files().len() });
    b.time("session: ask in the long one", || {
        let p = s.ask("more".into(), vec![], Some(source(1)), &c).unwrap();
        s.apply(&Event::Done).unwrap();
        async move { p.history.len() }
    });
    s.ask("x".into(), vec![], None, &c).unwrap();
    b.time("session: 10 000 pieces of text", || {
        for _ in 0..10_000 {
            s.apply(&Event::Text("word ".into())).unwrap();
        }
        async {}
    });

    // the wire
    let port = server(events(20_000));
    let src = source(port);
    let msgs = [Msg::user("hi")];
    let ask = |msgs: &[Msg], port: u16| {
        let (src, msgs) = (source(port), msgs.to_vec());
        async move {
            let r = Request { provider: &src.provider, key: Some("k"), model: "m", system: "s", msgs: &msgs, tools: &tools::specs(), effort: Default::default(), output: None };
            wire::ask(&r, &mut |_| {}).await.unwrap().usage.output
        }
    };
    b.time("wire: read an answer of 20 000 pieces", || ask(&msgs, port));
    let short = server(events(1));
    let p = s.ask("x".into(), vec![], Some(src.clone()), &c).unwrap();
    b.time("wire: send the long conversation", || ask(&p.history, short));
    b.time("wire: send a short conversation", || ask(&msgs, short));
    b.time("engine: a whole turn, all but the model", || {
        let (handle, mut events) = { let _in = b.rt.enter(); engine::spawn("own") };
        let mut s = Session::new(work.clone(), Choice::new("here", "m"), Mode::Auto);
        let p = s.ask("hi".into(), vec![], Some(source(short)), &c).unwrap();
        async move {
            handle.send(Command::Prompt(Box::new(p)));
            while !matches!(events.recv().await, Some(Event::Done) | None) {}
        }
    });

    // tools
    let hay = top.path().join("hay");
    tree(&hay);
    let run = |name: &'static str, args: Value, cwd: &Path| {
        let cwd = cwd.to_path_buf();
        async move {
            let r = Action::parse(name, &args, &cwd).unwrap().run(&cwd, &Seen::default(), &|_| {}).await;
            assert!(!r.failed, "{}", r.text);
            r.text.len()
        }
    };
    b.time("tools: grep, one hit in 12 000 files", || run("grep", json!({"pattern": "needle_in_the_\\w+"}), &hay));
    b.time("tools: grep, a hit in every line", || run("grep", json!({"pattern": "value_\\d+"}), &hay));
    b.time("tools: grep, a hit in every file", || run("grep", json!({"pattern": "step 41$"}), &hay));
    b.time("tools: glob **/*.rs", || run("glob", json!({"pattern": "**/*.rs"}), &hay));
    let big = work.join("big.rs");
    fs::write(&big, code(60_000)).unwrap();
    b.time("tools: read from a file of 60 000 lines", || run("read", json!({"path": "big.rs", "from": 50_000, "limit": 100}), &work));
    let mut n = 0;
    b.time("tools: edit a file of 60 000 lines, with its diff", || {
        n += 1;
        let (old, new) = if n % 2 == 1 { ("// step 33333\n", "// STEP 33333\n") } else { ("// STEP 33333\n", "// step 33333\n") };
        let a = Action::parse("edit", &json!({"path": "big.rs", "old": old, "new": new}), &work).unwrap();
        let w = work.clone();
        async move { tools::diff(&a.run(&w, &Seen::default(), &|_| {}).await.change.unwrap()).len() }
    });
    b.time("tools: bash true", || run("bash", json!({"command": "true"}), &work));
    b.time("tools: bash, 20 MB of output", || run("bash", json!({"command": "yes 'a line of output from a tool' | head -c 20000000"}), &work));
}
