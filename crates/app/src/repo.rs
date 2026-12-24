//! What has changed in the folder since the latest commit: to look at, to
//! commit, and to bring home from a working copy. And one file as the
//! conversation has changed it.

use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use cosmic::{
    Task,
    iced::{Alignment, Length, core::text::Wrapping, widget::row},
    widget::{checkbox, column, container, space, text, text_input},
};
use loriner_core::{
    event::Change,
    git::{self, State},
    paths,
    session::{self, Session},
    tools,
    words::tr,
};

use crate::{
    agents::{self, Lines, Page},
    app::{App, Message as All},
    chat::changes,
    icons::{Icon, colored},
    live::Live,
    style::*,
};

/// So many files are listed.
const MANY: usize = 300;

#[derive(Debug, Clone)]
pub enum Message {
    Show,
    State(PathBuf, Result<State, String>),
    Open(String),
    Diff(String, Result<String, String>),
    Pick(String, bool),
    PickAll(bool),
    Write(String),
    Commit,
    Committed(Result<(), String>),
    /// A working copy for the conversation that is about to begin.
    Copy,
    Copied(Result<PathBuf, String>),
    Home,
    Drop,
    /// A working copy is gone, and where its conversations are to go on.
    Left(PathBuf, PathBuf, Result<(), String>, &'static str),
    File(String),
}

#[derive(Default)]
pub struct Repo {
    /// The folder of the conversation on the screen is in a repository.
    pub here: bool,
    state: Option<Result<State, String>>,
    open: Option<(String, Result<String, String>)>,
    /// Not to be committed.
    left: HashSet<String>,
    message: String,
    busy: bool,
    file: Option<(String, String)>,
}

impl App {
    pub fn look_at_repo(&mut self) -> Task<All> {
        let cwd = self.now.session.meta.cwd.clone();
        cosmic::task::future(async move {
            let s = git::state(&cwd).await;
            Message::State(cwd, s)
        })
    }

    /// The conversations go on in another folder than the one that is gone.
    fn go_home(&mut self, from: &Path, to: &Path) -> Task<All> {
        self.others.retain(|_, l| !l.session.meta.cwd.starts_with(from));
        let mut wrong = None;
        for m in session::list().iter().filter(|m| m.cwd.starts_with(from)) {
            if let Err(e) = Session::load(&m.id).and_then(|mut s| s.go_home(from, to)) {
                wrong = Some(e);
            }
        }
        self.config.folders.retain(|f| !f.starts_with(from));
        self.config.worked_in(to.into());
        self.save_config();
        self.list();
        let (id, writing) = (self.now.id().to_string(), std::mem::take(&mut self.now.editor));
        let mut new = match Session::load(&id) {
            Ok(s) => Live::new(s),
            Err(_) => Live::new(Session::new(to.into(), self.now.session.meta.choice.clone(), self.now.session.meta.mode)),
        };
        new.editor = writing;
        let show = self.show(new);
        // What was shown has not gone home.
        self.others.retain(|_, l| !l.session.meta.cwd.starts_with(from));
        self.problem = wrong;
        show
    }

