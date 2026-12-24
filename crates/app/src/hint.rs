//! What can be meant by what is being written: a file after "@", and a prompt
//! or a skill after a "/" that everything begins with.

use std::{
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

use cosmic::{
    Task,
    iced::{Alignment, Length, core::text::Wrapping, widget::row},
    widget::{
        column, container, text,
        text_editor::{Action, Cursor, Edit, Position},
    },
};
use loriner_core::{files, kit};

use crate::{
    app::{App, Message as All},
    icons::{Icon, icon},
    style::*,
};

/// So many are offered.
const MOST: usize = 8;
/// The files are looked up again when they were looked up longer ago.
const FRESH: Duration = Duration::from_secs(15);

#[derive(Debug, Clone)]
pub enum Message {
    /// The files of a folder have been looked up.
    Files(PathBuf, Arc<Vec<String>>),
    Move(isize),
    Take(Option<usize>),
}

struct Hint {
    /// What it becomes in the text.
    text: String,
    about: String,
    icon: Icon,
}

#[derive(Default)]
pub struct Hints {
    open: Vec<Hint>,
    at: usize,
    /// Where in its line the word begins.
    from: usize,
    files: Arc<Vec<String>>,
    folder: Option<(PathBuf, Instant)>,
    ready: Vec<kit::Ready>,
    /// The files are being looked up, and are waited for.
    looking: bool,
    waiting: bool,
}

impl Hints {
    pub fn is_open(&self) -> bool {
        !self.open.is_empty()
    }

    /// True: they were there.
    pub fn close(&mut self) -> bool {
        self.waiting = false;
        !std::mem::take(&mut self.open).is_empty()
    }
}

#[derive(Debug, PartialEq)]
enum Word<'a> {
    File(&'a str),
    Ready(&'a str),
}

/// The word that is being written, if it is one to help with, and where it begins.
fn word(line: &str, column: usize, first: bool) -> Option<(usize, Word<'_>)> {
    let before = line.get(..column)?;
    let from = before.rfind(char::is_whitespace).map_or(0, |i| i + before[i..].chars().next().map_or(1, char::len_utf8));
    let w = &before[from..];
    match w.as_bytes().first() {
        Some(b'@') => Some((from, Word::File(&w[1..]))),
        // "/usr/bin" is a path.
        Some(b'/') if first && from == 0 && !w[1..].contains('/') => Some((0, Word::Ready(&w[1..]))),
        _ => None,
    }
}

impl App {
    /// Something was written, or the cursor was moved.
    pub fn hint(&mut self) -> Task<All> {
        let at = self.now.editor.cursor().position;
        let line = self.now.editor.line(at.line).map(|l| l.text.into_owned()).unwrap_or_default();
        let was_open = self.hints.is_open();
        let Some((from, w)) = word(&line, at.column, at.line == 0) else {
            self.hints.close();
            return Task::none();
        };
        let cwd = &self.now.session.meta.cwd;
        let h = &mut self.hints;
        (h.from, h.at) = (from, 0);
        match w {
            Word::Ready(letters) => {
                if !was_open {
                    h.ready = kit::ready(cwd);
                }
                let names: Vec<String> = h.ready.iter().map(|r| r.name.clone()).collect();
                let of = |n: &str| h.ready.iter().find(|r| r.name == n);
                h.open = files::likely(&names, letters, MOST)
                    .into_iter()
                    .filter_map(of)
                    .map(|r| Hint { text: format!("/{}", r.name), about: r.about.clone(), icon: if r.skill { Icon::Bulb } else { Icon::Pencil } })
                    .collect();
            }
            Word::File(letters) => {
                let known = h.folder.as_ref().is_some_and(|(f, _)| f == cwd);
                if known {
                    let hint = |n: &str| Hint { text: format!("@{n}"), about: String::new(), icon: Icon::File };
                    h.open = files::likely(&h.files, letters, MOST).into_iter().map(hint).collect();
                }
                h.waiting = true;
                if !known || !h.looking && h.folder.as_ref().is_some_and(|(_, t)| t.elapsed() > FRESH) {
                    h.looking = true;
                    let cwd = cwd.clone();
                    if !known {
                        h.files = Arc::default();
                    }
                    h.folder = Some((cwd.clone(), Instant::now()));
                    return cosmic::task::future(async move {
                        let of = cwd.clone();
                        let all = tokio::task::spawn_blocking(move || files::names(&of)).await.unwrap_or_default();
                        Message::Files(cwd, Arc::new(all))
                    });
                }
            }
        }
        Task::none()
    }

    pub fn update_hints(&mut self, m: Message) -> Task<All> {
        match m {
            Message::Files(folder, all) => {
                if self.hints.folder.as_ref().is_some_and(|(f, _)| *f == folder) {
                    self.hints.files = all;
                    self.hints.folder = Some((folder, Instant::now()));
                    self.hints.looking = false;
                    if self.hints.waiting {
                        let at = self.hints.at;
                        let task = self.hint();
                        self.hints.at = at.min(self.hints.open.len().saturating_sub(1));
                        return task;
                    }
                }
            }
            Message::Move(by) => {
                let n = self.hints.open.len();
                self.hints.at = self.hints.at.saturating_add_signed(by.rem_euclid(n.max(1) as isize)) % n.max(1);
            }
            Message::Take(i) => {
                let i = i.unwrap_or(self.hints.at);
                if let Some(h) = self.hints.open.get(i) {
                    let to = self.now.editor.cursor().position;
                    let text = format!("{} ", h.text);
                    self.now.editor.move_to(Cursor { position: to, selection: Some(Position { column: self.hints.from, ..to }) });
                    self.now.editor.perform(Action::Edit(Edit::Paste(Arc::new(text))));
                }
                self.hints.close();
            }
        }
        Task::none()
    }
}

pub fn view(a: &App) -> El<'_> {
    let h = &a.hints;
    let mut all = column![].spacing(1).width(Length::Fill);
    for (i, x) in h.open.iter().enumerate() {
        let name = text::body(x.text.as_str()).wrapping(Wrapping::None);
        let line = row![icon(x.icon, 14), if x.about.is_empty() { one_end(name).width(Length::Fill) } else { one(name) }].spacing(10).align_y(Alignment::Center);
        let line = if x.about.is_empty() { line } else { line.push(one(soft(x.about.as_str())).width(Length::Fill)) };
        all = all.push(press(line, if i == h.at { CHOSEN } else { QUIET }, All::Hint(Message::Take(Some(i)))).padding([6, 10]).width(Length::Fill));
    }
    container(all).padding(6).width(Length::Fill).class(floating()).into()
}

impl From<Message> for All {
    fn from(m: Message) -> All {
        All::Hint(m)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_word_that_is_written() {
        assert_eq!(word("se @src/ma här", 10, true), Some((3, Word::File("src/ma"))));
        assert_eq!(word("se @src/ma här", 2, true), None);
        assert_eq!(word("å\u{a0}@", 4, false), None);
        assert_eq!(word("å\u{a0}@", 5, false), Some((4, Word::File(""))));
        assert_eq!(word("/rev", 4, true), Some((0, Word::Ready("rev"))));
        assert_eq!(word("/rev", 4, false), None);
        assert_eq!(word("/usr/b", 6, true), None);
        assert_eq!(word("/rev den", 8, true), None);
        assert_eq!(word("a@b.se", 6, true), None);
    }
}
