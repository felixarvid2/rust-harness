//! The mail from the first question to a letter that has been sent, with a
//! pretend model and a pretend Himalaya.

mod common;

use std::{os::unix::fs::PermissionsExt, path::Path, time::Duration};

use loriner_core::{
    config::{Config, Keys},
    engine::{self, Choice},
    event::{self, Ask, Command, Event, Kind},
    mail,
    permission::Mode,
    session::Session,
    transcript::{Entry, State},
};
use serde_json::Value;

#[test]
fn letters() {
    let here = common::start();
    let bin = tempfile::tempdir().unwrap();
    let program = bin.path().join("himalaya");
    std::fs::copy(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/common/himalaya.py"), &program).unwrap();
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    let log = bin.path().join("log");
    // SAFETY: nothing else runs yet.
    unsafe {
        std::env::set_var("PATH", format!("{}:{}", bin.path().display(), std::env::var("PATH").unwrap()));
        std::env::set_var("HIMALAYA_LOG", &log);
    }
    tokio::runtime::Runtime::new().unwrap().block_on(write(&log));
    assert!(!std::fs::read_to_string(&here.log).unwrap().contains("abcdefgh"));
}

type Line = (engine::Handle, tokio::sync::mpsc::UnboundedReceiver<Event>);

/// One call, with an answer to the question if one comes. What came of it, and
/// the question.
async fn call(s: &mut Session, line: &mut Line, args: &str, choice: event::Choice) -> (State, String, Option<Ask>) {
    let config = Config::load().unwrap();
    let source = loriner_core::choose::source(&s.meta.choice, &config, &Keys::load().unwrap()).unwrap();
    let p = s.ask(format!("call: mail {args}"), vec![], source, &config).unwrap();
    line.0.send(Command::Prompt(Box::new(p)));
    let mut asked = None;
    loop {
        let e = tokio::time::timeout(Duration::from_secs(20), line.1.recv()).await.expect("in time").expect("an event");
        if let Event::Ask(a) = &e {
            asked = Some(a.clone());
            line.0.send(Command::Answer { id: a.id.clone(), choice });
        }
        s.apply(&e).unwrap();
        if matches!(e, Event::Done | Event::Failed(_)) {
            break;
        }
    }
    let last = s.transcript.entries.iter().rev().find_map(|e| match e {
        Entry::Tool { state, output, .. } => Some((*state, output.clone())),
        _ => None,
    });
    let (state, output) = last.expect("a call");
    (state, output, asked)
}

async fn write(log: &Path) {
    let asked = || -> Vec<Value> { std::fs::read_to_string(log).unwrap().lines().map(|l| serde_json::from_str(l).unwrap()).collect() };
    let of = |verb: &str| -> Vec<Value> { asked().into_iter().filter(|a| a["args"][1] == verb).collect() };

    // Nothing is connected until both servers have let us in.
    let (me, m) = ("ada@gmail.com", mail::Mailbox { name: "Ada Ek".into(), ..Default::default() });
    assert!(mail::usable().is_empty());
    assert!(mail::check(me, &m, "fel").await.is_err());
    mail::check(me, &m, &mail::password("abcd efgh ijkl mnop")).await.unwrap();
    let mut config = Config::load().unwrap();
    config.mail.insert(me.into(), m);
    config.save().unwrap();
    Keys::load().unwrap().set(&mail::key_name(me), "abcdefghijklmnop").unwrap();
    assert_eq!(mail::usable(), [me]);

    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("a.txt"), "a").unwrap();
    let mut s = Session::new(dir.path().canonicalize().unwrap(), Choice::new("fake", "fake-large"), Mode::Ask);
    let mut line = engine::spawn("own");

    // To look is asked about, once.
    let (_, out, ask) = call(&mut s, &mut line, r#"{"do": "search"}"#, event::Choice::Always).await;
    assert_eq!(out, "7  2026-12-22 10:00  Bo Ek <bo@x.se>  Lördag  (unread)");
    assert_eq!(ask.unwrap().tool.kind, Kind::Mail);
    let (_, out, ask) = call(&mut s, &mut line, r#"{"do": "read", "ids": ["7", "8"]}"#, event::Choice::Deny).await;
    assert!(ask.is_none() && out.contains("Reply-To: other@y.se") && out.contains("Kommer du på lördag?") && out.ends_with("(Message `8` not found)"), "{out}");
    assert!(of("read").iter().any(|a| a["args"] == serde_json::json!(["message", "read", "--mailbox=inbox", "--", "7"])));

    // Sorting is a part of the same yes.
    for (args, out) in [
        (r#"{"do": "move", "ids": ["7"], "where": "all"}"#, "Moved 1. In all they have other ids."),
        (r#"{"do": "mark", "ids": ["7"], "as": "unread"}"#, "Marked 1."),
    ] {
        let (state, said, ask) = call(&mut s, &mut line, args, event::Choice::Deny).await;
        assert_eq!((state, said.as_str(), ask.is_none()), (State::Ok, out, true));
    }

    // The question about a letter shows who really gets it. No is no.
    let reply = r#"{"do": "send", "reply": "7", "text": "Ja!"}"#;
    let (state, _, ask) = call(&mut s, &mut line, reply, event::Choice::Deny).await;
    let ask = ask.unwrap();
    assert_eq!((state, ask.tool.kind), (State::Failed, Kind::Send));
    assert!(ask.detail.contains("Ada Ek <ada@gmail.com>") && ask.detail.contains("other@y.se") && ask.detail.ends_with("Ja!"), "{}", ask.detail);
    assert!(of("send").is_empty());

    // Yes to this one is yes to him, not to others, and not to files.
    let (state, out, _) = call(&mut s, &mut line, reply, event::Choice::Always).await;
    assert_eq!((state, out.as_str()), (State::Ok, "Sent to other@y.se."));
    let sent = of("send");
    // What was read back and shown is what went out.
    assert_eq!(sent[0]["given"], of("parse").last().unwrap()["given"]);
    assert!(asked().iter().any(|a| a["args"] == serde_json::json!(["flag", "add", "--mailbox=inbox", "--flag=answered", "--", "7"])));
    assert!(call(&mut s, &mut line, reply, event::Choice::Deny).await.2.is_none());
    assert!(call(&mut s, &mut line, r#"{"do": "send", "to": ["other@y.se", "c@z.se"], "text": "x"}"#, event::Choice::Deny).await.2.is_some());
    let (_, _, ask) = call(&mut s, &mut line, r#"{"do": "send", "to": ["other@y.se"], "text": "x", "files": ["a.txt"]}"#, event::Choice::Deny).await;
    let ask = ask.unwrap();
    assert!(ask.always.is_none() && ask.detail.contains("a.txt"), "{ask:?}");
    assert_eq!(of("send").len(), 2);

    // A draft goes nowhere.
    let (_, out, ask) = call(&mut s, &mut line, r#"{"do": "draft", "to": ["c@z.se"], "subject": "-x", "text": "--send"}"#, event::Choice::Deny).await;
    assert_eq!((out.as_str(), ask.is_none()), ("Saved among the drafts.", true));
    assert_eq!(of("send").len(), 2);

    // The password is nowhere but among the keys.
    let settings = std::fs::read_to_string(loriner_core::paths::data().join("mail/ada@gmail.com.toml")).unwrap();
    assert!(!settings.contains("abcdefgh") && !std::fs::read_to_string(log).unwrap().contains("abcdefgh"));
}
