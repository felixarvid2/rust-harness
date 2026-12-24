//! The standing agents in the window: all of them, and a page for each with
//! what it has done, when it wakes, what it remembers and what it may do.
//! What is shown is read from their files, so it is the same whoever keeps
//! them going.

use std::{
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use cosmic::{
    Task,
    iced::{Alignment, Background, Border, Color, Length, Subscription, core::text::Wrapping, keyboard::{Key, key::Named}, widget::row},
    widget::{
        column, container, scrollable, space, text,
        text_editor::{self, TextEditor},
        text_input, toggler,
    },
};
use loriner_core::{
    browser::{self, steps::NAME as STEPS},
    bots::{self, Bot, Home, MEMORY, Routine, Skill, State, Waiting, When, ideas, work},
    engine::Choice as Model,
    event::{self, Kind},
    mail,
    paths,
    permission::{Mode, Rule},
    session::{self, How, Meta, Session},
    words::tr,
};
use tokio::sync::mpsc;

use crate::{
    app::{App, Message as All, pick},
    background,
    browser::Watched,
    chat::{changes, picture},
    composer::{choice_words, mode_words},
    groups::{self, Groups},
    icons::{Icon, colored, icon},
    live::Live,
    notify,
    style::*,
    words,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Page {
    All,
    One(String, Part),
    Groups,
    Group(String, groups::Part),
    Issue(String, u32),
    /// The browser of an agent. Without a name: of the conversations.
    Browser(String),
    /// What is not committed in the folder of the conversation.
    Changes,
    /// A file, as the conversation has changed it.
    File(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    Activity,
    Routines,
    Memory,
    Settings,
}

impl Part {
    const ALL: [Part; 4] = [Part::Activity, Part::Routines, Part::Memory, Part::Settings];

    fn name(self) -> (Icon, &'static str) {
        match self {
            Part::Activity => (Icon::Steps, tr("Aktivitet", "Activity")),
            Part::Routines => (Icon::Clock, tr("Rutiner", "Routines")),
            Part::Memory => (Icon::Bulb, tr("Minne", "Memory")),
            Part::Settings => (Icon::Sliders, tr("Inställningar", "Settings")),
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    /// Something has changed in the files.
    Look,
    Show(Option<Page>),
    New(&'static str),
    Talk(String),
    Task(String),
    Tell(String),
    Run(usize),
    Pause(String, bool),
    PauseAll(bool),
    Stop(String),
    Answer(String, String, event::Choice),
    Drop(PathBuf),
    Background(bool),
    BackgroundIs(Result<bool, String>),
    // what is written, until it is saved
    Name(String),
    About(String),
    Instructions(text_editor::Action),
    Folder(String),
    Browse,
    Pulse(String),
    Runs(String),
    Minutes(String),
    Dollars(String),
    RoutineName(usize, String),
    RoutineWhen(usize, String),
    RoutinePrompt(usize, text_editor::Action),
    AddRoutine,
    RemoveRoutine(usize),
    Save,
    Undo,
    Memory(text_editor::Action),
    SaveMemory,
    // what holds at once
    RoutineOn(usize, bool),
    Model(bool),
    Mode(Mode),
    Web(bool),
    Browser(bool),
    Mail(bool),
    SendTo(String),
    AddSendTo,
    Forget(Rule),
    Talks(bool),
    DeleteSkill(String),
    OpenFolder,
    Delete(bool),
    ReallyDelete,
}

/// An agent as its files say.
pub struct Seen {
    pub bot: Bot,
    pub asks: Vec<Waiting>,
    /// What it has done and said, the latest first.
    pub done: Vec<Meta>,
    next: Option<String>,
    state: State,
}

impl Seen {
    pub fn working(&self) -> bool {
        self.done.iter().any(|m| m.run.as_ref().is_some_and(|r| r.how == How::Working))
    }

    pub fn news(&self) -> usize {
        self.done.iter().filter(|m| m.run.as_ref().is_some_and(|r| r.news)).count()
    }

    /// The dot beside its name.
    pub fn sign<'a>(&self) -> Option<El<'a>> {
        Some(if !self.asks.is_empty() {
            dot(8.0, warn)
        } else if self.working() {
            dot(8.0, accent)
        } else if self.news() > 0 {
            dot(8.0, good)
        } else if self.bot.paused {
            colored(Icon::Pause, 13, soft_ink).into()
        } else {
            return None;
        })
    }
}

struct RoutineDraft {
    name: String,
    when: String,
    prompt: text_editor::Content,
    on: bool,
}

/// What is written on an agent's page and not yet saved.
struct Draft {
    name: String,
    about: String,
    instructions: text_editor::Content,
    folder: String,
    pulse: String,
    runs: String,
    minutes: String,
    dollars: String,
    routines: Vec<RoutineDraft>,
}

fn when(text: &str) -> Result<When, String> {
    text.parse()
}

impl Draft {
    fn of(b: &Bot) -> Self {
        let routines = b.routines.iter().map(|r| RoutineDraft {
            name: r.name.clone(),
            when: r.when.to_string(),
            prompt: text_editor::Content::with_text(&r.prompt),
            on: r.on,
        });
        Self {
            name: b.name.clone(),
            about: b.about.clone(),
            instructions: text_editor::Content::with_text(&b.instructions),
            folder: b.folder.as_deref().map(paths::short).unwrap_or_default(),
            pulse: b.pulse.as_ref().map(ToString::to_string).unwrap_or_default(),
            runs: b.limits.runs_a_day.to_string(),
            minutes: b.limits.minutes_a_run.to_string(),
            dollars: b.limits.dollars_a_day.map(|d| d.to_string()).unwrap_or_default(),
            routines: routines.collect(),
        }
    }

    /// The agent with what is written here; the rest is as it was.
    fn put(&self, b: &Bot) -> Result<Bot, String> {
        let number = |t: &str, name: &str| t.trim().parse::<u32>().ok().filter(|n| *n > 0).ok_or(format!("{name}: {}", tr("ett heltal behövs", "a whole number is needed")));
        let mut b = b.clone();
        b.name = self.name.trim().into();
        if b.name.is_empty() {
            return Err(tr("agenten behöver ett namn", "the agent needs a name").into());
        }
        b.about = self.about.trim().into();
        b.instructions = self.instructions.text().trim().into();
        b.folder = match self.folder.trim() {
            "" => None,
            f => {
                let f = paths::expand(f);
                if !f.is_dir() {
                    return Err(format!("{}: {}", f.display(), tr("ingen sådan mapp", "no such folder")));
                }
                Some(f.canonicalize().unwrap_or(f))
            }
        };
        b.pulse = match self.pulse.trim() {
            "" => None,
            t => Some(when(t)?),
        };
        b.limits.runs_a_day = number(&self.runs, tr("gånger per dag", "times a day"))?;
        b.limits.minutes_a_run = number(&self.minutes, tr("minuter per gång", "minutes each time"))?;
        b.limits.dollars_a_day = match self.dollars.trim().replace(',', ".") {
            t if t.is_empty() => None,
            t => match t.parse::<f64>() {
                Ok(d) if d.is_finite() && d >= 0.0 => Some(d),
                _ => return Err(format!("{t}: {}", tr("ett belopp behövs", "an amount is needed"))),
            },
        };
        b.routines = self.routines.iter().map(RoutineDraft::routine).collect::<Result<_, _>>()?;
        // Its state goes by the name and the time.
        for (i, r) in b.routines.iter().enumerate() {
            if b.routines[..i].iter().any(|o| o.name == r.name && o.when == r.when) {
                return Err(format!("{}: {}", r.name, tr("finns två gånger", "is there twice")));
            }
        }
        Ok(b)
    }
}

impl RoutineDraft {
    fn routine(&self) -> Result<Routine, String> {
        let (name, prompt) = (self.name.trim().to_string(), self.prompt.text().trim().to_string());
        if name.is_empty() || prompt.is_empty() {
            return Err(tr("en rutin behöver ett namn och en uppgift", "a routine needs a name and a task").into());
        }
        Ok(Routine { when: when(&self.when)?, name, prompt, on: self.on })
    }
}

pub struct Agents {
    pub home: Home,
    pub all: Vec<Seen>,
    pub groups: Groups,
    pub watched: Watched,
    /// Whose browsers are going, the conversations' as "".
    pub browsing: Vec<String>,
    /// There is a browser to use.
    pub can_browse: bool,
    /// Someone that the agent on the screen may write to, until it is added.
    send_to: String,
    /// Those whose files cannot be read, and why.
    broken: Vec<String>,
    pub page: Option<Page>,
    paused: bool,
    /// None: it is not known yet.
    background: Option<bool>,
    task: String,
    draft: Option<Draft>,
    memory: text_editor::Content,
    skills: Vec<Skill>,
    inbox: Vec<(PathBuf, String, String)>,
    deleting: bool,
    /// The list of models is open for this one.
    pub choosing: Option<String>,
}

impl Agents {
    pub fn new() -> Self {
        Self {
            home: Home::default(),
            all: Vec::new(),
            groups: Groups::default(),
            watched: Watched::default(),
            browsing: Vec::new(),
            can_browse: browser::program().is_some(),
            send_to: String::new(),
            broken: Vec::new(),
            page: None,
            paused: false,
            background: None,
            task: String::new(),
            draft: None,
            memory: text_editor::Content::new(),
            skills: Vec::new(),
            inbox: Vec::new(),
            deleting: false,
            choosing: None,
        }
    }

    pub fn get(&self, id: &str) -> Option<&Seen> {
        self.all.iter().find(|s| s.bot.id == id)
    }

    /// The one whose page is on the screen.
    fn here(&self) -> Option<&Seen> {
        match &self.page {
            Some(Page::One(id, _)) => self.get(id),
            _ => None,
        }
    }

    /// Read everything anew. What is written and not saved stays.
    pub fn read(&mut self, metas: &[Meta]) {
        let kept = self.edited();
        let memory_kept = self.memory_edited();
        self.paused = self.home.all_paused();
        self.broken.clear();
        self.all.clear();
        for b in self.home.list() {
            let bot = match b {
                Ok(b) => b,
                Err(e) => {
                    self.broken.push(e);
                    continue;
                }
            };
            self.all.push(Seen {
                asks: self.home.asks(&bot.id),
                done: metas.iter().filter(|m| m.agent.as_ref() == Some(&bot.id)).cloned().collect(),
                next: self.home.next_words(&bot),
                state: self.home.state(&bot.id),
                bot,
            });
        }
        self.browsing = self.all.iter().map(|s| s.bot.id.clone()).filter(|id| browser::is_going(&self.home.browser(id))).collect();
        if browser::is_going(&browser::shared()) {
            self.browsing.push(String::new());
        }
        self.groups.read(&self.home, &mut self.page);
        if matches!(self.page, Some(Page::One(..))) && self.here().is_none() {
            self.page = Some(Page::All);
        }
        let Some(bot) = self.here().map(|s| s.bot.clone()) else { return };
        if !kept {
            self.draft = Some(Draft::of(&bot));
        }
        if !memory_kept {
            self.memory = text_editor::Content::with_text(&self.home.memory(&bot.id));
        }
        self.skills = self.home.skills(&bot.id);
        let zone = |i: &bots::Item| if i.at == 0 { String::new() } else { bots::spoken(i.at) };
        self.inbox = self.home.inbox(&bot.id).into_iter().map(|(p, i)| (p, i.title.clone(), zone(&i))).collect();
    }

    /// Whether something on the page is written and not saved.
    fn edited(&self) -> bool {
        match (&self.draft, self.here()) {
            (Some(d), Some(s)) => d.put(&s.bot).as_ref() != Ok(&s.bot),
            _ => false,
        }
    }

    fn memory_edited(&self) -> bool {
        self.here().is_some_and(|s| self.memory.text().trim() != self.home.memory(&s.bot.id).trim())
    }

    fn change(&self, id: &str, to: impl FnOnce(&mut Bot)) -> Result<(), String> {
        let mut b = self.home.load(id)?;
        to(&mut b);
        self.home.save(&b)
    }
}

/// Says when the files have changed.
pub fn watch() -> Subscription<All> {
    fn changes() -> impl futures::Stream<Item = All> {
        futures::stream::unfold(None::<[Option<SystemTime>; 2]>, |mut seen| async move {
            loop {
                let now = [Home::default().changed(), browser::changed()];
                if seen != Some(now) {
                    seen = Some(now);
                    return Some((say(Message::Look), seen));
                }
                tokio::time::sleep(Duration::from_secs(1)).await;
            }
        })
    }
    Subscription::run(changes)
}

/// Keeps them going for as long as the window is open, unless the background
/// service does.
pub fn keep_going() -> Task<All> {
    let (tx, rx) = mpsc::unbounded_channel();
    let work = async move {
        let home = Home::default();
        let tell = notify::start(home.clone(), move |session| {
            let _ = tx.send(session);
        });
        work::keep_going(home, tell).await;
        All::None
    };
    let opened = futures::stream::unfold(rx, |mut rx| async move { Some((All::Open(rx.recv().await?), rx)) });
    Task::batch([cosmic::task::future(work), Task::stream(opened)])
}

fn ask_background() -> Task<All> {
    cosmic::task::future(async {
        let on = tokio::task::spawn_blocking(background::is_on).await.unwrap_or(false);
        say(Message::BackgroundIs(Ok(on)))
    })
}

fn open_folder(path: &Path) {
    if let Ok(mut child) = std::process::Command::new("xdg-open").arg(path).spawn() {
        std::thread::spawn(move || child.wait());
    }
}

impl App {
    /// Read the conversations and the agents anew.
    pub fn look(&mut self) -> Task<All> {
        self.list();
        self.saw_issue();
        let run = &self.now.session.meta;
        if !run.run.as_ref().is_some_and(|r| r.how == How::Working) {
            return Task::none();
        }
        // It is worked on by someone else, so what is new is in its file.
        let id = run.id.clone();
        match Session::load(&id) {
            Ok(s) => {
                self.now.renew(s);
                self.seen_news();
                if self.now.follow { self.end() } else { Task::none() }
            }
            Err(_) => Task::none(),
        }
    }

    /// What is on the screen is not news any more.
    pub fn seen_news(&mut self) {
        if let Some(r) = &mut self.now.session.meta.run
            && r.news
        {
            r.news = false;
            let _ = self.now.session.save_meta();
            self.agents.home.touch();
        }
    }

    pub fn update_agents(&mut self, message: Message) -> Task<All> {
        let page = self.agents.here().map(|s| s.bot.id.clone());
        let done = match message {
            Message::Look => return self.look(),
            Message::Show(page) => {
                let other = |p: &Option<Page>| if let Some(Page::One(id, _)) = p { Some(id.clone()) } else { None };
                if other(&page) != other(&self.agents.page) {
                    self.agents.draft = None;
                    self.agents.memory = text_editor::Content::new();
                    self.agents.task.clear();
                }
                if page != self.agents.page {
                    self.agents.groups.turned();
                }
                let known = self.agents.background.is_some();
                self.agents.deleting = false;
                self.agents.page = page;
                self.tab = None;
                self.menu = None;
                self.problem = None;
                if self.narrow() {
                    self.close_side();
                }
                self.list();
                self.saw_issue();
                let top = cosmic::iced::widget::operation::snap_to(page_id(), cosmic::iced::widget::scrollable::RelativeOffset::START);
                return Task::batch([top, if known { Task::none() } else { ask_background() }]);
            }
            Message::New(idea) => {
                let bot = ideas::of(idea).unwrap_or_default();
                match self.agents.home.create(bot) {
                    Ok(b) => {
                        self.list();
                        return self.update_agents(Message::Show(Some(Page::One(b.id, Part::Settings))));
                    }
                    Err(e) => Err(e),
                }
            }
            Message::Talk(id) => {
                let new = self.agents.home.load(&id).and_then(|b| Ok((self.agents.home.place(&b)?, b)));
                match new {
                    Ok((folder, b)) => {
                        let choice = b.choice.or_else(|| self.config.choice.clone()).unwrap_or_else(|| self.choice().clone());
                        let mut s = Session::new(folder, choice, b.mode);
                        s.meta.agent = Some(id);
                        return self.show(Live::new(s));
                    }
                    Err(e) => Err(e),
                }
            }
            Message::Task(t) => {
                self.agents.task = t;
                Ok(())
            }
            Message::Tell(id) => {
                let task = self.agents.task.trim().to_string();
                if task.is_empty() {
                    return Task::none();
                }
                let title: String = task.lines().next().unwrap_or_default().chars().take(60).collect();
                self.agents.home.tell(&id, &title, &task).map(|()| self.agents.task.clear())
            }
            Message::Run(i) => match self.agents.here().and_then(|s| Some((s.bot.id.clone(), s.bot.routines.get(i)?.clone()))) {
                Some((id, r)) => {
                    let told = self.agents.home.tell(&id, &r.name, &r.prompt);
                    if told.is_ok() {
                        self.agents.page = Some(Page::One(id, Part::Activity));
                    }
                    told
                }
                None => Ok(()),
            },
            Message::Pause(id, on) => self.agents.change(&id, |b| b.paused = on),
            Message::PauseAll(on) => self.agents.home.pause_all(on),
            Message::Stop(id) => self.agents.home.stop(&id),
            Message::Answer(id, ask, choice) => self.agents.home.answer(&id, &ask, choice),
            Message::Drop(path) => {
                let _ = std::fs::remove_file(path);
                self.agents.home.touch();
                Ok(())
            }
            Message::Background(on) => {
                self.agents.background = Some(on);
                return cosmic::task::future(async move {
                    let done = tokio::task::spawn_blocking(move || background::set(on)).await;
                    say(Message::BackgroundIs(done.unwrap_or_else(|e| Err(e.to_string())).map(|()| on)))
                });
            }
            Message::BackgroundIs(Ok(on)) => {
                self.agents.background = Some(on);
                Ok(())
            }
            Message::BackgroundIs(Err(e)) => {
                self.problem = Some(e);
                return ask_background();
            }

            Message::Save => {
                let new = match (&self.agents.draft, &page) {
                    (Some(d), Some(id)) => self.agents.home.load(id).and_then(|b| d.put(&b)),
                    _ => return Task::none(),
                };
                match new.and_then(|b| self.agents.home.save(&b)) {
                    Ok(()) => {
                        self.agents.draft = None;
                        self.problem = None;
                        self.list();
                        return self.toast(tr("Sparat.", "Saved."));
                    }
                    Err(e) => Err(e),
                }
            }
            Message::Undo => {
                self.agents.draft = None;
                Ok(())
            }
            Message::Memory(a) => {
                self.agents.memory.perform(a);
                return Task::none();
            }
            Message::SaveMemory => match &page {
                Some(id) => self.agents.home.remember(id, &self.agents.memory.text()),
                None => Ok(()),
            },
            Message::Model(own) => {
                let Some(id) = page else { return Task::none() };
                if own {
                    self.agents.choosing = Some(id);
                    return self.update_picker(true);
                }
                self.agents.change(&id, |b| b.choice = None)
            }
            Message::RoutineOn(i, on) => {
                if let Some(r) = self.agents.draft.as_mut().and_then(|d| d.routines.get_mut(i)) {
                    r.on = on;
                }
                // One that has not been saved is only on the screen.
                match (&page, self.agents.here().is_some_and(|s| i < s.bot.routines.len())) {
                    (Some(id), true) => self.agents.change(id, |b| {
                        if let Some(r) = b.routines.get_mut(i) {
                            r.on = on;
                        }
                    }),
                    _ => Ok(()),
                }
            }
            Message::Mode(m) => self.of_page(page, |b| b.mode = m),
            Message::Web(on) => self.of_page(page, |b| {
                b.allow.retain(|r| *r != Rule::Web);
                if on {
                    b.allow.push(Rule::Web);
                }
            }),
            Message::Browser(on) => self.of_page(page, |b| {
                b.allow.retain(|r| *r != Rule::Browser);
                if on {
                    b.allow.push(Rule::Browser);
                }
            }),
            Message::Mail(on) => self.of_page(page, |b| {
                b.allow.retain(|r| *r != Rule::Mail);
                if on {
                    b.allow.push(Rule::Mail);
                }
            }),
            Message::SendTo(t) => {
                self.agents.send_to = t;
                Ok(())
            }
            Message::AddSendTo => match mail::address(&self.agents.send_to) {
                Ok(to) => {
                    self.agents.send_to.clear();
                    let rule = Rule::Send(to);
                    self.of_page(page, |b| {
                        if !b.allow.contains(&rule) {
                            b.allow.push(rule);
                        }
                    })
                }
                Err(e) => return self.toast(e),
            },
            Message::Forget(rule) => self.of_page(page, |b| b.allow.retain(|r| *r != rule)),
            Message::Talks(on) => self.of_page(page, |b| b.talks = on),
            Message::DeleteSkill(name) => page.map_or(Ok(()), |id| self.agents.home.delete_skill(&id, &name)),
            Message::OpenFolder => {
                if let Some(folder) = self.agents.here().and_then(|s| self.agents.home.place(&s.bot).ok()) {
                    open_folder(&folder);
                }
                return Task::none();
            }
            Message::Delete(ask) => {
                self.agents.deleting = ask;
                return Task::none();
            }
            Message::ReallyDelete => {
                let Some(id) = page else { return Task::none() };
                if self.agents.here().is_some_and(Seen::working) {
                    return self.toast(tr("Den arbetar just nu. Stoppa den först.", "It is working right now. Stop it first."));
                }
                // Its conversations go with it.
                self.others.retain(|_, l| l.session.meta.agent.as_ref() != Some(&id));
                let on_screen = self.now.session.meta.agent.as_ref() == Some(&id);
                self.agents.page = Some(Page::All);
                self.agents.draft = None;
                if let Err(e) = self.agents.home.delete(&id) {
                    self.problem = Some(e);
                }
                self.list();
                if on_screen {
                    let t = self.new_chat(None);
                    self.others.retain(|_, l| l.session.meta.agent.as_ref() != Some(&id));
                    self.agents.page = Some(Page::All);
                    return t;
                }
                return Task::none();
            }
            Message::Browse => {
                return cosmic::task::future(async {
                    match pick(tr("Välj en mapp", "Choose a folder"), true).await {
                        Ok(f) => f.first().map_or(All::None, |f| say(Message::Folder(paths::short(f)))),
                        Err(e) => All::Toast(e),
                    }
                });
            }
            other => {
                if let Some(d) = &mut self.agents.draft {
                    write(d, other);
                }
                return Task::none();
            }
        };
        if let Err(e) = done {
            self.problem = Some(e);
        }
        self.list();
        Task::none()
    }

    fn of_page(&self, page: Option<String>, to: impl FnOnce(&mut Bot)) -> Result<(), String> {
        page.map_or(Ok(()), |id| self.agents.change(&id, to))
    }
}

impl From<Message> for All {
    fn from(m: Message) -> All {
        All::Agents(m)
    }
}

/// What is written on the page.
fn write(d: &mut Draft, m: Message) {
    let routines = &mut d.routines;
    match m {
        Message::Name(t) => d.name = t,
        Message::About(t) => d.about = t,
        Message::Instructions(a) => d.instructions.perform(a),
        Message::Folder(t) => d.folder = t,
        Message::Pulse(t) => d.pulse = t,
        Message::Runs(t) => d.runs = t,
        Message::Minutes(t) => d.minutes = t,
        Message::Dollars(t) => d.dollars = t,
        Message::RoutineName(i, t) => {
            if let Some(r) = routines.get_mut(i) {
                r.name = t;
            }
        }
        Message::RoutineWhen(i, t) => {
            if let Some(r) = routines.get_mut(i) {
                r.when = t;
            }
        }
        Message::RoutinePrompt(i, a) => {
            if let Some(r) = routines.get_mut(i) {
                r.prompt.perform(a);
            }
        }
        Message::AddRoutine => routines.push(RoutineDraft {
            name: String::new(),
            when: tr("vardagar 08:00", "weekdays 08:00").into(),
            prompt: text_editor::Content::new(),
            on: true,
        }),
        Message::RemoveRoutine(i) if i < routines.len() => {
            routines.remove(i);
        }
        _ => {}
    }
}

// --- how it looks -----------------------------------------------------------------

pub fn say(m: Message) -> All {
    All::Agents(m)
}

fn go(id: &str, part: Part) -> All {
    say(Message::Show(Some(Page::One(id.into(), part))))
}

pub fn about<'a>(t: impl Into<std::borrow::Cow<'a, str>> + 'a) -> El<'a> {
    soft(t).wrapping(Wrapping::WordOrGlyph).width(Length::Fill).into()
}

pub fn named<'a>(name: &'a str, field: impl Into<El<'a>>) -> El<'a> {
    column![soft(name), field.into()].spacing(4).width(Length::Fill).into()
}

pub fn field<'a, M: Into<All>>(hint: &'a str, value: &'a str, to: impl Fn(String) -> M + 'a) -> El<'a> {
    text_input::text_input(hint, value).on_input(move |t| to(t).into()).width(Length::Fill).into()
}

pub fn area<'a, M: Into<All>>(content: &'a text_editor::Content, hint: &'a str, least: f32, to: impl Fn(text_editor::Action) -> M + 'a) -> El<'a> {
    lines(content, hint, least, to, None)
}

/// One that is sent with Enter; Shift Enter is a new line.
pub fn writing<'a, M: Into<All>>(content: &'a text_editor::Content, hint: &'a str, least: f32, to: impl Fn(text_editor::Action) -> M + 'a, send: M) -> El<'a> {
    lines(content, hint, least, to, Some(send.into()))
}

