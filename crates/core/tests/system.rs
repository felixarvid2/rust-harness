//! The system agent of the LFS build, played by a small server that speaks
//! ACP over a WebSocket the way goose does, and the build's local model.

use std::time::Duration;

use futures::{SinkExt, StreamExt};
use loriner_core::{
    choose,
    config::{Config, Keys},
    engine::{self, Choice},
    event::{self, Command, Event},
    permission::Mode,
    session::Session,
    transcript::{Entry, State},
};
use serde_json::{Value, json};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
};

const SECRET: &str = "hemligt";

async fn goose(listener: tokio::net::TcpListener) {
    while let Ok((stream, _)) = listener.accept().await {
        tokio::spawn(async move {
            let check = |r: &Request, ok: Response| {
                if r.uri().path() == "/acp" && r.headers().get("X-Secret-Key").is_some_and(|k| k == SECRET) {
                    Ok(ok)
                } else {
                    let mut no = ErrorResponse::new(None);
                    *no.status_mut() = tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED;
                    Err(no)
                }
            };
            let Ok(ws) = tokio_tungstenite::accept_hdr_async(stream, check).await else { return };
            let (mut tx, mut rx) = ws.split();
            let mut asked = Value::Null;
            while let Some(Ok(Message::Text(t))) = rx.next().await {
                let m: Value = serde_json::from_str(t.as_str()).unwrap();
                let update = |u: Value| json!({"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "s1", "update": u}});
                let result = |r: Value| json!({"jsonrpc": "2.0", "id": m["id"], "result": r});
                let out = match m["method"].as_str() {
                    Some("initialize") => vec![result(json!({"protocolVersion": 1, "agentCapabilities": {"loadSession": true}}))],
                    Some("session/new") => {
                        assert_eq!(m["params"]["cwd"], "/var/lib/ai");
                        vec![result(json!({"sessionId": "s1"}))]
                    }
                    Some("session/prompt") => {
                        assert_eq!(m["params"]["prompt"][0]["text"], "starta om cups");
                        asked = m["id"].clone();
                        vec![
                            update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Jag startar om den."}})),
                            update(json!({"sessionUpdate": "tool_call", "toolCallId": "t", "title": "actions: restart service", "status": "pending"})),
                            json!({"jsonrpc": "2.0", "id": 77, "method": "session/request_permission", "params": {"sessionId": "s1",
                                "toolCall": {"toolCallId": "t", "rawInput": {"unit": "cups.service"}},
                                "options": [{"optionId": "ja", "kind": "allow_once", "name": "Ja"}, {"optionId": "nej", "kind": "reject_once", "name": "Nej"}]}}),
                        ]
                    }
                    None if m["id"] == 77 => {
                        let yes = m["result"]["outcome"]["optionId"] == "ja";
                        vec![
                            update(json!({"sessionUpdate": "tool_call_update", "toolCallId": "t", "status": if yes { "completed" } else { "failed" }})),
                            update(json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "Klart."}})),
                            json!({"jsonrpc": "2.0", "id": asked, "result": {"stopReason": "end_turn"}}),
                        ]
                    }
                    _ => vec![],
                };
                for o in out {
                    if tx.send(Message::Text(o.to_string().into())).await.is_err() {
                        return;
                    }
                }
            }
        });
    }
}

async fn ask(answer: event::Choice) -> Session {
    let mut s = Session::new(std::env::temp_dir(), Choice::new(engine::SYSTEM, ""), Mode::Auto);
    let p = s.ask("starta om cups".into(), vec![], None, &Config::default()).unwrap();
    let (h, mut rx) = engine::spawn(engine::SYSTEM);
    h.send(Command::Prompt(Box::new(p)));
    loop {
        let e = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.unwrap().unwrap();
        s.apply(&e).unwrap();
        match e {
            // Asked about, though the mode is one that asks nothing.
            Event::Ask(a) => {
                assert!(a.detail.contains("cups.service") && a.always.is_none(), "{a:?}");
                h.send(Command::Answer { id: a.id, choice: answer });
            }
            Event::Done | Event::Failed(_) => return s,
            _ => {}
        }
    }
}

#[tokio::test]
async fn the_system_agent_and_the_local_model() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("agent.toml");
    std::fs::write(&file, format!("[provider]\ntype = \"anthropic\"\n[goose]\nport = {port}\n[local]\nmodel = \"qwen\"\nport = 8099\n")).unwrap();
    // SAFETY: the only test in this program, and before anything looks.
    unsafe {
        std::env::set_var("HOME", dir.path());
        std::env::set_var("AI_AGENT_CONFIG", &file);
        std::env::set_var("AI_ACP_SECRET", "fel");
        std::env::remove_var("XDG_DATA_HOME");
    }
    tokio::spawn(goose(listener));

    let s = ask(event::Choice::Once).await;
    assert!(s.transcript.entries.iter().any(|e| matches!(e, Entry::Error(t) if t.contains("401"))), "{:?}", s.transcript.entries);

    unsafe { std::env::set_var("AI_ACP_SECRET", SECRET) };
    for (answer, state) in [(event::Choice::Once, State::Ok), (event::Choice::Deny, State::Failed)] {
        let s = ask(answer).await;
        let e = &s.transcript.entries;
        assert!(matches!(&e[2], Entry::Tool { state: st, tool, .. } if *st == state && tool.name == "actions"), "{e:#?}");
        assert_eq!(e[3], Entry::Text("Klart.".into()));
    }

    // The local model needs no key, and is on this computer.
    let config = Config::default();
    let choice = choose::parse("lfs-local/qwen", &config).unwrap();
    let source = choose::source(&choice, &config, &Keys::default()).unwrap().unwrap();
    assert_eq!((source.provider.base.as_str(), source.key), ("http://127.0.0.1:8099/v1", None));
}