    pub fn update_repo(&mut self, m: Message) -> Task<All> {
        let r = &mut self.repo;
        let picked = |r: &Repo| -> Option<(State, Vec<String>)> {
            let s = r.state.as_ref()?.as_ref().ok()?.clone();
            let files = s.files.iter().map(|f| f.path.clone()).filter(|p| !r.left.contains(p)).collect();
            Some((s, files))
        };
        match m {
            Message::Show => {
                *r = Repo { here: r.here, message: std::mem::take(&mut r.message), ..Default::default() };
                let look = self.look_at_repo();
                return Task::batch([self.update_agents(agents::Message::Show(Some(Page::Changes))), look]);
            }
            Message::State(cwd, s) if cwd == self.now.session.meta.cwd => {
                let again = r.open.as_ref().map(|(p, _)| p.clone());
                r.state = Some(s);
                r.busy = false;
                if let Some(path) = again {
                    r.open = None;
                    return self.update_repo(Message::Open(path));
                }
            }
            Message::State(..) => {}
            Message::Open(path) => {
                if r.open.take().is_some_and(|(p, _)| p == path) {
                    return Task::none();
                }
                let Some((s, _)) = picked(r) else { return Task::none() };
                let Some(f) = s.files.into_iter().find(|f| f.path == path) else { return Task::none() };
                r.open = Some((path.clone(), Ok(String::new())));
                return cosmic::task::future(async move { Message::Diff(path, git::diff(&s.top, &f).await) });
            }
            Message::Diff(path, d) => {
                if let Some((p, shown)) = &mut r.open
                    && *p == path
                {
                    *shown = d;
                }
            }
            Message::Pick(path, true) => _ = r.left.remove(&path),
            Message::Pick(path, false) => _ = r.left.insert(path),
            Message::PickAll(true) => r.left.clear(),
            Message::PickAll(false) => {
                if let Some((_, files)) = picked(r) {
                    r.left.extend(files);
                }
            }
            Message::Write(t) => r.message = t,
            Message::Commit => {
                if let Some((s, files)) = picked(r)
                    && !r.busy && !files.is_empty() && !r.message.trim().is_empty()
                {
                    r.busy = true;
                    let message = r.message.clone();
                    return cosmic::task::future(async move { Message::Committed(git::commit(&s.top, &files, &message).await) });
                }
            }
            Message::Committed(done) => {
                self.problem = done.clone().err();
                if done.is_ok() {
                    self.repo.message.clear();
                    self.repo.left.clear();
                }
                let look = self.look_at_repo();
                return if done.is_ok() { Task::batch([look, self.toast(tr("Sparat i en commit.", "Committed."))]) } else { look };
            }
            Message::Copy => {
                self.menu = None;
                let cwd = self.now.session.meta.cwd.clone();
                return cosmic::task::future(async move { Message::Copied(git::copy(&cwd).await) });
            }
            Message::Copied(Ok(at)) => {
                if self.now.session.is_empty() {
                    self.now.session.meta.cwd = at;
                    self.repo.here = true;
                    return Task::batch([self.focus(), self.toast(tr("Samtalet har en egen kopia att arbeta i.", "The conversation has a copy of its own to work in."))]);
                }
            }
            Message::Copied(Err(e)) => self.problem = Some(e),
            Message::Home | Message::Drop => {
                let home = matches!(m, Message::Home);
                if let Some((s, _)) = picked(r)
                    && let Some(c) = s.copy.clone()
                    && !r.busy
                {
                    r.busy = true;
                    return cosmic::task::future(async move {
                        let done = if home { git::bring_home(&s).await } else { git::drop_copy(&s).await };
                        let words = if home { tr("Ändringarna är hemma.", "The changes are home.") } else { tr("Kopian är borttagen.", "The copy is gone.") };
                        Message::Left(s.top, c.home, done, words)
                    });
                }
            }
            Message::Left(from, to, Ok(()), words) => return Task::batch([self.go_home(&from, &to), self.toast(words)]),
            Message::Left(_, _, Err(e), _) => {
                self.problem = Some(e);
                return self.look_at_repo();
            }
            Message::File(path) => {
                let all = self.now.session.changed_files();
                if let Some(f) = all.iter().find(|f| f.path == path) {
                    let c = Change {
                        path: String::new(),
                        before: f.before.map(Into::into),
                        after: f.after.unwrap_or_default().into(),
                        gone: f.after.is_none(),
                    };
                    self.repo.file = Some((path.clone(), tools::diff(&c)));
                    return self.update_agents(agents::Message::Show(Some(Page::File(path))));
                }
            }
        }
        Task::none()
    }
}

pub fn view<'a>(a: &'a App, page: &'a Page, all: Lines<'a>) -> Lines<'a> {
    match page {
        Page::File(path) => file(a, path, all),
        _ => changed(a, all),
    }
}

fn file<'a>(a: &'a App, path: &'a str, mut all: Lines<'a>) -> Lines<'a> {
    let undo = (!a.now.busy() && a.now.files.iter().any(|f| f.path == path)).then(|| All::PutBack(path.to_string()));
    all = all.push(
        row![
            container(one_end(text::heading(paths::short(path.as_ref())))).width(Length::Fill),
            word(Some(Icon::Undo), tr("Återställ filen", "Put the file back"), NORMAL, undo),
            word(None, tr("Till samtalet", "To the conversation"), NORMAL, say(agents::Message::Show(None))),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    );
    match &a.repo.file {
        Some((p, d)) if p == path && !d.is_empty() => all.push(changes(d, Some(f32::INFINITY))),
        _ => all.push(soft(tr("Inget att visa.", "Nothing to show."))),
    }
}

fn say(m: agents::Message) -> All {
    All::Agents(m)
}