fn lines<'a, M: Into<All>>(content: &'a text_editor::Content, hint: &'a str, least: f32, to: impl Fn(text_editor::Action) -> M + 'a, send: Option<All>) -> El<'a> {
    TextEditor::new(content)
        .placeholder(hint)
        .on_action(move |a| to(a).into())
        .key_binding(move |k| match (&k.key, &send) {
            (Key::Named(Named::Enter), Some(send)) if matches!(k.status, text_editor::Status::Focused { .. }) && !k.modifiers.shift() => {
                Some(text_editor::Binding::Custom(send.clone()))
            }
            // The window's own.
            (Key::Named(Named::Escape), _) => None,
            _ => text_editor::Binding::from_key_press(k),
        })
        .padding(12)
        .size(14)
        .min_height(least)
        .max_height(340)
        .style(|t, status| text_editor::Style {
            background: Background::Color(shade(t, 0.05)),
            border: Border {
                radius: 10.0.into(),
                width: 1.0,
                color: if matches!(status, text_editor::Status::Focused { .. }) { accent(t) } else { hair(t) },
            },
            placeholder: shade(t, 0.5),
            value: ink(t),
            selection: Color { a: 0.35, ..accent(t) },
        })
        .into()
}

pub fn switch<'a, M: Into<All>>(name: &'a str, words: impl Into<std::borrow::Cow<'a, str>> + 'a, on: bool, to: impl Fn(bool) -> M + 'a) -> El<'a> {
    row![
        column![text::heading(name), about(words)].spacing(2).width(Length::Fill),
        toggler(on).on_toggle(move |v| to(v).into()),
    ]
    .spacing(14)
    .align_y(Alignment::Center)
    .into()
}

