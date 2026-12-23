//! A conversation that is open: what is saved of it, the engine that works
//! for it, and what the screen needs to show it.

use std::{collections::HashSet, time::Duration};

use cosmic::{
    Task,
    iced::task,
    widget::{markdown, text_editor},
};
use loriner_core::{
    config::Config,
    engine::{self, Handle, Source},
    event::{Choice, Command, Event, Image},
    session::Session,
    tools::count_lines,
    transcript::Entry,
};
use tokio::sync::mpsc::UnboundedReceiver;

use crate::app::Message;

/// So many of the latest entries are shown at first.
pub const LATEST: usize = 80;
/// The screen is drawn at most this often while an answer is written.
const PACE: Duration = Duration::from_millis(33);

struct Engine {
    line: String,
    handle: Handle,
    listening: task::Handle,
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.listening.abort();
    }
}

/// What an entry needs to be drawn and that is too slow to find out each time.
#[derive(Default)]
pub enum Shown {
    #[default]
    Nothing,
    /// An answer's text, and how much of it has been read.
    Text(markdown::Content, usize),
    /// The lines that came and went.
    Lines(usize, usize),
}

pub struct File {
    pub path: String,
    pub plus: usize,
    pub minus: usize,
}

pub struct Live {
    pub session: Session,
    pub shown: Vec<Shown>,
    /// The first entry on the screen.
    pub from: usize,
    /// Entries that the user has folded out, or in.
    pub flipped: HashSet<usize>,
    /// Stay at the end while more is written.
    pub follow: bool,
    /// What is being written to it.
    pub editor: text_editor::Content,
    pub images: Vec<(String, Image)>,
    /// Written while the agent worked: it is sent when the agent is done.
    pub next: Option<String>,
    /// The height of the window onto the conversation, and of all of it.
    pub heights: (f32, f32),
    /// The files that the conversation has changed. Counting their lines takes
    /// time, so it is done when they change and not when they are drawn.
    pub files: Vec<File>,
    /// An answer came while something else was on the screen.
    pub unseen: bool,
    engine: Option<Engine>,
    turn: u64,
}

impl Live {
    pub fn new(session: Session) -> Self {
        let from = session.transcript.entries.len().saturating_sub(LATEST);
        let mut l = Self {
            session,
            shown: Vec::new(),
            from,
            flipped: HashSet::new(),
            follow: true,
            editor: text_editor::Content::new(),
            images: Vec::new(),
            next: None,
            heights: (0.0, 0.0),
            files: Vec::new(),
            unseen: false,
            engine: None,
            turn: 0,
        };
        l.prepare();
        l.count(None);
        l
    }

    pub fn id(&self) -> &str {
        &self.session.meta.id
    }

    pub fn busy(&self) -> bool {
        self.session.transcript.busy()
    }

    /// Whether the latest answer came to its end by itself.
    pub fn went_well(&self) -> bool {
        let e = &self.session.transcript.entries;
        matches!(e.last(), Some(Entry::End { stopped: false, .. })) && !matches!(e.iter().rev().nth(1), Some(Entry::Error(_)))
    }

    /// What waited to be sent goes back to where it was written.
    pub fn take_back(&mut self) {
        if let Some(next) = self.next.take() {
            let written = self.editor.text();
            let all = if written.trim().is_empty() { next } else { format!("{next}\n\n{}", written.trim_end()) };
            self.editor = text_editor::Content::with_text(&all);
            self.editor.perform(text_editor::Action::Move(text_editor::Motion::DocumentEnd));
        }
    }

    /// The page was scrolled, or it changed its size. True: it is to be put at
    /// its end again.
    pub fn scrolled(&mut self, window: f32, all: f32, left: f32) -> bool {
        let same = self.heights == (window, all);
        self.heights = (window, all);
        if !same && self.follow {
            return left > 1.0;
        }
        self.follow = left < 48.0;
        false
    }

    /// Someone else has written more in it.
    pub fn renew(&mut self, session: Session) {
        self.session = session;
        self.prepare();
        self.count(None);
    }

    /// Look at the changed files again: all of them, or only these.
    pub fn count(&mut self, only: Option<&[&str]>) {
        let mut old = std::mem::take(&mut self.files);
        for f in self.session.changed_files() {
            let known = old.iter().position(|o| o.path == f.path).map(|i| old.swap_remove(i));
            self.files.push(match known {
                Some(k) if only.is_some_and(|o| !o.contains(&f.path)) => k,
                _ => {
                    let (plus, minus) = count_lines(f.before.unwrap_or_default(), f.after);
                    File { path: f.path.into(), plus, minus }
                }
            });
        }
    }

    pub fn earlier(&mut self) {
        self.from = self.from.saturating_sub(LATEST);
        self.prepare();
    }

    /// Make what is on the screen ready to be drawn.
    fn prepare(&mut self) {
        let entries = &self.session.transcript.entries;
        self.shown.resize_with(entries.len(), Shown::default);
        for (i, e) in entries.iter().enumerate().skip(self.from) {
            match (e, &mut self.shown[i]) {
                (Entry::Text(t), Shown::Text(c, n)) => {
                    if *n < t.len() {
                        c.push_str(&t[*n..]);
                        *n = t.len();
                    }
                }
                (Entry::Text(t), new) => *new = Shown::Text(markdown::Content::parse(t), t.len()),
                (Entry::Tool { diff: Some(d), .. }, new @ Shown::Nothing) => {
                    let (plus, minus) = crate::chat::count_lines(d);
                    *new = Shown::Lines(plus, minus);
                }
                _ => {}
            }
        }
    }