fn changed<'a>(a: &'a App, mut all: Lines<'a>) -> Lines<'a> {
    let r = &a.repo;
    let s = match &r.state {
        None => return all.push(soft(tr("Tittar efter…", "Looking…"))),
        Some(Err(e)) => return all.push(painted(text::body(e.as_str()), in_bad).wrapping(Wrapping::WordOrGlyph)),
        Some(Ok(s)) => s,
    };
    let to = |m: Message| All::Repo(m);
    all = all.push(
        row![
            colored(Icon::Branch, 17, soft_ink),
            one(text::heading(if s.branch.is_empty() { tr("ingen gren", "no branch") } else { s.branch.as_str() })),
            one_end(soft(paths::short(&s.top))).width(Length::Fill),
            word(None, tr("Till samtalet", "To the conversation"), NORMAL, say(agents::Message::Show(None))),
        ]
        .spacing(10)
        .align_y(Alignment::Center),
    );
    if let Some(c) = &s.copy {
        let n = match c.ahead {
            1 => tr("1 commit att ta hem", "1 commit to bring home").to_string(),
            n => format!("{n} {}", tr("commits att ta hem", "commits to bring home")),
        };
        let words = column![
            text::heading(tr("Samtalets egen arbetskopia", "The conversation's own working copy")),
            soft(format!("{}: {} · {} · {n}", tr("av", "of"), paths::short(&c.home), c.into)).wrapping(Wrapping::WordOrGlyph),
        ]
        .spacing(2)
        .width(Length::Fill);
        let working = |l: &Live| l.busy() && l.session.meta.cwd.starts_with(&s.top);
        let clean = !r.busy && !working(&a.now) && !a.others.values().any(working) && s.files.is_empty();
        let buttons = row![
            word(Some(Icon::Check), tr("Ta hem och avsluta", "Bring home and finish"), PRIMARY, (clean && c.ahead > 0).then(|| to(Message::Home))),
            word(Some(Icon::Trash), tr("Ta bort kopian", "Remove the copy"), NORMAL, (clean && c.ahead == 0).then(|| to(Message::Drop))),
        ]
        .spacing(8);
        all = all.push(card(column![words, buttons].spacing(12)));
    }
    if s.files.is_empty() {
        return all.push(container(soft(tr("Allt är sparat i commits.", "Everything is committed."))).padding([8, 2]));
    }
    let n = s.files.iter().filter(|f| !r.left.contains(&f.path)).count();
    let field = text_input::text_input(tr("Vad ändringarna gör", "What the changes do"), r.message.as_str())
        .on_input(move |t| to(Message::Write(t)))
        .on_submit(move |_| to(Message::Commit))
        .width(Length::Fill);
    let ready = !r.busy && n > 0 && !r.message.trim().is_empty();
    let commit = word(Some(Icon::Check), format!("Commit ({n})"), PRIMARY, ready.then(|| to(Message::Commit)));
    all = all.push(row![field, commit].spacing(8).align_y(Alignment::Center));

    let (plus, minus) = s.files.iter().fold((0, 0), |(p, m), f| (p + f.plus, m + f.minus));
    let mut list = column![
        row![
            checkbox(n == s.files.len()).on_toggle(move |on| to(Message::PickAll(on))),
            soft(format!("{} {}", s.files.len(), if s.files.len() == 1 { tr("fil", "file") } else { tr("filer", "files") })).width(Length::Fill),
            count(plus, minus),
        ]
        .spacing(10)
        .padding([2, 34, 6, 4])
        .align_y(Alignment::Center)
    ]
    .spacing(2);
    for f in s.files.iter().take(MANY) {
        let open = r.open.as_ref().filter(|(p, _)| *p == f.path);
        let mut line = row![one_end(text::body(f.path.as_str())).width(Length::Fill)].spacing(8).align_y(Alignment::Center);
        if f.new {
            line = line.push(soft(tr("ny", "new")));
        }
        line = line.push(count(f.plus, f.minus)).push(colored(if open.is_some() { Icon::Down } else { Icon::Right }, 14, soft_ink));
        let pick = checkbox(!r.left.contains(&f.path)).on_toggle(move |on| to(Message::Pick(f.path.clone(), on)));
        list = list.push(
            row![container(pick).padding([0, 0, 0, 4]), press(line, QUIET, to(Message::Open(f.path.clone()))).padding([6, 10]).width(Length::Fill)]
                .spacing(2)
                .align_y(Alignment::Center),
        );
        if let Some((_, d)) = open {
            list = list.push(container(match d {
                Ok(d) if d.is_empty() => space::vertical().height(0).into(),
                Ok(d) => changes(d, None),
                Err(e) => soft(e.as_str()).into(),
            }).padding([2, 0, 8, 26]));
        }
    }
    if s.files.len() > MANY {
        list = list.push(soft(format!("… {} {}", s.files.len() - MANY, tr("till", "more"))));
    }
    all.push(card(list))
}

fn count<'a>(plus: usize, minus: usize) -> El<'a> {
    row![painted(text::caption(format!("+{plus}")), in_good), painted(text::caption(format!("−{minus}")), in_bad)].spacing(6).into()
}

impl From<Message> for All {
    fn from(m: Message) -> All {
        All::Repo(m)
    }
}