/// What it is doing, or does next.
fn status(a: &App, s: &Seen) -> String {
    let (runs, most) = (s.state.runs, s.bot.limits.runs_a_day);
    if !s.asks.is_empty() {
        tr("Väntar på ditt svar", "Waits for your answer").into()
    } else if s.working() {
        tr("Arbetar nu", "Works right now").into()
    } else if s.bot.paused || a.agents.paused {
        tr("Pausad", "Paused").into()
    } else if runs >= most {
        tr("Dagens gräns är nådd", "Today's limit is reached").into()
    } else {
        s.next.clone().unwrap_or_else(|| tr("Väntar på en uppgift", "Waits for a task").into())
    }
}

pub fn title(a: &App) -> Option<&str> {
    match a.agents.page.as_ref()? {
        Page::All => Some(tr("Agenter", "Agents")),
        Page::One(id, _) => a.agents.get(id).map(|s| s.bot.name.as_str()),
        Page::Browser(of) => Some(crate::browser::title(a, of)),
        Page::Changes | Page::File(_) => Some(tr("Ändringar", "Changes")),
        page => groups::title(a, page),
    }
}

pub fn view<'a>(a: &'a App, page: &'a Page) -> El<'a> {
    if let Page::Browser(of) = page {
        return crate::browser::view(a, of);
    }
    let mut all = column![].spacing(12).width(Length::Fill);
    if let Some(p) = &a.problem {
        all = all.push(container(painted(text::body(p.as_str()), in_bad).wrapping(Wrapping::WordOrGlyph)).padding([4, 2]));
    }
    all = match page {
        Page::All => everyone(a, all),
        Page::One(id, part) => match a.agents.get(id) {
            Some(s) => one_of_them(a, s, *part, all),
            None => all,
        },
        Page::Changes | Page::File(_) => crate::repo::view(a, page, all),
        page => groups::view(a, page, all),
    };
    let page_of = scrollable(container(container(all).padding(28).max_width(816)).center_x(Length::Fill)).id(page_id()).width(Length::Fill).height(Length::Fill);
    column![page_of, unsaved(a, page).unwrap_or_else(|| space::vertical().height(0).into())].into()
}

