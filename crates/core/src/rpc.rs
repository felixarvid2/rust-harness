//! JSON-RPC with someone who can also ask us things: MCP servers, Codex and
//! ACP agents, one message to a line or to a WebSocket frame.

use std::{
    collections::HashMap,
    process::Stdio,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};

use futures::{SinkExt, StreamExt};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::{mpsc, oneshot},
};
use tokio_tungstenite::tungstenite::{Error as WsError, Message as Ws, client::IntoClientRequest, http::HeaderValue};

use crate::{tools::Family, words::tr};

/// Something the other side said that is not an answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Said {
    /// Some: it wants an answer.
    pub id: Option<Value>,
    pub method: String,
    pub params: Value,
}

type Waiting = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, String>>>>>;

/// The way to the other side. Cheap to clone.
#[derive(Clone)]
pub struct Peer {
    tx: mpsc::UnboundedSender<String>,
    waiting: Waiting,
    next: Arc<AtomicU64>,
    /// What it last wrote on its error output: often why it went away.
    errors: Arc<Mutex<String>>,
    // The processes end with the last clone.
    _family: Arc<Option<Family>>,
}

#[derive(Clone)]
pub struct Weak(mpsc::WeakUnboundedSender<String>);

impl Weak {
    fn post(&self, v: Value) {
        if let Some(tx) = self.0.upgrade() {
            let _ = tx.send(v.to_string());
        }
    }

    pub fn answer(&self, id: Value, result: Value) {
        self.post(json!({"jsonrpc": "2.0", "id": id, "result": result}));
    }

    pub fn refuse(&self, id: Value, method: &str) {
        let error = json!({"code": -32601, "message": format!("method not supported: {method}")});
        self.post(json!({"jsonrpc": "2.0", "id": id, "error": error}));
    }
}

impl Peer {
    pub async fn ask(&self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.waiting.lock().unwrap().insert(id, tx);
        self.post(json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}));
        rx.await.unwrap_or_else(|_| Err(self.gone()))
    }

    pub async fn ask_soon(&self, method: &str, params: Value, within: Duration) -> Result<Value, String> {
        tokio::time::timeout(within, self.ask(method, params))
            .await
            .unwrap_or_else(|_| Err(format!("{method}: {}", tr("inget svar i tid", "no answer in time"))))
    }

    pub fn tell(&self, method: &str, params: Value) {
        self.post(json!({"jsonrpc": "2.0", "method": method, "params": params}));
    }

    pub fn answer(&self, id: Value, result: Value) {
        self.weak().answer(id, result);
    }

    pub fn refuse(&self, id: Value, method: &str) {
        self.weak().refuse(id, method);
    }

    /// Can answer, but does not keep the program running.
    pub fn weak(&self) -> Weak {
        Weak(self.tx.downgrade())
    }

    pub fn alive(&self) -> bool {
        !self.tx.is_closed()
    }

    /// Why it is no longer there, as far as it said.
    pub fn gone(&self) -> String {
        let errors = self.errors.lock().unwrap();
        let last = errors.trim().lines().rev().take(3).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" ");
        let gone = tr("programmet avslutades", "the program ended");
        if last.is_empty() { gone.into() } else { format!("{gone}: {last}") }
    }

    fn post(&self, v: Value) {
        let _ = self.tx.send(v.to_string());
    }

    fn new(tx: mpsc::UnboundedSender<String>, family: Option<Family>) -> Self {
        Self { tx, waiting: Arc::default(), next: Arc::new(AtomicU64::new(1)), errors: Arc::default(), _family: Arc::new(family) }
    }

    /// Answers go to whoever waits, the rest comes out.
    fn sort(waiting: &Waiting, text: &str) -> Option<Said> {
        let mut msg = serde_json::from_str::<Value>(text).ok()?;
        if let Some(method) = msg.get("method").and_then(Value::as_str) {
            let method = method.to_string();
            return Some(Said { id: msg.get("id").cloned(), method, params: msg["params"].take() });
        }
        let id = msg.get("id")?.as_u64()?;
        let tx = waiting.lock().unwrap().remove(&id)?;
        let _ = tx.send(match msg.get("error").filter(|e| !e.is_null()) {
            Some(e) => Err(error_text(e)),
            None => Ok(msg["result"].take()),
        });
        None
    }
}

fn error_text(e: &Value) -> String {
    let said = e.get("message").and_then(Value::as_str).unwrap_or("error").to_string();
    match e.get("data").filter(|d| !d.is_null()) {
        Some(d) => {
            let d = d.as_str().or_else(|| d.get("message")?.as_str()).map_or_else(|| d.to_string(), str::to_string);
            format!("{said}: {d}")
        }
        None => said,
    }
}