    /// The engine for the chosen model, started if it is not the one that runs.
    fn engine(&mut self) -> Task<Message> {
        let line = self.session.meta.choice.line();
        if self.engine.as_ref().is_some_and(|e| e.line == line) {
            return Task::none();
        }
        let (handle, events) = engine::spawn(line);
        self.turn += 1;
        let (task, listening) = listen(self.id().to_string(), self.turn, events).abortable();
        self.engine = Some(Engine { line: line.to_string(), handle, listening });
        task
    }

    fn send(&self, c: Command) {
        if let Some(e) = &self.engine {
            e.handle.send(c);
        }
    }

    pub fn ask(&mut self, text: String, source: Option<Source>, config: &Config) -> Result<Task<Message>, String> {
        let images = std::mem::take(&mut self.images).into_iter().map(|(_, i)| i).collect();
        let prompt = self.session.ask(text, images, source, config)?;
        let task = self.engine();
        self.send(Command::Prompt(Box::new(prompt)));
        self.follow = true;
        self.prepare();
        Ok(task)
    }

    pub fn compact(&mut self, source: Option<Source>, config: &Config) -> Task<Message> {
        let prompt = self.session.sum_up(source, config);
        let task = self.engine();
        self.send(Command::Compact(Box::new(prompt)));
        task
    }

    pub fn answer(&mut self, choice: Choice) {
        let asks = &mut self.session.transcript.asks;
        if !asks.is_empty() {
            let id = asks.remove(0).id;
            self.send(Command::Answer { id, choice });
        }
    }

    pub fn stop(&mut self) {
        self.send(Command::Cancel);
    }

    /// Take in what came from the engine. False: from one that is not used any more.
    pub fn take(&mut self, turn: u64, events: &[Event]) -> Result<bool, String> {
        if turn != self.turn {
            return Ok(false);
        }
        let mut problem = Ok(true);
        for e in events {
            if let Err(e) = self.session.apply(e) {
                problem = Err(e);
            }
        }
        self.prepare();
        let touched: Vec<&str> = events.iter().filter_map(|e| if let Event::Changed(c) = e { Some(c.path.as_str()) } else { None }).collect();
        if !touched.is_empty() {
            self.count(Some(&touched));
        }
        problem
    }

    /// The engine went away without a word.
    pub fn gone(&mut self, turn: u64, why: &str) {
        if turn == self.turn {
            self.engine = None;
            if self.busy() {
                let _ = self.session.apply(&Event::Failed(why.into()));
                self.prepare();
            }
        }
    }

    /// Nobody looks at it: an engine without work is not needed.
    pub fn rest(&mut self) {
        if !self.busy() {
            self.engine = None;
        }
    }
}

/// Events in handfuls, so that a fast model does not have the window drawn
/// for every word.
fn listen(id: String, turn: u64, events: UnboundedReceiver<Event>) -> Task<Message> {
    let end = Message::Gone(id.clone(), turn);
    let stream = futures::stream::unfold(events, move |mut events| {
        let id = id.clone();
        async move {
            let mut all = vec![events.recv().await?];
            tokio::time::sleep(PACE).await;
            while let Ok(e) = events.try_recv() {
                match (all.last_mut(), e) {
                    // An empty text means that a new paragraph begins.
                    (Some(Event::Text(a)), Event::Text(b)) if !a.is_empty() && !b.is_empty() => a.push_str(&b),
                    (Some(Event::Thinking(a)), Event::Thinking(b)) => a.push_str(&b),
                    (_, e) => all.push(e),
                }
            }
            Some((Message::Events(id, turn, all), events))
        }
    });
    Task::stream(futures::StreamExt::chain(stream, futures::stream::once(async move { end })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use loriner_core::{engine::Choice as Model, permission::Mode};

    #[test]
    fn it_stays_at_the_end_until_someone_scrolls() {
        let mut l = Live::new(Session::new("/tmp".into(), Model::new("deepseek", "x"), Mode::Ask));
        assert!(!l.scrolled(500.0, 400.0, 0.0));
        // A question took some of the window: back to the end.
        assert!(l.scrolled(300.0, 900.0, 200.0) && l.follow);
        assert!(!l.scrolled(300.0, 900.0, 0.0) && l.follow);
        // Someone scrolls up, and more is written.
        assert!(!l.scrolled(300.0, 900.0, 200.0) && !l.follow);
        assert!(!l.scrolled(300.0, 1000.0, 300.0) && !l.follow);
        assert!(!l.scrolled(300.0, 1000.0, 10.0) && l.follow);
    }

    #[test]
    fn text_grows_and_old_engines_are_not_heard() {
        let session = Session::new("/tmp".into(), Model::new("deepseek", "x"), Mode::Ask);
        let mut l = Live::new(session);
        l.session.transcript.begin("Hej".into(), 0, "x".into());
        assert_eq!(l.take(0, &[]), Ok(true));
        l.session.transcript.apply(&Event::Text("# Ett".into()));
        l.prepare();
        l.session.transcript.apply(&Event::Text(" ord\n\nTvå".into()));
        l.prepare();
        let Shown::Text(c, n) = &l.shown[1] else { panic!() };
        assert_eq!((c.items().len(), *n), (2, "# Ett ord\n\nTvå".len()));
        assert_eq!(l.take(7, &[Event::Done]), Ok(false));
        assert!(l.busy());
        assert!(!l.went_well());
        l.next = Some("Och sedan?".into());
        l.gone(0, "borta");
        assert!(!l.went_well());
        l.take_back();
        assert_eq!(l.editor.text().trim_end(), "Och sedan?");
        assert!(!l.busy());
        assert!(l.session.transcript.entries.contains(&Entry::Error("borta".into())));
    }
}
