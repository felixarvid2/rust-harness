//! Those who can answer: our own agent loop with any provider, and the other
//! agents. Each conversation has one of them at work, told what to do through
//! a channel and heard through another.

use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};

use serde::{Deserialize, Serialize};
use tokio::sync::{Notify, OnceCell, mpsc, oneshot};

use crate::{
    acp, agent,
    bots::Work,
    claude, codex,
    config::McpServer,
    event::{self, Ask, Command, Event, Image},
    git::Before,
    models::Model,
    permission::Mode,
    providers::Provider,
    wire::{Effort, Msg},
};

pub const CLAUDE: &str = "claude";
pub const CODEX: &str = "codex";
pub const GOOGLE: &str = "antigravity";
pub const SYSTEM: &str = "system";

/// Who answers, with which model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Choice {
    /// A provider's id, or one of the agents above.
    pub engine: String,
    /// Empty: the agent's own choice.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub effort: Effort,
}

impl Choice {
    pub fn new(engine: &str, model: &str) -> Self {
        Self { engine: engine.into(), model: model.into(), effort: Effort::Auto }
    }

    pub fn is_agent(&self) -> bool {
        is_agent(&self.engine)
    }

    /// Conversations are kept apart by this: every provider shares ours.
    pub fn line(&self) -> &str {
        if self.is_agent() { &self.engine } else { "own" }
    }
}

pub fn is_agent(engine: &str) -> bool {
    [CLAUDE, CODEX, GOOGLE, SYSTEM].contains(&engine)
}

/// A key that is not shown.
#[derive(Clone, PartialEq)]
pub struct Secret(pub String);

impl std::fmt::Debug for Secret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("•••")
    }
}

/// What our own loop needs to reach a model.
#[derive(Debug, Clone)]
pub struct Source {
    pub provider: Provider,
    pub key: Option<Secret>,
    pub model: Model,
}

#[derive(Debug, Clone)]
pub struct Prompt {
    /// The conversation's own name.
    pub session: String,
    pub text: String,
    pub images: Vec<Image>,
    pub choice: Choice,
    pub mode: Mode,
    pub cwd: PathBuf,
    /// What was said meanwhile with someone else.
    pub missed: Option<String>,
    /// The agent's own name for this conversation.
    pub native: Option<String>,
    // The rest is for our own loop.
    pub source: Option<Source>,
    pub history: Vec<Msg>,
    /// The system prompt this conversation began with.
    pub system: Option<String>,
    pub instructions: String,
    pub mcp: BTreeMap<String, McpServer>,
    /// The system's own tools, which only look.
    pub looking: BTreeMap<String, McpServer>,
    /// The standing agent that this is done for.
    pub work: Option<Work>,
}

impl Prompt {
    /// What the user wrote, with what was missed before it.
    pub fn whole(&self) -> String {
        // Our own agent has it in its system prompt, the others hear it first.
        let brief = self.work.as_ref().filter(|_| self.choice.is_agent() && self.native.is_none());
        let before = brief.map(|w| format!("<standing_agent>\n{}\n</standing_agent>", w.brief));
        before.iter().chain(&self.missed).chain([&self.text]).map(String::as_str).collect::<Vec<_>>().join("\n\n")
    }
}

/// The way out for events, and in for answers to questions.
#[derive(Clone)]
pub struct Out {
    tx: mpsc::UnboundedSender<Event>,
    asks: Arc<Mutex<HashMap<String, oneshot::Sender<event::Choice>>>>,
    turn: Arc<Turn>,
}

/// What belongs to one answer.
#[derive(Default)]
struct Turn {
    /// The folder as it was when the answer began.
    before: OnceCell<Option<Before>>,
    /// The files that have been told of, and what was in them then.
    changed: Mutex<HashMap<String, Option<String>>>,
    /// Written by the user meanwhile, for the agent to hear as soon as it can.
    said: Mutex<Option<String>>,
    speaks: Notify,
}

impl Out {
    pub fn new(tx: mpsc::UnboundedSender<Event>) -> Self {
        Self { tx, asks: Arc::default(), turn: Arc::default() }
    }

    fn next_turn(&mut self) {
        self.turn = Arc::default();
    }

    /// The folder is remembered as it is now. Later calls only wait for that.
    pub async fn remember(&self, cwd: &Path) {
        self.turn.before.get_or_init(|| Before::look(cwd)).await;
    }

    /// Tell of the files that were changed without our seeing it: by a command,
    /// or by an agent that is not ours.
    /// Before the user is heard too, since one can go back to there.
    pub async fn changed(&self) {
        let Some(Some(b)) = self.turn.before.get() else { return };
        let known = self.turn.changed.lock().unwrap().clone();
        for c in b.changes(&known).await {
            self.send(Event::Changed(c));
        }
    }

    fn hear(&self, text: Option<String>) {
        *self.turn.said.lock().unwrap() = text;
        self.turn.speaks.notify_one();
    }

    /// What the user has written meanwhile. The agent has it from here on.
    pub async fn heard(&self) -> Option<String> {
        self.turn.said.lock().unwrap().as_ref()?;
        // More may be said, or taken back, while this is looked at.
        self.changed().await;
        let text = self.said()?;
        self.send(Event::Heard(text.clone()));
        Some(text)
    }

    /// Wait for the user to write something meanwhile. What it is has `said`, and
    /// it is for the caller to tell that it was heard.
    pub async fn spoken(&self) {
        while self.turn.said.lock().unwrap().is_none() {
            self.turn.speaks.notified().await;
        }
    }

