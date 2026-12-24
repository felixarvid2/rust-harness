//! What a conversation looks like: events become the entries that are shown
//! and saved.

use std::time::Instant;

use serde::{Deserialize, Serialize};

use crate::event::{Ask, Event, Step, StepStatus, Tool, Usage};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Running,
    Ok,
    Failed,
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Entry {
    User {
        text: String,
        #[serde(default)]
        images: usize,
    },
    Text(String),
    Thinking {
        text: String,
        /// Milliseconds.
        #[serde(default)]
        took: u64,
    },
    Tool {
        tool: Tool,
        #[serde(default)]
        output: String,
        #[serde(default)]
        diff: Option<String>,
        state: State,
        #[serde(default)]
        took: u64,
    },
    Notice(String),
    Error(String),
    /// The end of an answer.
    End {
        who: String,
        took: u64,
        usage: Usage,
        #[serde(default)]
        cost: Option<f64>,
        #[serde(default)]
        stopped: bool,
    },
}

/// The most of a tool's output that is kept for show.
const MOST: usize = 60_000;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Totals {
    pub usage: Usage,
    pub cost: f64,
    /// Milliseconds spent answering.
    pub took: u64,
    pub turns: u64,
    /// Tokens in the model's memory at the latest answer, and its size.
    pub held: u64,
    pub window: Option<u64>,
}

struct Turn {
    who: String,
    begun: Instant,
    usage: Usage,
    cost: Option<f64>,
}

#[derive(Default)]
pub struct Transcript {
    pub entries: Vec<Entry>,
    pub plan: Vec<Step>,
    pub totals: Totals,
    /// Questions waiting for the user, the oldest first.
    pub asks: Vec<Ask>,
    /// The tool whose arguments are being written.
    pub preparing: Option<String>,
    turn: Option<Turn>,
    /// When the entry that is growing began, or a tool that is running.
    since: Vec<(String, Instant)>,
    /// The next text is a paragraph of its own.
    apart: bool,
}

impl Transcript {
    pub fn busy(&self) -> bool {
        self.turn.is_some()
    }

    /// How long the answer has been on its way.
    pub fn elapsed(&self) -> Option<std::time::Duration> {
        self.turn.as_ref().map(|t| t.begun.elapsed())
    }

    pub fn begin(&mut self, text: String, images: usize, who: String) {
        // A plan that is done with belongs to the question before.
        if self.plan.iter().all(|s| s.status == StepStatus::Done) {
            self.plan.clear();
        }
        self.entries.push(Entry::User { text, images });
        self.turn = Some(Turn { who, begun: Instant::now(), usage: Usage::default(), cost: None });
    }

    /// Work without a question: a summary.
    pub fn begin_quietly(&mut self, who: String) {
        self.turn = Some(Turn { who, begun: Instant::now(), usage: Usage::default(), cost: None });
    }