fn page_id() -> cosmic::widget::Id {
    cosmic::widget::Id::new("agents")
}

pub type Lines<'a> = cosmic::iced::widget::Column<'a, All, cosmic::Theme, cosmic::Renderer>;

fn everyone<'a>(a: &'a App, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents;
    all = all.push(text::title3(tr("Agenter", "Agents"))).push(about(tr(
        "De har egna uppgifter, tider, minne och färdigheter, och arbetar medan du gör annat. När de behöver ditt ja frågar de.",
        "They have tasks, times, a memory and skills of their own, and work while you do other things. When they need your yes, they ask.",
    )));
    for e in &g.broken {
        all = all.push(card(row![colored(Icon::Alert, 18, bad), text::body(e.as_str()).wrapping(Wrapping::WordOrGlyph).width(Length::Fill)].spacing(10)));
    }
    for s in &g.all {
        for w in &s.asks {
            all = all.push(waiting(s, w));
        }
    }
    for s in &g.all {
        let mut name = row![text::heading(s.bot.name.as_str())].spacing(8).align_y(Alignment::Center);
        if let Some(sign) = s.sign() {
            name = name.push(sign);
        }
        if s.news() > 0 {
            name = name.push(painted(text::caption(format!("{} {}", s.news(), tr("nya", "new"))), in_good));
        }
        let words = column![name, one(text::body(s.bot.about.as_str())), one(soft(status(a, s)))].spacing(2).width(Length::Fill);
        let inside = row![agent_face(&s.bot.name, 42.0), words, icon(Icon::Right, 16)].spacing(14).align_y(Alignment::Center);
        let look = Look { rest: raised, over: |t| shade(t, 0.12), ink, radius: 14.0 };
        all = all.push(press(inside, look, go(&s.bot.id, Part::Activity)).padding([12, 16]).width(Length::Fill));
    }
    if !g.all.is_empty() {
        all = all.push(card(
            column![
                switch(
                    tr("Arbeta även när fönstret är stängt", "Work also when the window is closed"),
                    tr("En liten tjänst i din inloggning håller dem igång.", "A small service in your login keeps them going."),
                    g.background == Some(true),
                    Message::Background,
                ),
                switch(
                    tr("Pausa alla", "Pause all"),
                    tr("Ingen vaknar av sig själv förrän du slår av det här.", "Nobody wakes by itself until you turn this off."),
                    g.paused,
                    Message::PauseAll,
                ),
            ]
            .spacing(14),
        ));
    }
    all = all.push(container(text::heading(tr("Skapa en agent", "Make an agent"))).padding([10, 2, 0, 2]));
    let columns = if a.width < 760.0 { 1 } else { 2 };
    for some in ideas::NAMES.chunks(columns) {
        let mut line = row![].spacing(10);
        for id in some {
            let b = ideas::of(id).unwrap_or_default();
            let i = match *id {
                "brief" => Icon::Globe,
                "keeper" => Icon::Shield,
                "project" => Icon::Folder,
                "research" => Icon::Search,
                _ => Icon::Plus,
            };
            let what = if b.about.is_empty() { tr("Bestäm allt själv", "Decide everything yourself").into() } else { b.about.clone() };
            let inside = row![colored(i, 18, accent), column![text::heading(b.name), soft(what)].spacing(3).width(Length::Fill)].spacing(12);
            let look = Look { rest: raised, over: |t| shade(t, 0.12), ink, radius: 14.0 };
            line = line.push(press(inside, look, say(Message::New(id))).padding([13, 15]).width(Length::FillPortion(1)).height(80));
        }
        if some.len() < columns {
            line = line.push(space::horizontal().width(Length::FillPortion(1)));
        }
        all = all.push(line);
    }
    all
}