/// Start a program and speak with it over its input and output.
pub fn start(mut command: Command) -> Result<(Peer, mpsc::UnboundedReceiver<Said>), String> {
    let name = command.as_std().get_program().to_string_lossy().into_owned();
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).process_group(0).kill_on_drop(true);
    let mut child = command.spawn().map_err(|e| format!("{name}: {e}"))?;
    let family = child.id().map(|id| Family(id as i32));
    let (mut stdin, stdout, mut stderr) =
        (child.stdin.take().expect("piped"), child.stdout.take().expect("piped"), child.stderr.take().expect("piped"));
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let (said, heard) = mpsc::unbounded_channel();
    let peer = Peer::new(tx, family);
    let (waiting, errors) = (peer.waiting.clone(), peer.errors.clone());
    tokio::spawn(async move {
        let mut buffer = [0u8; 4096];
        while let Ok(n @ 1..) = stderr.read(&mut buffer).await {
            let mut e = errors.lock().unwrap();
            e.push_str(&String::from_utf8_lossy(&buffer[..n]));
            if e.len() > 8192 {
                let cut = e.char_indices().map(|(i, _)| i).find(|i| *i >= e.len() - 4096).unwrap_or(0);
                e.drain(..cut);
            }
        }
    });
    tokio::spawn(async move {
        let mut lines = BufReader::new(stdout).lines();
        loop {
            tokio::select! {
                line = lines.next_line() => match line {
                    Ok(Some(l)) => if let Some(s) = Peer::sort(&waiting, &l) {
                        let _ = said.send(s);
                    },
                    _ => break,
                },
                text = rx.recv() => match text {
                    Some(t) => if stdin.write_all(format!("{t}\n").as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                        break;
                    },
                    None => break,
                },
            }
        }
        // Give its last words time to arrive before those who wait are told.
        let _ = tokio::time::timeout(Duration::from_millis(500), child.wait()).await;
        rx.close();
        waiting.lock().unwrap().clear();
    });
    Ok((peer, heard))
}

/// Connect to a WebSocket on this computer, with a secret in a header.
pub async fn connect(url: &str, header: &'static str, secret: &str) -> Result<(Peer, mpsc::UnboundedReceiver<Said>), String> {
    let mut request = url.into_client_request().map_err(|e| format!("{url}: {e}"))?;
    let value = HeaderValue::from_str(secret).map_err(|_| tr("hemligheten går inte att använda", "the secret cannot be used"))?;
    request.headers_mut().insert(header, value);
    let ws = match tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(request)).await {
        Err(_) => return Err(format!("{url}: {}", tr("inget svar", "no answer"))),
        Ok(Err(WsError::Http(r))) if r.status().as_u16() == 401 => {
            return Err(tr("agenten godtog inte hemligheten (401)", "the agent refused the secret (401)").into());
        }
        Ok(Err(e)) => return Err(format!("{url}: {e}")),
        Ok(Ok((ws, _))) => ws,
    };
    let (mut sink, mut stream) = ws.split();
    let (tx, mut rx) = mpsc::unbounded_channel::<String>();
    let (said, heard) = mpsc::unbounded_channel();
    let peer = Peer::new(tx, None);
    let waiting = peer.waiting.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                frame = stream.next() => match frame {
                    Some(Ok(Ws::Text(t))) => if let Some(s) = Peer::sort(&waiting, t.as_str()) {
                        let _ = said.send(s);
                    },
                    None | Some(Ok(Ws::Close(_)) | Err(_)) => break,
                    Some(Ok(_)) => {}
                },
                text = rx.recv() => match text {
                    Some(t) => if sink.send(Ws::Text(t.into())).await.is_err() { break },
                    None => {
                        let _ = sink.close().await;
                        break;
                    }
                },
            }
        }
        rx.close();
        waiting.lock().unwrap().clear();
    });
    Ok((peer, heard))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn a_program_that_answers_and_one_that_does_not() {
        let mut c = Command::new("bash");
        c.args(["-c", r#"read l; echo '{"method":"hi","params":{"a":1}}'; echo 'not json'; echo '{"id":1,"result":{"ok":true}}'; read l; echo "went wrong" >&2; exit 1"#]);
        let (peer, mut heard) = start(c).unwrap();
        assert_eq!(peer.ask("x", json!({})).await, Ok(json!({"ok": true})));
        assert_eq!(heard.recv().await, Some(Said { id: None, method: "hi".into(), params: json!({"a": 1}) }));
        assert_eq!(peer.ask("y", json!({})).await, Err("the program ended: went wrong".into()));
        assert!(!peer.alive());
        assert!(start(Command::new("/no/such/program")).is_err());
    }
}