    /// Take in an event. Returns the entry it changed.
    pub fn apply(&mut self, e: &Event) -> Option<usize> {
        if !matches!(e, Event::Usage { .. } | Event::History(_) | Event::Native(_) | Event::System(_)) {
            self.preparing = None;
        }
        match e {
            Event::Text(t) if t.is_empty() => {
                self.apart = true;
                None
            }
            Event::Text(t) => {
                self.end_thinking();
                match self.entries.last_mut() {
                    Some(Entry::Text(all)) if !self.apart => all.push_str(t),
                    // Models like to begin with an empty line.
                    _ if t.trim().is_empty() => return None,
                    _ => self.entries.push(Entry::Text(t.trim_start_matches('\n').into())),
                }
                self.apart = false;
                self.last()
            }
            Event::Thinking(t) => {
                match self.entries.last_mut() {
                    Some(Entry::Thinking { text, .. }) => text.push_str(t),
                    _ if t.trim().is_empty() => return None,
                    _ => {
                        self.since.push((String::new(), Instant::now()));
                        self.entries.push(Entry::Thinking { text: t.trim_start().into(), took: 0 });
                    }
                }
                self.last()
            }
            Event::Preparing(name) => {
                self.end_thinking();
                self.preparing = Some(name.clone());
                None
            }
            Event::ToolStart(tool) => {
                self.end_thinking();
                self.since.push((tool.id.clone(), Instant::now()));
                self.entries.push(Entry::Tool {
                    tool: tool.clone(),
                    output: String::new(),
                    diff: None,
                    state: State::Running,
                    took: 0,
                });
                self.last()
            }
            Event::ToolOutput { id, text } => {
                let at = self.tool(id)?;
                if let Entry::Tool { output, .. } = &mut self.entries[at] {
                    output.push_str(text);
                    if output.len() > MOST * 2 {
                        keep_end(output, MOST);
                    }
                }
                Some(at)
            }
            Event::ToolEnd { id, ok, output, diff } => {
                let at = self.tool(id)?;
                let time = self.took(id);
                if let Entry::Tool { output: o, diff: d, state, took, .. } = &mut self.entries[at] {
                    if !output.is_empty() || !*ok {
                        *o = output.clone();
                        keep_end(o, MOST);
                    }
                    d.clone_from(diff);
                    *state = if *ok { State::Ok } else { State::Failed };
                    *took = time;
                }
                Some(at)
            }
            Event::Plan(steps) => {
                self.plan.clone_from(steps);
                None
            }
            Event::Ask(a) => {
                self.asks.push(a.clone());
                None
            }
            Event::AskGone(id) => {
                self.asks.retain(|a| a.id != *id);
                None
            }
            Event::Usage { usage, window, cost, side } => {
                if let Some(t) = &mut self.turn {
                    add(&mut t.usage, usage);
                    if let Some(c) = cost {
                        t.cost = Some(t.cost.unwrap_or(0.0) + c);
                    }
                }
                if !side && usage.input > 0 {
                    self.totals.held = usage.input + usage.output;
                }
                if window.is_some() {
                    self.totals.window = *window;
                }
                None
            }
            Event::Notice(n) => {
                if self.entries.last() == Some(&Entry::Notice(n.clone())) {
                    return None;
                }
                self.end_thinking();
                self.entries.push(Entry::Notice(n.clone()));
                self.last()
            }
            Event::Heard(text) => {
                self.end_thinking();
                self.entries.push(Entry::User { text: text.clone(), images: 0 });
                self.last()
            }
            Event::Compacted(_) => {
                self.totals.held = 0;
                None
            }
            Event::Done => self.end(false, None),
            Event::Stopped => self.end(true, None),
            Event::Failed(e) => self.end(false, Some(e)),
            Event::Changed(_) | Event::History(_) | Event::Native(_) | Event::System(_) => None,
        }
    }

    fn end(&mut self, stopped: bool, error: Option<&String>) -> Option<usize> {
        self.end_thinking();
        self.asks.clear();
        self.since.clear();
        self.apart = false;
        for e in &mut self.entries {
            if let Entry::Tool { state: s @ State::Running, .. } = e {
                *s = State::Stopped;
            }
        }
        if let Some(e) = error {
            self.entries.push(Entry::Error(e.clone()));
        }
        let t = self.turn.take()?;
        let took = t.begun.elapsed().as_millis() as u64;
        add(&mut self.totals.usage, &t.usage);
        self.totals.cost += t.cost.unwrap_or(0.0);
        self.totals.took += took;
        self.totals.turns += 1;
        self.entries.push(Entry::End { who: t.who, took, usage: t.usage, cost: t.cost, stopped });
        self.last()
    }

    fn last(&self) -> Option<usize> {
        self.entries.len().checked_sub(1)
    }

    fn tool(&self, id: &str) -> Option<usize> {
        self.entries.iter().rposition(|e| matches!(e, Entry::Tool { tool, .. } if tool.id == id))
    }

    fn took(&mut self, id: &str) -> u64 {
        let Some(at) = self.since.iter().rposition(|(i, _)| i == id) else { return 0 };
        self.since.remove(at).1.elapsed().as_millis() as u64
    }

    fn end_thinking(&mut self) {
        if let Some(Entry::Thinking { took: 0, .. }) = self.entries.last() {
            let time = self.took("").max(1);
            if let Some(Entry::Thinking { took, .. }) = self.entries.last_mut() {
                *took = time;
            }
        }
    }

    /// How many entries, from the first, that will not change any more.
    pub fn settled(&self) -> usize {
        if !self.busy() {
            return self.entries.len();
        }
        let running = |e: &Entry| matches!(e, Entry::Tool { state: State::Running, .. });
        let first = self.entries.iter().position(running).unwrap_or(self.entries.len());
        // The last one may still grow, unless it is something whole.
        match self.entries.last() {
            Some(Entry::Text(_) | Entry::Thinking { .. }) => first.min(self.entries.len() - 1),
            _ => first,
        }
    }
}

fn add(a: &mut Usage, b: &Usage) {
    a.input += b.input;
    a.cached += b.cached;
    a.written += b.written;
    a.output += b.output;
}

fn keep_end(s: &mut String, most: usize) {
    if s.len() > most {
        let mut from = s.len() - most;
        while !s.is_char_boundary(from) {
            from += 1;
        }
        s.replace_range(..from, "… ");
    }
}

