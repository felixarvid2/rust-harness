//! What an engine says while it works, and what it can be told. The same for
//! our own agent loop, Claude Code, Codex, Antigravity and the system agent.

use serde::{Deserialize, Serialize};

use crate::{permission::Rule, wire::Msg};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum StepStatus {
    #[default]
    Todo,
    Doing,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    #[serde(default)]
    pub status: StepStatus,
}

/// What sort of thing a tool does, for its picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Read,
    Edit,
    Run,
    Search,
    Web,
    Mail,
    /// A letter goes out.
    Send,
    Agent,
    #[default]
    Other,
}

/// A file as it was and as it became.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Change {
    pub path: String,
    /// None: the file did not exist.
    pub before: Option<String>,
    pub after: String,
    /// The file was taken away: there is nothing after.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Tool {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// One line: the command, the file, the pattern.
    pub title: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct Usage {
    /// Everything the model read this time, from the cache or not.
    pub input: u64,
    pub cached: u64,
    /// Written to the cache, which Anthropic charges a little more for.
    pub written: u64,
    pub output: u64,
}

/// A question that only the user can answer.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    pub id: String,
    pub tool: Tool,
    /// The whole command or the arguments.
    pub detail: String,
    /// A unified diff, when a file is about to change.
    pub diff: Option<String>,
    /// What "always" would mean, when it can be chosen.
    pub always: Option<String>,
    /// The same as a rule that can be saved, when it is one of ours.
    pub rule: Option<Rule>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    Once,
    Always,
    Deny,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// The other agent's own name for the conversation, to go on with it later.
    Native(String),
    Text(String),
    Thinking(String),
    /// A tool is about to be called: its arguments are being written.
    Preparing(String),
    ToolStart(Tool),
    /// More output from a tool that is running.
    ToolOutput { id: String, text: String },
    ToolEnd { id: String, ok: bool, output: String, diff: Option<String> },
    Changed(Change),
    Plan(Vec<Step>),
    Ask(Ask),
    /// The question has been answered in some other way, or is of no use now.
    AskGone(String),
    /// The model's latest reading and writing, and the size of its window.
    /// `side`: it was a helper's, or a summary, and says nothing about how full
    /// the conversation is.
    Usage { usage: Usage, window: Option<u64>, cost: Option<f64>, side: bool },
    /// The system prompt that this conversation began with.
    System(String),
    Notice(String),
    /// The agent has heard what the user wrote while it worked.
    Heard(String),
    /// Messages to keep for the next time (our own agent loop).
    History(Vec<Msg>),
    /// The conversation was made shorter: these messages in place of all before.
    Compacted(Vec<Msg>),
    /// The answer is complete.
    Done,
    Stopped,
    Failed(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Image {
    /// "image/png"
    pub media: String,
    pub base64: String,
}

#[derive(Debug, Clone)]
pub enum Command {
    Prompt(Box<crate::engine::Prompt>),
    Compact(Box<crate::engine::Prompt>),
    Answer { id: String, choice: Choice },
    /// For the agent to hear in the middle of its work, in place of what was
    /// said before that it has not heard yet.
    Steer(Option<String>),
    Cancel,
}