/// An agent wants to do something.
pub fn waiting<'a>(s: &'a Seen, w: &'a Waiting) -> El<'a> {
    let answer = |c| say(Message::Answer(s.bot.id.clone(), w.id.clone(), c));
    let what = match w.tool.kind {
        Kind::Edit => tr("vill ändra en fil", "wants to change a file"),
        Kind::Run => tr("vill köra ett kommando", "wants to run a command"),
        Kind::Web if w.tool.name == STEPS => tr("vill använda webbläsaren", "wants to use the browser"),
        Kind::Web => tr("vill hämta en sida", "wants to fetch a page"),
        Kind::Mail => tr("vill använda e-posten", "wants to use the mail"),
        Kind::Send => tr("vill skicka ett brev", "wants to send a letter"),
        Kind::Read | Kind::Search => tr("vill läsa det här", "wants to read this"),
        _ => tr("vill göra det här", "wants to do this"),
    };
    let head = row![
        colored(picture(w.tool.kind), 17, warn),
        text::heading(format!("{} {what}", s.bot.name)),
        one(soft(w.tool.name.as_str())).width(Length::Fill),
        soft(session::ago(w.since)),
    ]
    .spacing(10)
    .align_y(Alignment::Center);
    let detail: El = match &w.diff {
        Some(d) => column![one_end(soft(w.tool.title.as_str())), changes(d, Some(240.0))].spacing(6).into(),
        None => container(scrollable(container(mono(w.detail.as_str())).padding([10, 14]).width(Length::Fill)))
            .max_height(180)
            .width(Length::Fill)
            .class(filled(|t| shade(t, 0.06), 10.0))
            .into(),
    };
    let mut buttons = row![word(Some(Icon::Check), tr("Tillåt", "Allow"), PRIMARY, answer(event::Choice::Once))].spacing(8).align_y(Alignment::Center);
    if let Some(rule) = &w.always {
        let button = word(None, tr("Tillåt alltid", "Always allow"), NORMAL, answer(event::Choice::Always));
        buttons = buttons.push(button).push(one(soft(rule.words())).width(Length::Fill));
    } else {
        buttons = buttons.push(space::horizontal().width(Length::Fill));
    }
    buttons = buttons.push(word(None, tr("Neka", "Deny"), DANGER, answer(event::Choice::Deny)));
    container(column![head, detail, buttons].spacing(11))
        .padding(14)
        .width(Length::Fill)
        .class(lined(raised, |t| Color { a: 0.55, ..warn(t) }, 16.0))
        .into()
}

/// Under a run that goes on: nobody else can write in it.
pub fn under(a: &App) -> Option<El<'_>> {
    let m = &a.now.session.meta;
    if !m.run.as_ref().is_some_and(|r| r.how == How::Working) {
        return None;
    }
    let s = a.agents.get(m.agent.as_ref()?)?;
    let mut all = column![].spacing(8);
    for w in s.asks.iter().filter(|w| w.session == m.id) {
        all = all.push(waiting(s, w));
    }
    let line = row![
        dot(8.0, accent),
        text::body(format!("{} {}", s.bot.name, tr("arbetar. Du kan fortsätta samtalet när den är klar.", "is working. You can go on with it when it is done.")))
            .wrapping(Wrapping::WordOrGlyph)
            .width(Length::Fill),
        word(Some(Icon::Stop), tr("Stoppa", "Stop"), NORMAL, say(Message::Stop(s.bot.id.clone()))),
    ];
    Some(all.push(card(line.spacing(12).align_y(Alignment::Center))).into())
}

