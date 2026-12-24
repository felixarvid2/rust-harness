//! Finding a conversation by what was said in it.

use std::time::Duration;

use cosmic::{
    Task,
    iced::{Alignment, Length, widget::row},
    widget::{self, column, container, scrollable, text},
};
use loriner_core::{find, session, words::tr};

use crate::{
    app::{App, Message as All},
    icons::{Icon, colored},
    style::{search as search_field, *},
};

/// Without a word to look for, the latest are shown.
const LATEST: usize = 12;
/// Wait for the next letter this long.
const PAUSE: Duration = Duration::from_millis(60);

#[derive(Debug, Clone)]
pub enum Message {
    Open(bool),
    Text(String),
    Now(u64),
    Found(u64, Vec<find::Hit>),
    Go(String, Option<usize>),
    /// The first of them.
    First,
}

#[derive(Default)]
pub struct Finding {
    pub open: bool,
    text: String,
    hits: Vec<find::Hit>,
    turn: u64,
    busy: bool,
}

fn id() -> widget::Id {
    widget::Id::new("find")
}

impl App {
    pub fn update_find(&mut self, m: Message) -> Task<All> {
        let f = &mut self.finding;
        match m {
            Message::Open(open) => {
                *f = Finding { open, turn: f.turn + 1, ..Default::default() };
                self.picker = false;
                self.menu = None;
                return if open { widget::text_input::focus(id()) } else { self.focus() };
            }
            Message::Text(t) => {
                f.text = t;
                f.turn += 1;
                f.busy = !f.text.trim().is_empty();
                if !f.busy {
                    f.hits.clear();
                    return Task::none();
                }
                let turn = f.turn;
                return cosmic::task::future(async move {
                    tokio::time::sleep(PAUSE).await;
                    Message::Now(turn)
                });
            }
            Message::Now(turn) if turn == f.turn => {
                let (metas, words) = (self.metas.clone(), f.text.clone());
                return cosmic::task::future(async move {
                    let hits = tokio::task::spawn_blocking(move || find::find(&metas, &words)).await.unwrap_or_default();
                    Message::Found(turn, hits)
                });
            }
            Message::Found(turn, hits) if turn == f.turn => {
                f.hits = hits;
                f.busy = false;
            }
            Message::Now(_) | Message::Found(..) => {}
            Message::First => {
                if f.text.trim().is_empty() {
                    if let Some(m) = self.metas.first() {
                        let id = m.id.clone();
                        return self.update_find(Message::Go(id, None));
                    }
                } else if let Some(h) = f.hits.first() {
                    let (id, entry) = (h.id.clone(), h.entry);
                    return self.update_find(Message::Go(id, entry));
                }
            }
            Message::Go(id, entry) => {
                f.open = false;
                let task = self.update_all(All::Open(id.clone()));
                if let Some(entry) = entry
                    && self.now.id() == id
                {
                    self.now.show_at(entry);
                    let top = cosmic::iced::widget::operation::snap_to(crate::app::chat_id(), cosmic::iced::widget::scrollable::RelativeOffset::START);
                    return Task::batch([task, top]);
                }
                return task;
            }
        }
        Task::none()
    }
}

/// A conversation, and what was said in it.
fn line<'a>(m: &'a session::Meta, h: Option<&'a find::Hit>) -> El<'a> {
    let folder = m.cwd.file_name().unwrap_or_default().to_string_lossy();
    let end = soft(format!("{folder}  ·  {}", session::ago(m.updated)));
    let mut inside = column![row![one(text::body(m.title.as_str())).width(Length::Fill), end].spacing(10).align_y(Alignment::Center)].spacing(2);
    let entry = h.and_then(|h| h.entry);
    if let (Some(h), Some(_)) = (h, entry) {
        inside = inside.push(container(marked(h)).clip(true));
    }
    press(inside, QUIET, All::Find(Message::Go(m.id.clone(), entry))).padding([8, 10]).width(Length::Fill).into()
}

fn marked(h: &find::Hit) -> El<'_> {
    let (a, b) = h.at;
    row![soft(&h.line[..a]), painted(text::caption(&h.line[a..b]).font(cosmic::font::semibold()), in_accent), soft(&h.line[b..])].into()
}

pub fn view(a: &App) -> El<'_> {
    let f = &a.finding;
    let mut all: Vec<El> = Vec::new();
    let of = |id: &str| a.metas.iter().find(|m| m.id == id);
    if f.text.trim().is_empty() {
        for m in a.metas.iter().take(LATEST) {
            all.push(line(m, None));
        }
    } else {
        for h in &f.hits {
            let Some(m) = of(&h.id) else { continue };
            all.push(line(m, Some(h)));
        }
        if f.hits.is_empty() && !f.busy {
            all.push(container(soft(tr("Det har ingen sagt.", "Nobody has said that."))).padding(16).into());
        }
    }
    let field = search_field(tr("Sök i alla samtal", "Search all conversations"), f.text.as_str(), |t| All::Find(Message::Text(t)))
        .on_submit(|_| All::Find(Message::First))
        .id(id());
    let head = row![container(field).width(Length::Fill), press(colored(Icon::Cross, 15, soft_ink), QUIET, All::Find(Message::Open(false)))]
        .spacing(6)
        .align_y(Alignment::Center);
    let list = scrollable(cosmic::widget::column::with_children(all).spacing(1).padding([0, 8, 0, 0])).height(Length::Fill);
    container(column![head, list].spacing(10)).padding(14).width((a.width - 40.0).min(680.0)).height(560).class(floating()).into()
}

impl From<Message> for All {
    fn from(m: Message) -> All {
        All::Find(m)
    }
}