    pub fn said(&self) -> Option<String> {
        self.turn.said.lock().unwrap().take()
    }

    pub fn send(&self, e: Event) {
        if let Event::Changed(c) = &e {
            self.turn.changed.lock().unwrap().insert(c.path.clone(), (!c.gone).then(|| c.after.clone()));
        }
        let _ = self.tx.send(e);
    }

    /// Ask, and wait for the answer. No answer is a no.
    pub async fn ask(&self, ask: Ask) -> event::Choice {
        let (tx, rx) = oneshot::channel();
        self.asks.lock().unwrap().insert(ask.id.clone(), tx);
        self.send(Event::Ask(ask));
        rx.await.unwrap_or(event::Choice::Deny)
    }

    pub fn answer(&self, id: &str, choice: event::Choice) {
        if let Some(tx) = self.asks.lock().unwrap().remove(id) {
            let _ = tx.send(choice);
        }
    }

    /// The question is of no use any more.
    pub fn forget(&self, id: &str) {
        if self.asks.lock().unwrap().remove(id).is_some() {
            self.send(Event::AskGone(id.into()));
        }
    }

    fn forget_all(&self) {
        let ids: Vec<String> = self.asks.lock().unwrap().drain().map(|(id, _)| id).collect();
        for id in ids {
            self.send(Event::AskGone(id));
        }
    }
}

enum Worker {
    Own(agent::Own),
    Claude(claude::Claude),
    Codex(codex::Codex),
    Acp(acp::Agent),
}

impl Worker {
    fn new(line: &str) -> Self {
        match line {
            CLAUDE => Worker::Claude(claude::Claude),
            CODEX => Worker::Codex(codex::Codex::default()),
            GOOGLE => Worker::Acp(acp::Agent::new(acp::Who::Antigravity)),
            SYSTEM => Worker::Acp(acp::Agent::new(acp::Who::System)),
            _ => Worker::Own(agent::Own::default()),
        }
    }

    async fn prompt(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        match self {
            Worker::Own(w) => w.prompt(p, out).await,
            Worker::Claude(w) => w.prompt(p, out).await,
            Worker::Codex(w) => w.prompt(p, out).await,
            Worker::Acp(w) => w.prompt(p, out).await,
        }
    }

    async fn compact(&mut self, p: &Prompt, out: &Out) -> Result<(), String> {
        match self {
            Worker::Own(w) => w.compact(p, out).await,
            Worker::Claude(w) => w.prompt(&Prompt { text: "/compact".into(), ..p.clone() }, out).await,
            Worker::Codex(w) => w.compact(p, out).await,
            Worker::Acp(_) => Err(crate::words::tr("den här agenten sköter det själv", "this agent does that by itself").into()),
        }
    }

    /// After the prompt was dropped half way.
    async fn stopped(&mut self, out: &Out) {
        match self {
            Worker::Own(w) => w.stopped(out),
            Worker::Claude(_) => {}
            Worker::Codex(w) => w.stopped().await,
            Worker::Acp(w) => w.stopped().await,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Handle(mpsc::UnboundedSender<Command>);

impl Handle {
    pub fn send(&self, c: Command) {
        let _ = self.0.send(c);
    }
}

/// Put someone to work. It ends when the handle is dropped.
pub fn spawn(line: &str) -> (Handle, mpsc::UnboundedReceiver<Event>) {
    let (tx, rx) = mpsc::unbounded_channel();
    let (events, heard) = mpsc::unbounded_channel();
    tokio::spawn(work(Worker::new(line), rx, Out::new(events)));
    (Handle(tx), heard)
}

async fn work(mut worker: Worker, mut rx: mpsc::UnboundedReceiver<Command>, mut out: Out) {
    while let Some(command) = rx.recv().await {
        let (prompt, compact) = match command {
            Command::Prompt(p) => (p, false),
            Command::Compact(p) => (p, true),
            _ => continue,
        };
        out.next_turn();
        // Standing agents work unseen, and nobody goes back in what they did.
        let looks = !compact && prompt.mode != Mode::Plan && prompt.work.is_none();
        let own = matches!(worker, Worker::Own(_));
        if looks && own {
            // Ours waits for it before it changes anything, and can think meanwhile.
            let (out, cwd) = (out.clone(), prompt.cwd.clone());
            tokio::spawn(async move { out.remember(&cwd).await });
        }
        let ended = {
            let doing = async {
                if looks && !own {
                    out.remember(&prompt.cwd).await;
                }
                if compact { worker.compact(&prompt, &out).await } else { worker.prompt(&prompt, &out).await }
            };
            tokio::pin!(doing);
            loop {
                tokio::select! {
                    r = &mut doing => break Some(r),
                    c = rx.recv() => match c {
                        Some(Command::Answer { id, choice }) => out.answer(&id, choice),
                        Some(Command::Steer(text)) => out.hear(text),
                        Some(Command::Cancel) | None => break None,
                        Some(_) => {}
                    },
                }
            }
        };
        out.forget_all();
        if !matches!(ended, Some(Ok(()))) {
            worker.stopped(&out).await;
        }
        out.changed().await;
        out.send(match ended {
            Some(Ok(())) => Event::Done,
            Some(Err(e)) => Event::Failed(e),
            None => Event::Stopped,
        });
    }
}