fn one_of_them<'a>(a: &'a App, s: &'a Seen, part: Part, mut all: Lines<'a>) -> Lines<'a> {
    let b = &s.bot;
    let id = || b.id.clone();
    let mut buttons = row![word(Some(Icon::Pencil), tr("Prata", "Talk"), PRIMARY, say(Message::Talk(id())))].spacing(8).align_y(Alignment::Center);
    if a.agents.can_browse {
        buttons = buttons.push(crate::browser::button(&b.id, None));
    }
    if s.working() {
        buttons = buttons.push(word(Some(Icon::Stop), tr("Stoppa", "Stop"), DANGER, say(Message::Stop(id()))));
    }
    buttons = buttons.push(if b.paused {
        word(Some(Icon::Play), tr("Väck", "Resume"), LIT, say(Message::Pause(id(), false)))
    } else {
        word(Some(Icon::Pause), tr("Pausa", "Pause"), NORMAL, say(Message::Pause(id(), true)))
    });
    let mut state = row![].spacing(7).align_y(Alignment::Center);
    if let Some(sign) = s.sign() {
        state = state.push(sign);
    }
    let words = column![text::title3(b.name.as_str()), one(text::body(b.about.as_str())), state.push(one(soft(status(a, s))))].spacing(3).width(Length::Fill);
    let small = a.width < 700.0;
    let top = row![agent_face(&b.name, 56.0), words].spacing(16).align_y(Alignment::Center);
    all = if small { all.push(top).push(buttons) } else { all.push(top.push(buttons)) };
    for w in &s.asks {
        all = all.push(waiting(s, w));
    }
    let mut parts = row![].spacing(6);
    for p in Part::ALL {
        let (i, name) = p.name();
        let mut inside = row![icon(i, 15)].spacing(7).height(Length::Fill).align_y(Alignment::Center);
        if !small || p == part {
            inside = inside.push(text::body(name));
        }
        parts = parts.push(press(inside, if p == part { CHOSEN } else { QUIET }, go(&b.id, p)).padding([0, 12]).height(34));
    }
    all = all.push(parts);
    let Some(d) = &a.agents.draft else { return all };
    match part {
        Part::Activity => activity(a, s, all),
        Part::Routines => routines(s, d, all),
        Part::Memory => memory(a, all),
        Part::Settings => settings(a, s, d, all),
    }
}

/// What is written and not saved: always in sight.
fn unsaved<'a>(a: &'a App, page: &Page) -> Option<El<'a>> {
    let (Page::One(_, Part::Routines | Part::Settings), Some(d), Some(s)) = (page, &a.agents.draft, a.agents.here()) else { return None };
    if !a.agents.edited() {
        return None;
    }
    let wrong = d.put(&s.bot).err();
    let ready = wrong.is_none();
    let words = match wrong {
        Some(e) => painted(text::caption(e), in_bad).wrapping(Wrapping::WordOrGlyph),
        None => soft(tr("Det du har ändrat är inte sparat.", "What you have changed is not saved.")),
    };
    let line = row![
        words.width(Length::Fill),
        word(None, tr("Ångra", "Undo"), NORMAL, say(Message::Undo)),
        word(Some(Icon::Check), tr("Spara", "Save"), PRIMARY, ready.then(|| say(Message::Save))),
    ];
    let bar = container(line.spacing(10).align_y(Alignment::Center)).padding([10, 14]).class(lined(raised, |t| Color { a: 0.5, ..accent(t) }, 14.0));
    Some(container(container(bar).max_width(760)).padding([8, 28, 14, 28]).center_x(Length::Fill).into())
}

fn activity<'a>(a: &'a App, s: &'a Seen, mut all: Lines<'a>) -> Lines<'a> {
    let id = s.bot.id.clone();
    let task = text_input::text_input(tr("Ge den en uppgift nu", "Give it a task now"), a.agents.task.as_str())
        .on_input(|t| say(Message::Task(t)))
        .on_submit(move |_| say(Message::Tell(id.clone())))
        .width(Length::Fill);
    let send = (!a.agents.task.trim().is_empty()).then(|| say(Message::Tell(s.bot.id.clone())));
    all = all.push(row![task, word(Some(Icon::Up), tr("Skicka", "Send"), PRIMARY, send)].spacing(8).align_y(Alignment::Center));
    for (path, title, at) in &a.agents.inbox {
        all = all.push(
            row![
                colored(Icon::Clock, 15, soft_ink),
                one(text::body(title.as_str())).width(Length::Fill),
                soft(if at.is_empty() { tr("på tur", "in turn").into() } else { at.clone() }),
                sign(Icon::Cross, tr("Ta bort", "Remove"), QUIET, say(Message::Drop(path.clone()))),
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .padding([0, 12]),
        );
    }
    if s.done.is_empty() {
        all = all.push(container(about(tr("Här syns allt den gör. Än har den inte gjort något.", "Everything it does is seen here. It has not done anything yet."))).padding([10, 4]));
    }
    let mut list = column![].spacing(2);
    for m in s.done.iter().take(60) {
        list = list.push(run(m));
    }
    all = all.push(list);
    let u = &s.state;
    let mut parts = vec![format!("{}: {} {} {}", tr("I dag", "Today"), u.runs, tr("av", "of"), s.bot.limits.runs_a_day)];
    if u.tokens > 0 {
        parts.push(format!("{} {}", words::count(u.tokens), tr("token", "tokens")));
    }
    if u.dollars > 0.0 {
        parts.push(words::money(u.dollars));
    }
    all.push(container(soft(parts.join("  ·  "))).padding([4, 12]))
}

/// Something that it has done, or a conversation with it.
fn run(m: &Meta) -> El<'_> {
    let (mark, gist): (El, &str) = match &m.run {
        None => (colored(Icon::Person, 14, soft_ink).into(), tr("Samtal", "Conversation")),
        Some(r) => {
            let mark = match r.how {
                How::Working => dot(8.0, accent),
                How::Failed => colored(Icon::Alert, 14, bad).into(),
                How::Quiet => dot(6.0, |t| shade(t, 0.3)),
                How::Done => colored(Icon::Check, 14, good).into(),
            };
            let gist = match r.how {
                How::Working => tr("Arbetar…", "Working…"),
                How::Quiet => tr("Inget att berätta", "Nothing to tell"),
                _ => r.gist.lines().map(|l| l.trim_start_matches(['#', '*', ' '])).find(|l| !l.is_empty()).unwrap_or_default(),
            };
            (mark, gist)
        }
    };
    // Marks of markdown are only in the way on one line.
    let gist = gist.replace("**", "").replace('`', "");
    let news = m.run.as_ref().is_some_and(|r| r.news);
    let title = text::body(m.title.as_str());
    let title = if news { title.font(cosmic::font::semibold()) } else { title };
    let mut end = row![soft(session::ago(m.updated))].spacing(8).align_y(Alignment::Center);
    if news {
        end = end.push(dot(8.0, good));
    }
    let inside = row![container(mark).center(18), column![one(title), one(soft(gist))].width(Length::Fill), end].spacing(12).align_y(Alignment::Center);
    press(inside, QUIET, All::Open(m.id.clone())).padding([8, 12]).width(Length::Fill).into()
}

/// The time as it is understood, or what is wrong with it.
fn understood<'a>(t: &str) -> El<'a> {
    match when(t) {
        Ok(w) => soft(w.words()).into(),
        Err(e) => painted(text::caption(e), in_bad).wrapping(Wrapping::WordOrGlyph).into(),
    }
}