/// The conversation as a text to keep or to send: what was said, and one line
/// for each thing that was done.
pub fn markdown(title: &str, entries: &[Entry]) -> String {
    let mut out = format!("# {title}\n");
    let mut doing = false;
    for e in entries {
        let was = std::mem::replace(&mut doing, matches!(e, Entry::Tool { .. }));
        match e {
            Entry::User { text, .. } => {
                out.push_str("\n---\n\n");
                text.lines().for_each(|l| out.push_str(&format!("> {l}\n")));
            }
            Entry::Text(t) => out.push_str(&format!("\n{}\n", t.trim())),
            Entry::Tool { tool, state, .. } => {
                let how = if *state == State::Ok { "" } else { " ✗" };
                // A title may hold the mark that is put around it.
                let title = tool.title.replace('`', "'");
                out.push_str(&format!("{}- {} `{title}`{how}\n", if was { "" } else { "\n" }, tool.name));
            }
            Entry::Error(e) => out.push_str(&format!("\n**{e}**\n")),
            Entry::Thinking { .. } | Entry::Notice(_) | Entry::End { .. } => doing = was,
        }
    }
    out
}

/// What was said, as text for another agent that was not there.
pub fn retell(entries: &[Entry], most: usize) -> Option<String> {
    let mut parts = Vec::new();
    for e in entries {
        match e {
            Entry::User { text, .. } => parts.push(format!("User: {text}")),
            Entry::Text(t) => parts.push(format!("Assistant: {t}")),
            Entry::Tool { tool, state, .. } => {
                let how = if *state == State::Ok { "" } else { " (did not succeed)" };
                parts.push(format!("[{} {}{how}]", tool.name, tool.title));
            }
            _ => {}
        }
    }
    if parts.is_empty() {
        return None;
    }
    let mut text = parts.join("\n");
    keep_end(&mut text, most);
    Some(format!("<earlier>\nThis part of the conversation was with another assistant. It is for you to know, not to answer.\n\n{text}\n</earlier>"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::event::Kind;

    fn tool(id: &str) -> Tool {
        Tool { id: id.into(), name: "bash".into(), kind: Kind::Run, title: "ls".into() }
    }

    #[test]
    fn a_turn() {
        let mut t = Transcript::default();
        t.begin("hej".into(), 0, "m".into());
        assert_eq!(t.apply(&Event::Thinking("a".into())), Some(1));
        assert_eq!(t.settled(), 1);
        t.apply(&Event::Thinking("b".into()));
        t.apply(&Event::Text("\n\n".into()));
        t.apply(&Event::Text("Hej ".into()));
        t.apply(&Event::Text("du".into()));
        t.apply(&Event::ToolStart(tool("1")));
        t.apply(&Event::ToolStart(tool("2")));
        t.apply(&Event::ToolEnd { id: "2".into(), ok: false, output: "nej".into(), diff: None });
        assert_eq!(t.settled(), 3);
        let u = Usage { input: 10, output: 5, ..Default::default() };
        t.apply(&Event::Usage { usage: u, window: Some(100), cost: Some(0.5), side: false });
        t.apply(&Event::Usage { usage: u, window: None, cost: Some(0.5), side: true });
        t.apply(&Event::Stopped);
        assert!(matches!(&t.entries[1], Entry::Thinking { text, took: 1.. } if text == "ab"));
        assert_eq!(t.entries[2], Entry::Text("Hej du".into()));
        assert!(matches!(t.entries[3], Entry::Tool { state: State::Stopped, .. }));
        assert!(matches!(t.entries[4], Entry::Tool { state: State::Failed, .. }));
        assert!(matches!(t.entries[5], Entry::End { stopped: true, cost: Some(1.0), .. }));
        assert_eq!((t.totals.held, t.totals.window, t.totals.usage.input), (15, Some(100), 20));
        assert_eq!(t.settled(), 6);
        assert!(!t.busy());
    }

    #[test]
    fn as_markdown() {
        let used = Entry::Tool { tool: tool("1"), output: "x".into(), diff: None, state: State::Ok, took: 1 };
        let e = [Entry::User { text: "a\nb".into(), images: 0 }, used.clone(), Entry::Notice("n".into()), used, Entry::Text("svar".into())];
        assert_eq!(markdown("T", &e), "# T\n\n---\n\n> a\n> b\n\n- bash `ls`\n- bash `ls`\n\nsvar\n");
    }

    #[test]
    fn retold() {
        let e = [Entry::User { text: "a".into(), images: 0 }, Entry::Text("b".into()), Entry::Notice("n".into())];
        let r = retell(&e, 1000).unwrap();
        assert!(r.contains("User: a\nAssistant: b\n") && !r.contains('n'.to_string().repeat(9).as_str()));
        assert_eq!(retell(&e[2..], 1000), None);
    }
}