fn routines<'a>(s: &'a Seen, d: &'a Draft, mut all: Lines<'a>) -> Lines<'a> {
    all = all.push(about(tr(
        "Skriv tiden som du säger den: ”varje dag 07:00”, ”vardagar 8:30”, ”var 30:e minut”, ”2027-01-15 12:00”, eller som i cron.",
        "Write the time as you would say it: \"daily 07:00\", \"weekdays 8:30\", \"every 30m\", \"2027-01-15 12:00\", or as in cron.",
    )));
    for (i, r) in d.routines.iter().enumerate() {
        let saved = s.bot.routines.get(i).is_some_and(|o| r.routine().as_ref() == Ok(o));
        let head = row![
            container(field(tr("Namn", "Name"), &r.name, move |t| Message::RoutineName(i, t))).width(Length::FillPortion(3)),
            container(field("daily 07:00", &r.when, move |t| Message::RoutineWhen(i, t))).width(Length::FillPortion(2)),
            toggler(r.on).on_toggle(move |on| say(Message::RoutineOn(i, on))),
        ]
        .spacing(10)
        .align_y(Alignment::Center);
        let foot = row![
            container(understood(&r.when)).width(Length::Fill),
            word(Some(Icon::Play), tr("Kör nu", "Run now"), QUIET, saved.then(|| say(Message::Run(i)))),
            sign(Icon::Trash, tr("Ta bort rutinen", "Remove the routine"), QUIET, say(Message::RemoveRoutine(i))),
        ]
        .spacing(6)
        .align_y(Alignment::Center);
        let prompt = area(&r.prompt, tr("Vad ska den göra?", "What is it to do?"), 70.0, move |x| Message::RoutinePrompt(i, x));
        all = all.push(card(column![head, prompt, foot].spacing(10)));
    }
    all = all.push(row![word(Some(Icon::Plus), tr("Ny rutin", "New routine"), NORMAL, say(Message::AddRoutine))]);
    let pulse: El = if d.pulse.trim().is_empty() {
        soft(tr("Av: den vaknar bara för rutiner och uppgifter.", "Off: it wakes only for routines and tasks.")).into()
    } else {
        understood(&d.pulse)
    };
    all.push(card(
        column![
            text::heading(tr("Vakna av sig själv", "Wake by itself")),
            about(tr(
                "Då ser den själv efter vad som är bra att göra härnäst. Lämna tomt om du inte vill det.",
                "It then sees for itself what is useful to do next. Leave it empty if you do not want that.",
            )),
            container(field("every 2h", &d.pulse, Message::Pulse)).max_width(260),
            pulse,
        ]
        .spacing(8),
    ))
}

fn memory<'a>(a: &'a App, mut all: Lines<'a>) -> Lines<'a> {
    let g = &a.agents;
    let long = g.memory.text().trim().chars().count();
    let count = format!("{long} / {MEMORY}");
    let count = if long > MEMORY { painted(text::caption(count), in_bad) } else { soft(count) };
    let save = (g.memory_edited() && long <= MEMORY).then(|| say(Message::SaveMemory));
    all = all.push(card(
        column![
            row![text::heading(tr("Minne", "Memory")).width(Length::Fill), count].align_y(Alignment::Center),
            about(tr(
                "Läses varje gång den vaknar. Den skriver här själv, och du kan ändra eller stryka vad du vill.",
                "Read every time it wakes. It writes here by itself, and you can change or strike what you like.",
            )),
            area(&g.memory, tr("Tomt än så länge", "Empty so far"), 160.0, Message::Memory),
            row![word(None, tr("Spara", "Save"), PRIMARY, save)],
        ]
        .spacing(10),
    ));
    let mut list = column![
        text::heading(tr("Färdigheter", "Skills")),
        about(tr(
            "Sådant den har lärt sig göra. Egna kan läggas i ~/.config/loriner/skills/NAMN/SKILL.md och gäller då alla agenter.",
            "What it has learnt to do. Your own can be put in ~/.config/loriner/skills/NAME/SKILL.md, and are then for every agent.",
        )),
    ]
    .spacing(8);
    for s in &g.skills {
        let mut line = row![
            colored(Icon::Wrench, 15, soft_ink),
            column![text::body(s.name.as_str()), one(soft(s.about.as_str()))].width(Length::Fill),
        ]
        .spacing(12)
        .align_y(Alignment::Center);
        line = if s.shared {
            line.push(soft(tr("för alla", "for all")))
        } else {
            line.push(sign(Icon::Trash, tr("Ta bort", "Remove"), QUIET, say(Message::DeleteSkill(s.name.clone()))))
        };
        list = list.push(line);
    }
    if g.skills.is_empty() {
        list = list.push(soft(tr("Inga än.", "None yet.")));
    }
    all.push(card(list)).push(row![word(Some(Icon::Folder), tr("Öppna dess mapp", "Open its folder"), NORMAL, say(Message::OpenFolder))])
}

fn settings<'a>(a: &'a App, s: &'a Seen, d: &'a Draft, mut all: Lines<'a>) -> Lines<'a> {
    let b = &s.bot;
    all = all.push(card(
        column![
            named(tr("Namn", "Name"), field("", &d.name, Message::Name)),
            named(tr("Kort om den", "Briefly about it"), field("", &d.about, Message::About)),
            named(
                tr("Vad du vill att den gör, och hur", "What you want it to do, and how"),
                area(&d.instructions, tr("T.ex. Håll koll på … och säg till när …", "E.g. Keep an eye on … and tell me when …"), 130.0, Message::Instructions),
            ),
        ]
        .spacing(12),
    ));

    let model = match &b.choice {
        Some(c) => choice_words(a, c),
        None => format!("{} ({})", tr("Den som är vald i appen", "The one chosen in the app"), a.config.choice.as_ref().map_or("–".into(), |c| choice_words(a, c))),
    };
    let mut models = row![press(row![icon(Icon::Spark, 14), one(text::body(model)), icon(Icon::Down, 12)].spacing(8).align_y(Alignment::Center), CHIP, say(Message::Model(true))).padding([8, 12])]
        .spacing(8)
        .align_y(Alignment::Center);
    if b.choice.is_some() {
        models = models.push(word(None, tr("Använd appens", "Use the app's"), QUIET, say(Message::Model(false))));
    }
    let folder = row![field(tr("En egen mapp", "A folder of its own"), &d.folder, Message::Folder), sign(Icon::Folder, tr("Bläddra", "Browse"), NORMAL, say(Message::Browse))]
        .spacing(8)
        .align_y(Alignment::Center);
    all = all.push(card(column![named(tr("Modell", "Model"), models), named(tr("Mapp att arbeta i", "Folder to work in"), folder)].spacing(12)));

    let mut modes = row![].spacing(6);
    for m in Mode::ALL {
        let (i, name, _) = mode_words(m);
        let look = if m != b.mode {
            CHIP
        } else if m == Mode::Auto {
            WARY
        } else {
            LIT
        };
        modes = modes.push(press(row![icon(i, 14), text::body(name)].spacing(7).align_y(Alignment::Center), look, say(Message::Mode(m))).padding([7, 11]));
    }
    let mut may = column![
        text::heading(tr("Vad den får göra", "What it may do")),
        modes.wrap(),
        about(mode_words(b.mode).2),
    ]
    .spacing(10);
    if b.mode == Mode::Auto {
        may = may.push(painted(
            text::caption(tr(
                "Ingen tittar på när den arbetar. Något den läser på nätet kan försöka lura den: välj hellre att den frågar.",
                "Nobody watches while it works. Something it reads on the net may try to fool it: better let it ask.",
            )),
            in_warn,
        ).wrapping(Wrapping::WordOrGlyph));
    }
    may = may.push(switch(
        tr("Läsa på internet utan att fråga", "Read on the internet without asking"),
        tr("Gäller sidor på nätet, inte datorns eget nätverk.", "This is for pages on the net, not the computer's own network."),
        b.allow.contains(&Rule::Web),
        Message::Web,
    ));
    may = may.push(switch(
        tr("Använda sin webbläsare utan att fråga", "Use its browser without asking"),
        if a.agents.can_browse {
            tr(
                "Den klickar och skriver på sidor där den är inloggad. Du ser allt, och kan ta över för att logga in.",
                "It clicks and writes on pages where it is signed in. You see everything, and can take over to sign in.",
            )
        } else {
            tr("Installera Chromium eller Chrome, så får den en egen.", "Install Chromium or Chrome, and it gets one of its own.")
        },
        b.allow.contains(&Rule::Browser),
        Message::Browser,
    ));
    let connected = !a.config.mail.is_empty();
    may = may.push(switch(
        tr("Läsa och sortera e-posten utan att fråga", "Read and sort the mail without asking"),
        if connected {
            tr(
                "Den kan söka, läsa, flytta, slänga i papperskorgen och skriva utkast. Innan ett brev skickas frågar den ändå, utom i läget Helt själv.",
                "It can search, read, move, put in the trash and write drafts. It still asks before a letter is sent, except in the mode On its own.",
            )
        } else {
            tr("Anslut Gmail under Inställningar → E-post först.", "Connect Gmail in Settings → Mail first.")
        },
        b.allow.contains(&Rule::Mail),
        Message::Mail,
    ));
    if connected && b.allow.contains(&Rule::Mail) {
        let to = text_input::text_input(tr("adress", "address"), a.agents.send_to.as_str())
            .on_input(|t| say(Message::SendTo(t)))
            .on_submit(|_| say(Message::AddSendTo))
            .width(Length::Fill);
        let add = word(None, tr("Lägg till", "Add"), NORMAL, say(Message::AddSendTo));
        may = may.push(named(
            tr("Får skicka brev utan att fråga till", "May send letters without asking to"),
            row![to, add].spacing(8).align_y(Alignment::Center),
        ));
    }
    may = may.push(switch(
        tr("Skriva till de andra agenterna", "Write to the other agents"),
        tr("Den kan be dem om hjälp. De andra gör bara det som de själva får.", "It can ask them for help. The others do only what they may themselves."),
        b.talks,
        Message::Talks,
    ));
    let rules: Vec<&Rule> = b.allow.iter().filter(|r| ![Rule::Web, Rule::Browser, Rule::Mail].contains(r)).collect();
    if !rules.is_empty() {
        may = may.push(soft(tr("Tillåts alltid", "Always allowed")));
        let mut line = row![].spacing(6);
        for r in rules {
            let inside = row![container(one(text::caption(r.words()).font(cosmic::font::mono()))).max_width(280), icon(Icon::Cross, 11)].spacing(7).align_y(Alignment::Center);
            line = line.push(tip(press(inside, CHIP, say(Message::Forget(r.clone()))), tr("Fråga om det igen", "Ask about it again")));
        }
        may = may.push(line.wrap());
    }
    all = all.push(card(may));

    all = all.push(card(
        column![
            text::heading(tr("Gränser", "Limits")),
            row![
                named(tr("Gånger per dag", "Times a day"), field("24", &d.runs, Message::Runs)),
                named(tr("Minuter per gång", "Minutes each time"), field("30", &d.minutes, Message::Minutes)),
                named(tr("Dollar per dag", "Dollars a day"), field(tr("ingen gräns", "no limit"), &d.dollars, Message::Dollars)),
            ]
            .spacing(10),
            about(tr("Beloppet gäller bara modeller med känt pris.", "The amount is only for models with a known price.")),
        ]
        .spacing(10),
    ));

    let delete: El = if a.agents.deleting {
        row![
            text::body(tr("Agenten, dess minne, filer och samtal försvinner.", "The agent, its memory, files and conversations go away."))
                .wrapping(Wrapping::WordOrGlyph)
                .width(Length::Fill),
            word(None, tr("Ta bort", "Delete"), DANGER, say(Message::ReallyDelete)),
            word(None, tr("Behåll", "Keep"), NORMAL, say(Message::Delete(false))),
        ]
        .spacing(8)
        .align_y(Alignment::Center)
        .into()
    } else {
        row![word(Some(Icon::Trash), tr("Ta bort agenten", "Delete the agent"), DANGER, say(Message::Delete(true)))].into()
    };
    all.push(container(delete).padding([4, 0]))
}

/// The model that was chosen in the list, for the agent it was opened for.
pub fn chose(a: &mut App, id: &str, c: Model) {
    if let Err(e) = a.agents.change(id, |b| b.choice = Some(c)) {
        a.problem = Some(e);
    }
    a.list();
}

/// On the left: who they are and how they are doing.
pub fn beside(a: &App) -> El<'_> {
    let on = |p: &Page| a.tab.is_none() && a.agents.page.as_ref() == Some(p);
    let head = press(
        row![one(soft(tr("Agenter", "Agents")).font(cosmic::font::semibold())).width(Length::Fill), icon(Icon::Right, 13)].align_y(Alignment::Center),
        if on(&Page::All) { CHOSEN } else { QUIET },
        say(Message::Show(Some(Page::All))),
    );
    let mut all = column![head.padding([7, 10]).width(Length::Fill)].spacing(2);
    for s in &a.agents.all {
        let id = &s.bot.id;
        let here = a.tab.is_none()
            && match &a.agents.page {
                Some(Page::One(p, _) | Page::Browser(p)) => p == id,
                Some(_) => false,
                None => a.now.session.meta.agent.as_ref() == Some(id),
            };
        let mut line = row![agent_face(&s.bot.name, 22.0), one(text::body(s.bot.name.as_str())).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        if let Some(sign) = s.sign() {
            line = line.push(sign);
        }
        all = all.push(press(line, if here { CHOSEN } else { QUIET }, go(id, Part::Activity)).padding([6, 10]).width(Length::Fill));
    }
    if a.agents.all.is_empty() {
        all = all.push(
            press(
                row![icon(Icon::Plus, 14), one(text::body(tr("Skapa en agent", "Make an agent"))).width(Length::Fill)].spacing(10).align_y(Alignment::Center),
                QUIET,
                say(Message::Show(Some(Page::All))),
            )
            .padding([7, 10])
            .width(Length::Fill),
        );
    }
    all.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_draft_changes_only_what_is_written() {
        let mut b = ideas::of("brief").unwrap();
        b.id = "a".into();
        let mut d = Draft::of(&b);
        assert_eq!(d.put(&b).as_ref(), Ok(&b));
        // A rule that came meanwhile stays.
        b.allow.push(Rule::Edits);
        write(&mut d, Message::Dollars("0,5".into()));
        write(&mut d, Message::Pulse("every 2h".into()));
        write(&mut d, Message::AddRoutine);
        assert!(d.put(&b).is_err());
        write(&mut d, Message::RemoveRoutine(1));
        write(&mut d, Message::RemoveRoutine(7));
        let new = d.put(&b).unwrap();
        assert_eq!((new.limits.dollars_a_day, new.allow.len(), new.routines.len()), (Some(0.5), 2, 1));
        for (m, back) in [
            (Message::Runs("0".into()), Message::Runs("3".into())),
            (Message::Pulse("ibland".into()), Message::Pulse(String::new())),
            (Message::Folder("/finns/inte".into()), Message::Folder("/tmp".into())),
            (Message::Name(" ".into()), Message::Name("B".into())),
        ] {
            write(&mut d, m);
            assert!(d.put(&b).is_err());
            write(&mut d, back);
            assert!(d.put(&b).is_ok());
        }
    }
}
