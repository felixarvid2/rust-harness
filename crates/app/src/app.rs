//! The window's state and what happens in it. How it looks is in the files
//! beside: side, chat, composer, picker and settings.

use std::{
    borrow::Cow,
    collections::{HashMap, HashSet},
    path::PathBuf,
    time::Duration,
};

use cosmic::{
    ApplicationExt, Element, Task, app,
    iced::{
        Event as Happening, Subscription, event as happenings,
        keyboard::{self, Key, key::Named},
        widget::scrollable::{AbsoluteOffset, Viewport},
    },
    widget::{self, text_editor, toaster::{Toast, Toasts}},
};
use loriner_core::{
    choose,
    config::{Config, KeyFrom, Keys},
    engine::{self, Choice, Source},
    event::{self, Event, Image},
    models::Model,
    paths,
    permission::Mode,
    providers::Provider,
    session::{self, Meta, Session},
    tools,
    wire::Effort,
    words::tr,
};

use crate::{
    agents::{self, Agents},
    browser, chat, composer, groups,
    icons::Icon,
    live::Live,
    picker, settings,
    settings::{Settings, Tab},
    side,
    steady::steady,
    style,
};

pub const APP_ID: &str = "io.github.felixarvid2.Loriner";
/// Below this the list of conversations has the window to itself.
const NARROW: f32 = 820.0;
/// From here there is room for the plan and the files beside the conversation.
const WIDE: f32 = 1120.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Folder,
    Mode,
    Effort,
    Context,
    /// What can be done with a conversation.
    Talk,
}

/// The models of a provider or an agent.
#[derive(Debug, Clone)]
pub enum List {
    Loading,
    Ready(Vec<Model>),
    Failed(String),
}

#[derive(Debug, Clone)]
pub enum Message {
    // the conversation
    Edit(text_editor::Action),
    Send,
    Say(String),
    Stop,
    TakeBack,
    Answer(event::Choice),
    Events(String, u64, Vec<Event>),
    Gone(String, u64),
    Flip(usize),
    Earlier,
    Scrolled(Viewport),
    ToEnd,
    Tick,
    Compact,
    PutBack(String),
    Again,
    /// Before this question: ask whether to go there, and then go.
    Back(Option<usize>),
    ReallyBack(bool),
    Forward,
    /// Another conversation that begins as this one, up to here.
    Branch(usize),
    Later,
    // the list of them
    New(Option<PathBuf>),
    Open(String),
    Delete(Option<String>),
    ReallyDelete(String),
    MoreTalks,
    Rename(String),
    Renamed,
    Pin,
    CopyAll,
    Export,
    // what is chosen for it
    Menu(Option<Menu>),
    Folder(PathBuf),
    FolderText(String),
    Browse,
    Mode(Mode),
    Effort(Effort),
    Picker(bool),
    Search(String),
    More(String),
    Refresh(String),
    Models(String, Result<Vec<Model>, String>),
    Choose(Choice),
    First(Option<Choice>),
    // pictures
    AddImages,
    Paste,
    Images(Vec<Result<(String, Image), String>>),
    DropImage(usize),
    // the window
    Opened,
    Side,
    Panel,
    Copy(String),
    Link(String),
    Escape,
    Shortcut(char),
    Toast(String),
    CloseToast(widget::ToastId),
    ClearProblem,
    Settings(settings::Message),
    ShowSettings(Option<Tab>),
    Agents(agents::Message),
    Groups(groups::Message),
    Hint(crate::hint::Message),
    Find(crate::find::Message),
    Repo(crate::repo::Message),
    Spent(crate::spent::Message),
    Browser(browser::Message),
    Mail(crate::mail::Message),
    None,
}

pub struct App {
    core: app::Core,
    pub config: Config,
    /// The file could not be read, so it must not be written over.
    config_broken: bool,
    pub keys: Keys,
    pub metas: Vec<Meta>,
    /// So many of them are shown.
    pub talks: usize,
    /// The one on the screen, and others that are open.
    pub now: Live,
    pub others: HashMap<String, Live>,
    /// The model on the screen, when it is known.
    pub model: Option<Model>,
    pub menu: Option<Menu>,
    pub folder_text: String,
    pub picker: bool,
    pub search: String,
    pub lists: HashMap<String, List>,
    /// As in the settings; made again when those change.
    pub providers: Vec<Provider>,
    /// Providers that are shown with all of their models.
    pub more: HashSet<String>,
    pub deleting: Option<String>,
    /// The new name of the conversation on the screen, while it is written.
    pub renaming: Option<String>,
    pub hints: crate::hint::Hints,
    pub finding: crate::find::Finding,
    pub repo: crate::repo::Repo,
    pub spent: crate::spent::Spent,
    pub problem: Option<String>,
    pub settings: Settings,
    pub tab: Option<Tab>,
    pub agents: Agents,
    /// None: as there is room.
    side: Option<bool>,
    panel: Option<bool>,
    pub width: f32,
    pub toasts: Toasts<Message>,
}

pub fn editor_id() -> widget::Id {
    widget::Id::new("composer")
}

pub fn search_id() -> widget::Id {
    widget::Id::new("search")
}

pub fn name_id() -> widget::Id {
    widget::Id::new("name")
}

pub fn chat_id() -> widget::Id {
    widget::Id::new("chat")
}

impl App {
    pub fn choice(&self) -> &Choice {
        &self.now.session.meta.choice
    }

    /// Whether anything has been chosen to answer.
    pub fn ready(&self) -> bool {
        !self.choice().engine.is_empty()
    }

    pub fn side_shown(&self) -> bool {
        self.side.unwrap_or(self.width >= NARROW)
    }

    pub fn maximized(&self) -> bool {
        self.core.window.is_maximized || self.core.window.sharp_corners
    }

    pub fn narrow(&self) -> bool {
        self.width < NARROW
    }

    /// The plan and the changed files, when there are any.
    pub fn panel_shown(&self) -> bool {
        let any = !self.now.session.transcript.plan.is_empty() || !self.now.session.changes.is_empty();
        self.tab.is_none() && self.agents.page.is_none() && !self.narrow() && self.panel.unwrap_or(self.width >= WIDE) && any
    }

    pub fn toast(&mut self, text: impl Into<String>) -> Task<Message> {
        self.toasts.push(Toast::new(text.into()))
    }

    pub fn save_config(&mut self) {
        if self.config_broken {
            self.problem = Some(format!(
                "{} {}",
                paths::short(&Config::path()),
                tr("gick inte att läsa och skrivs därför inte över.", "could not be read, and is therefore not written over.")
            ));
        } else if let Err(e) = self.config.save() {
            self.problem = Some(e);
        }
    }

    pub fn live(&mut self, id: &str) -> Option<&mut Live> {
        if self.now.id() == id { Some(&mut self.now) } else { self.others.get_mut(id) }
    }

    pub fn usable(&self, p: &Provider) -> bool {
        match self.keys.source(p) {
            KeyFrom::Saved | KeyFrom::Environment => true,
            KeyFrom::Local => p.id == loriner_core::providers::LOCAL || self.config.providers.contains_key(&p.id),
            KeyFrom::Missing => p.custom,
        }
    }

    pub fn know_providers(&mut self) {
        self.providers = self.config.providers();
    }

    pub fn lists_of_providers(&self) -> impl Iterator<Item = (&Provider, &List)> {
        self.providers.iter().filter(|p| self.usable(p)).filter_map(|p| Some((p, self.lists.get(&p.id)?)))
    }

    /// What the engine needs to reach the chosen model.
    fn source(&mut self) -> Result<Option<Source>, String> {
        choose::source(&self.now.session.meta.choice, &self.config, &self.keys)
    }

    /// Find out the name and the abilities of the chosen model.
    pub fn look_up(&mut self) {
        let c = self.choice().clone();
        self.model = if c.is_agent() {
            let list = self.lists.get(&c.engine);
            list.and_then(|l| if let List::Ready(l) = l { l.iter().find(|m| m.id == c.model).cloned() } else { None })
        } else {
            choose::source(&c, &self.config, &self.keys).ok().flatten().map(|s| s.model)
        };
    }

    pub fn end(&self) -> Task<Message> {
        cosmic::iced::widget::operation::snap_to_end(chat_id())
    }

    pub fn focus(&self) -> Task<Message> {
        cosmic::iced::widget::operation::focus(editor_id())
    }

    fn name_window(&mut self, title: String) -> Task<Message> {
        match self.core.main_window_id() {
            Some(id) => ours(self.set_window_title(title, id)),
            None => Task::none(),
        }
    }

    pub fn show(&mut self, live: Live) -> Task<Message> {
        let mut old = std::mem::replace(&mut self.now, live);
        old.rest();
        if !old.session.is_empty() || !old.editor.is_empty() {
            self.others.insert(old.id().to_string(), old);
        }
        self.now.unseen = false;
        self.now.follow = true;
        self.menu = None;
        self.tab = None;
        self.agents.page = None;
        self.deleting = None;
        self.renaming = None;
        self.hints.close();
        self.repo.here = loriner_core::git::is_repo(&self.now.session.meta.cwd);
        self.problem = None;
        if self.narrow() {
            self.side = None;
        }
        self.seen_news();
        self.look_up();
        let window = self.named();
        Task::batch([window, self.end(), self.focus()])
    }

    pub fn new_chat(&mut self, folder: Option<PathBuf>) -> Task<Message> {
        // One that nothing has been said in is as good as new.
        let folder = folder.unwrap_or_else(|| match self.now.session.meta.agent {
            // An agent's folder is its own.
            Some(_) => self.config.folders.iter().find(|f| f.is_dir()).cloned().unwrap_or_else(paths::home),
            None => self.now.session.meta.cwd.clone(),
        });
        let choice = self.config.choice.clone().unwrap_or_else(|| self.choice().clone());
        self.show(Live::new(Session::new(folder, choice, self.config.mode)))
    }

    /// This conversation has changed: the others need not be read again for that.
    fn know(&mut self, meta: Meta) {
        if meta.agent.is_some() {
            return self.list();
        }
        self.metas.retain(|m| m.id != meta.id);
        let at = self.metas.partition_point(|m| (m.updated, m.created) > (meta.updated, meta.created));
        self.metas.insert(at, meta);
    }

    /// The name of the window is that of the conversation.
    fn named(&mut self) -> Task<Message> {
        let title = self.now.session.meta.title.clone();
        self.name_window(if title.is_empty() { "Loriner".into() } else { format!("{title} – Loriner") })
    }

    /// Those with the standing agents are on their own pages.
    pub fn list(&mut self) {
        let all = session::list();
        self.agents.read(&all);
        self.metas = all.into_iter().filter(|m| m.agent.is_none()).collect();
    }

    pub fn close_side(&mut self) {
        self.side = None;
    }

    fn send(&mut self, text: String) -> Task<Message> {
        if text.trim().is_empty() && self.now.images.is_empty() {
            return Task::none();
        }
        if !self.ready() {
            return self.update_picker(true);
        }
        self.problem = None;
        self.hints.close();
        // "/name" stands for a prompt that is saved somewhere.
        let text = loriner_core::kit::whole(&self.now.session.meta.cwd, &text).unwrap_or(text);
        if self.now.busy() {
            self.now.say_meanwhile(text);
            self.now.editor = text_editor::Content::new();
            return Task::none();
        }
        let first = self.now.session.is_empty();
        let task = match self.put(text, None) {
            Ok(t) => t,
            Err(e) => {
                self.problem = Some(e);
                return Task::none();
            }
        };
        self.now.editor = text_editor::Content::new();
        if self.now.session.meta.agent.is_none() {
            self.config.worked_in(self.now.session.meta.cwd.clone());
            self.save_config();
        }
        self.know(self.now.session.meta.clone());
        let title = if first { self.name_window(format!("{} – Loriner", self.now.session.meta.title)) } else { Task::none() };
        Task::batch([task, title, self.end()])
    }

    /// Put a question in the conversation on the screen, or in another one.
    fn put(&mut self, text: String, other: Option<&str>) -> Result<Task<Message>, String> {
        let live = match other {
            Some(id) => self.others.get_mut(id).ok_or("no such conversation")?,
            None => &mut self.now,
        };
        self.repo.wait(&live.session.meta)?;
        let source = choose::source(&live.session.meta.choice, &self.config, &self.keys)?;
        live.ask(text, source, &self.config)
    }

    /// An answer is complete: send what was written meanwhile.
    fn go_on(&mut self, id: &str) -> Task<Message> {
        let here = self.now.id() == id;
        let Some(l) = self.live(id) else { return Task::none() };
        if !l.went_well() {
            l.take_back();
            return Task::none();
        }
        let Some(text) = l.next.take() else { return Task::none() };
        match self.put(text, (!here).then_some(id)) {
            Ok(t) => t,
            Err(e) => {
                self.problem = Some(e);
                Task::none()
            }
        }
    }

    // --- models ---------------------------------------------------------------

    pub fn update_picker(&mut self, open: bool) -> Task<Message> {
        self.picker = open;
        self.menu = None;
        self.search.clear();
        self.more.clear();
        if !open {
            self.agents.choosing = None;
            return self.focus();
        }
        let mut tasks = vec![widget::text_input::focus(search_id()), self.settings.look(false).map(Message::Settings)];
        let usable: Vec<Provider> = self.providers.iter().filter(|p| self.usable(p)).cloned().collect();
        for p in &usable {
            tasks.push(self.fetch(p, false));
        }
        // An agent's own list is asked for once it is known to be signed in.
        for a in self.settings.signed_in() {
            tasks.push(self.fetch_agent(a.engine()));
        }
        Task::batch(tasks)
    }

    pub fn fetch(&mut self, p: &Provider, again: bool) -> Task<Message> {
        match self.lists.get(&p.id) {
            Some(List::Loading) => return Task::none(),
            Some(List::Ready(_)) if !again => return Task::none(),
            _ => {}
        }
        self.lists.insert(p.id.clone(), List::Loading);
        let (p, config, key) = (p.clone(), self.config.clone(), self.keys.get(p));
        cosmic::task::future(async move { Message::Models(p.id.clone(), choose::models_of(&p, &config, key, again).await) })
    }

    pub fn fetch_agent(&mut self, engine: &str) -> Task<Message> {
        if matches!(self.lists.get(engine), Some(List::Loading | List::Ready(_))) {
            return Task::none();
        }
        self.lists.insert(engine.into(), List::Loading);
        let engine = engine.to_string();
        cosmic::task::future(async move {
            let list = choose::models_of_agent(&engine).await;
            Message::Models(engine, list)
        })
    }

    pub fn choose(&mut self, mut c: Choice) -> Task<Message> {
        if let Some(id) = self.agents.choosing.take() {
            agents::chose(self, &id, c);
            return self.update_picker(false);
        }
        c.effort = self.choice().effort;
        self.now.session.meta.choice = c.clone();
        if self.now.session.meta.agent.is_none() {
            self.config.chose(c);
            self.save_config();
        }
        if let Err(e) = self.now.session.save_meta() {
            self.problem = Some(e);
        }
        self.problem = None;
        self.look_up();
        self.update_picker(false)
    }

    fn shortcut(&mut self, key: char) -> Task<Message> {
        match key {
            'n' => self.new_chat(None),
            'f' => self.update_find(crate::find::Message::Open(!self.finding.open)),
            'k' => {
                let open = !self.picker;
                self.update_picker(open)
            }
            'b' => self.update_all(Message::Side),
            ',' => {
                let tab = if self.tab.is_some() { None } else { Some(Tab::Accounts) };
                self.update_all(Message::ShowSettings(tab))
            }
            'y' => self.update_all(Message::Answer(event::Choice::Once)),
            'd' => self.update_all(Message::Answer(event::Choice::Deny)),
            _ => Task::none(),
        }
    }

    pub fn update_all(&mut self, message: Message) -> Task<Message> {
        let task = self.updated(message);
        if self.tab.is_some() || !matches!(self.agents.page, Some(agents::Page::Browser(_))) {
            self.agents.watched.let_go();
        }
        // Tab is the page's too.
        self.core.set_keyboard_nav(!self.agents.watched.held);
        task
    }

    fn updated(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::None => {}
            Message::Edit(action) => {
                let scrolls = matches!(action, text_editor::Action::Scroll { .. });
                self.now.editor.perform(action);
                if !scrolls {
                    return self.hint();
                }
            }
            Message::Send => {
                let text = self.now.editor.text();
                return self.send(text.trim_end().to_string());
            }
            Message::Say(text) => {
                self.now.write(&text);
                return self.focus();
            }
            Message::Stop => self.now.stop(),
            Message::TakeBack => {
                self.now.take_back();
                return self.focus();
            }
            Message::Again => {
                let last = self.now.session.transcript.entries.iter().rev().find_map(|e| match e {
                    loriner_core::transcript::Entry::User { text, .. } => Some(text.clone()),
                    _ => None,
                });
                if let Some(text) = last {
                    return self.send(text);
                }
            }
            Message::Answer(c) => self.now.answer(c),
            Message::Events(id, turn, events) => {
                let here = self.now.id() == id;
                let Some(l) = self.live(&id) else { return Task::none() };
                let taken = l.take(turn, &events);
                let ended = !l.busy();
                if ended && !here {
                    l.unseen = true;
                    if l.next.is_none() {
                        l.rest();
                    }
                }
                let follow = here && l.follow;
                if let Err(e) = &taken {
                    self.problem = Some(e.clone());
                }
                let mut tasks = Vec::new();
                if ended && taken != Ok(false) {
                    if let Some(m) = self.live(&id).map(|l| l.session.meta.clone()) {
                        self.know(m);
                    }
                    tasks.push(self.go_on(&id));
                    if here && self.agents.page == Some(agents::Page::Changes) {
                        tasks.push(self.look_at_repo());
                    }
                }
                if follow {
                    tasks.push(self.end());
                }
                return Task::batch(tasks);
            }
            Message::Gone(id, turn) => {
                if let Some(l) = self.live(&id) {
                    l.gone(turn, tr("agenten försvann", "the agent went away"));
                    l.take_back();
                }
            }
            Message::Flip(i) => {
                if !self.now.flipped.remove(&i) {
                    self.now.flipped.insert(i);
                }
            }
            Message::Earlier => self.now.earlier(),
            Message::Later => self.now.later(),
            Message::Back(None) => self.now.going = None,
            Message::Back(Some(entry)) => {
                let files = self.now.session.changed_since(entry);
                self.now.going = Some((entry, files));
            }
            Message::ReallyBack(files) => {
                let Some((entry, _)) = self.now.going.take() else { return Task::none() };
                if self.now.busy() {
                    return Task::none();
                }
                return match self.now.back(entry, files) {
                    Ok(left) => self.turned(&left),
                    Err(e) => self.toast(e),
                };
            }
            Message::Forward => {
                if self.now.busy() {
                    return Task::none();
                }
                return match self.now.forward() {
                    Ok(left) => self.turned(&left),
                    Err(e) => self.toast(e),
                };
            }
            Message::Branch(entry) => match self.now.session.branch(entry) {
                Ok(s) => {
                    self.know(s.meta.clone());
                    let told = self.toast(tr("Ett nytt samtal härifrån. Det gamla är kvar.", "A new conversation from here. The old one remains."));
                    return Task::batch([self.show(Live::new(s)), told]);
                }
                Err(e) => return self.toast(e),
            },
            Message::Scrolled(v) => {
                let left = v.content_bounds().height - v.bounds().height - v.absolute_offset().y;
                if self.now.scrolled(v.bounds().height, v.content_bounds().height, left) {
                    return self.end();
                }
            }
            Message::ToEnd => {
                self.now.go_to_end();
                return self.end();
            }
            Message::Tick => {}
            Message::Compact => {
                self.menu = None;
                if self.now.busy() || self.now.session.is_empty() {
                    return Task::none();
                }
                match self.source() {
                    Ok(s) => return self.now.compact(s, &self.config),
                    Err(e) => self.problem = Some(e),
                }
            }
            Message::PutBack(path) => {
                let done = self.now.session.put_back(&path);
                self.now.count(Some(&[&path]));
                return match done {
                    Ok(()) => self.toast(tr("Filen är som den var.", "The file is as it was.")),
                    Err(e) => self.toast(e),
                };
            }
            Message::New(folder) => return self.new_chat(folder),
            // The keys of groups are in capitals, the names of conversations are not.
            Message::Open(on) if on.starts_with(char::is_uppercase) => match self.agents.home.find_issue(&on) {
                Ok((b, 0)) => return self.update_agents(agents::Message::Show(Some(agents::Page::Group(b.group.id, groups::Part::Chat)))),
                Ok((b, n)) => return self.update_agents(agents::Message::Show(Some(agents::Page::Issue(b.group.id, n)))),
                Err(e) => self.problem = Some(e),
            },
            Message::Open(id) => {
                if self.now.id() == id {
                    self.tab = None;
                    self.agents.page = None;
                    if self.narrow() {
                        self.side = None;
                    }
                    return Task::none();
                }
                let live = match self.others.remove(&id) {
                    Some(l) => Ok(l),
                    None => Session::load(&id).map(Live::new),
                };
                match live {
                    Ok(l) => return self.show(l),
                    Err(e) => self.problem = Some(e),
                }
            }
            Message::MoreTalks => self.talks += side::TALKS,
            Message::Delete(id) => {
                self.menu = None;
                self.renaming = None;
                self.deleting = id;
            }
            Message::Rename(name) => {
                self.menu = None;
                self.deleting = None;
                let first = self.renaming.replace(name).is_none();
                if first {
                    return widget::text_input::focus(name_id());
                }
            }
            Message::Renamed => {
                let name = self.renaming.take().unwrap_or_default().split_whitespace().collect::<Vec<_>>().join(" ");
                if !name.is_empty() {
                    self.now.session.meta.title = name;
                    self.meta_changed();
                }
                return Task::batch([self.named(), self.focus()]);
            }
            Message::Pin => {
                self.menu = None;
                let m = &mut self.now.session.meta;
                m.pinned = !m.pinned;
                self.meta_changed();
            }
            Message::CopyAll => {
                self.menu = None;
                let text = self.as_markdown();
                return self.update_all(Message::Copy(text));
            }
            Message::Export => {
                self.menu = None;
                let (text, name) = (self.as_markdown(), self.now.session.meta.title.replace(['/', '\0'], "-"));
                return cosmic::task::future(async move {
                    match save(&format!("{name}.md"), &text).await {
                        Ok(true) => Message::Toast(tr("Sparat.", "Saved.").into()),
                        Ok(false) => Message::None,
                        Err(e) => Message::Toast(e),
                    }
                });
            }
            Message::ReallyDelete(id) => {
                self.deleting = None;
                self.others.remove(&id);
                let task = if self.now.id() == id {
                    self.now.stop();
                    let cwd = self.now.session.meta.cwd.clone();
                    let t = self.new_chat(Some(cwd));
                    self.others.remove(&id);
                    t
                } else {
                    Task::none()
                };
                if let Err(e) = session::delete(&id) {
                    self.problem = Some(e);
                }
                self.list();
                return task;
            }
            Message::Menu(m) => {
                self.menu = if self.menu == m { None } else { m };
                self.folder_text = paths::short(&self.now.session.meta.cwd);
            }
            Message::FolderText(t) => self.folder_text = t,
            Message::Folder(f) => {
                let f = paths::expand(&f.to_string_lossy());
                if !f.is_dir() {
                    return self.toast(format!("{}: {}", f.display(), tr("ingen sådan mapp", "no such folder")));
                }
                self.menu = None;
                self.now.session.meta.cwd = f.canonicalize().unwrap_or(f);
                self.repo.here = loriner_core::git::is_repo(&self.now.session.meta.cwd);
                return self.focus();
            }
            Message::Browse => {
                self.menu = None;
                return cosmic::task::future(async {
                    match pick(tr("Välj en mapp", "Choose a folder"), true).await {
                        Ok(mut f) if !f.is_empty() => Message::Folder(f.remove(0)),
                        Ok(_) => Message::None,
                        Err(e) => Message::Toast(e),
                    }
                });
            }
            Message::Mode(m) => {
                self.menu = None;
                self.now.session.meta.mode = m;
                if self.now.session.meta.agent.is_none() {
                    self.config.mode = m;
                    self.save_config();
                }
                let _ = self.now.session.save_meta();
                return self.focus();
            }
            Message::Effort(e) => {
                self.menu = None;
                self.now.session.meta.choice.effort = e;
                let c = self.choice().clone();
                if self.now.session.meta.agent.is_none() {
                    self.config.chose(c);
                    self.save_config();
                }
                let _ = self.now.session.save_meta();
                return self.focus();
            }
            Message::Picker(open) => return self.update_picker(open),
            Message::Search(t) => self.search = t,
            Message::More(id) => {
                self.more.insert(id);
            }
            Message::Refresh(id) => {
                if let Some(p) = self.config.provider(&id) {
                    return self.fetch(&p, true);
                }
                self.lists.remove(&id);
                return self.fetch_agent(&id);
            }
            Message::Models(id, list) => {
                let tried = self.settings.trying(&id, &list);
                self.lists.insert(
                    id,
                    match list {
                        Ok(l) => List::Ready(l),
                        Err(e) => List::Failed(e),
                    },
                );
                self.look_up();
                if !self.ready() && tried {
                    return cosmic::task::future(first(self.config.clone(), self.keys.clone()));
                }
            }
            Message::Choose(c) => return self.choose(c),
            Message::First(c) => {
                if let (Some(c), false) = (c, self.ready()) {
                    self.now.session.meta.choice = c;
                    self.look_up();
                }
            }
            Message::AddImages => {
                return cosmic::task::future(async {
                    match pick(tr("Välj bilder", "Choose pictures"), false).await {
                        Ok(files) => Message::Images(files.iter().map(|f| Ok((name(f), tools::image(f)?))).collect()),
                        Err(e) => Message::Toast(e),
                    }
                });
            }
            Message::Paste => {
                return cosmic::iced::runtime::clipboard::read_data::<Pasted>().map(|p| match p.and_then(|p| tools::image_of(&p.0)) {
                    Some(i) => Message::Images(vec![Ok((tr("Inklistrad bild", "Pasted picture").into(), i))]),
                    None => Message::None,
                });
            }
            Message::Images(images) => {
                let mut tasks = Vec::new();
                for i in images {
                    match i {
                        Ok(i) => self.now.images.push(i),
                        Err(e) => tasks.push(self.toast(e)),
                    }
                }
                tasks.push(self.focus());
                return Task::batch(tasks);
            }
            Message::DropImage(i) => {
                if i < self.now.images.len() {
                    self.now.images.remove(i);
                }
            }
            Message::Opened => return self.focus(),
            Message::Side => self.side = Some(!self.side_shown()),
            Message::Panel => self.panel = Some(!self.panel_shown()),
            Message::Copy(text) => {
                let told = self.toast(tr("Kopierat.", "Copied."));
                return Task::batch([cosmic::iced::clipboard::write(text), told]);
            }
            Message::Link(url) => loriner_core::accounts::open(&url),
            // The keyboard is the page's.
            Message::Escape | Message::Shortcut(_) if self.agents.watched.held => {}
            Message::Escape => {
                if self.finding.open {
                    return self.update_find(crate::find::Message::Open(false));
                }
                if self.hints.close() || self.now.going.take().is_some() || self.renaming.take().is_some() {
                    return self.focus();
                }
                if self.picker {
                    return self.update_picker(false);
                }
                if self.menu.take().is_some() || self.deleting.take().is_some() {
                    return self.focus();
                }
                if self.tab.take().is_some() || self.agents.page.take().is_some() {
                    return self.focus();
                }
                if self.now.busy() {
                    self.now.stop();
                }
            }
            Message::Shortcut(c) => return self.shortcut(c),
            Message::Toast(t) => return self.toast(t),
            Message::CloseToast(id) => self.toasts.remove(id),
            Message::ClearProblem => self.problem = None,
            Message::ShowSettings(tab) => {
                self.tab = tab;
                self.picker = false;
                self.menu = None;
                if tab.is_some() {
                    if self.narrow() {
                        self.side = None;
                    }
                    let look = self.settings.look(false).map(Message::Settings);
                    return if tab == Some(Tab::Usage) { Task::batch([look, self.count_spent()]) } else { look };
                }
                return self.focus();
            }
            Message::Settings(m) => return self.update_settings(m),
            Message::Agents(m) => return self.update_agents(m),
            Message::Groups(m) => return self.update_groups(m),
            Message::Browser(m) => return self.update_browser(m),
            Message::Hint(m) => return self.update_hints(m),
            Message::Find(m) => return self.update_find(m),
            Message::Repo(m) => return self.update_repo(m),
            Message::Spent(m) => return self.update_spent(m),
            Message::Mail(m) => return self.update_mail(m),
        }
        Task::none()
    }

    /// The conversation went back or forward. Some files may be as they were.
    fn turned(&mut self, left: &[String]) -> Task<Message> {
        self.know(self.now.session.meta.clone());
        let told = match left {
            [] => Task::none(),
            left => self.toast(format!("{} {}", tr("Rördes inte:", "Not touched:"), left.join(", "))),
        };
        Task::batch([told, self.end(), self.focus()])
    }

    fn meta_changed(&mut self) {
        if let Err(e) = self.now.session.save_meta() {
            self.problem = Some(e);
        }
        self.know(self.now.session.meta.clone());
    }

    fn as_markdown(&self) -> String {
        loriner_core::transcript::markdown(&self.now.session.meta.title, &self.now.session.transcript.entries)
    }
}

/// Where the user wants it. False: nowhere.
async fn save(name: &str, text: &str) -> Result<bool, String> {
    use cosmic::dialog::file_chooser::{Error, save::Dialog};
    let to = match Dialog::new().title(tr("Spara samtalet", "Save the conversation").into()).file_name(name.to_string()).save_file().await {
        Ok(r) => r.url().and_then(|u| u.to_file_path().ok()),
        Err(Error::Cancelled) => None,
        Err(e) => return Err(format!("{}: {e}", tr("Filväljaren svarar inte", "The file chooser does not answer"))),
    };
    let Some(to) = to else { return Ok(false) };
    std::fs::write(&to, text).map(|()| true).map_err(|e| format!("{}: {e}", to.display()))
}

pub async fn first(config: Config, keys: Keys) -> Message {
    Message::First(choose::first(&config, &keys).await)
}

fn ours(t: app::Task<Message>) -> Task<Message> {
    t.map(|a| if let cosmic::Action::App(m) = a { m } else { Message::None })
}

fn name(p: &std::path::Path) -> String {
    p.file_name().unwrap_or_default().to_string_lossy().into_owned()
}

/// The desktop's own window for choosing files or a folder.
pub async fn pick(title: &str, folder: bool) -> Result<Vec<PathBuf>, String> {
    use cosmic::dialog::file_chooser::{Error, FileFilter, open::Dialog};
    let dialog = Dialog::new().title(title);
    let urls = if folder {
        dialog.open_folder().await.map(|r| vec![r.url().clone()])
    } else {
        let images = ["image/png", "image/jpeg", "image/gif", "image/webp"];
        let filter = images.iter().fold(FileFilter::new(tr("Bilder", "Pictures")), |f, m| f.mimetype(m));
        dialog.filter(filter).open_files().await.map(|r| r.urls().to_vec())
    };
    match urls {
        Ok(u) => Ok(u.iter().filter_map(|u| u.to_file_path().ok()).collect()),
        Err(Error::Cancelled) => Ok(Vec::new()),
        Err(e) => Err(format!("{}: {e}", tr("Filväljaren svarar inte", "The file chooser does not answer"))),
    }
}

/// A picture from the clipboard.
struct Pasted(Vec<u8>);

impl cosmic::iced::clipboard::mime::AllowedMimeTypes for Pasted {
    fn allowed() -> Cow<'static, [String]> {
        Cow::Owned(["image/png", "image/jpeg", "image/webp"].map(String::from).to_vec())
    }
}

impl TryFrom<(Vec<u8>, String)> for Pasted {
    type Error = ();

    fn try_from((bytes, _): (Vec<u8>, String)) -> Result<Self, ()> {
        Ok(Self(bytes))
    }
}

/// What the app was started with.
pub struct Flags {
    pub folder: Option<PathBuf>,
    /// A conversation to begin with.
    pub open: Option<String>,
}

impl cosmic::Application for App {
    type Executor = cosmic::executor::multi::Executor;
    type Flags = Flags;
    type Message = Message;
    const APP_ID: &'static str = APP_ID;

    fn core(&self) -> &app::Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut app::Core {
        &mut self.core
    }

    fn init(mut core: app::Core, flags: Flags) -> (Self, app::Task<Message>) {
        core.window.content_container = false;
        core.window.header_title = String::new();
        let (config, config_error) = match Config::load() {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e)),
        };
        let (keys, keys_error) = match Keys::load() {
            Ok(k) => (k, None),
            Err(e) => (Keys::default(), Some(e)),
        };
        let providers = config.providers();
        let folder = flags.folder.or_else(|| config.folders.iter().find(|f| f.is_dir()).cloned()).unwrap_or_else(paths::home);
        let choice = config.choice.clone().unwrap_or_else(|| Choice::new("", ""));
        let now = Live::new(Session::new(folder, choice, config.mode));
        let mut app = Self {
            core,
            settings: Settings::new(&config),
            config,
            config_broken: config_error.is_some(),
            keys,
            metas: Vec::new(),
            talks: side::TALKS,
            now,
            others: HashMap::new(),
            model: None,
            menu: None,
            folder_text: String::new(),
            picker: false,
            search: String::new(),
            lists: HashMap::new(),
            providers,
            more: HashSet::new(),
            deleting: None,
            renaming: None,
            hints: Default::default(),
            finding: Default::default(),
            repo: Default::default(),
            spent: Default::default(),
            problem: config_error.or(keys_error),
            tab: None,
            agents: Agents::new(),
            side: None,
            panel: None,
            width: crate::SIZE.0,
            toasts: Toasts::new(Message::CloseToast),
        };
        app.repo.here = loriner_core::git::is_repo(&app.now.session.meta.cwd);
        app.look_up();
        app.list();
        let mut tasks = vec![app.name_window("Loriner".into()), agents::keep_going()];
        if let Some(id) = flags.open {
            tasks.push(app.update_all(Message::Open(id)));
        }
        if !app.ready() {
            tasks.push(cosmic::task::future(first(app.config.clone(), app.keys.clone())));
            tasks.push(app.settings.look(false).map(Message::Settings));
        }
        (app, Task::batch(tasks).map(cosmic::Action::App))
    }

    fn header_start(&self) -> Vec<Element<'_, Message>> {
        let mut all = vec![style::sign(Icon::Side, tr("Samtalen (Ctrl B)", "The conversations (Ctrl B)"), style::QUIET, Message::Side)];
        if !self.side_shown() {
            all.push(style::sign(Icon::Plus, tr("Nytt samtal (Ctrl N)", "New conversation (Ctrl N)"), style::QUIET, Message::New(None)));
        }
        all
    }

    fn header_center(&self) -> Vec<Element<'_, Message>> {
        vec![chat::title(self)]
    }

    fn header_end(&self) -> Vec<Element<'_, Message>> {
        let mut all = Vec::new();
        let m = &self.now.session.meta;
        let of = m.agent.clone().unwrap_or_default();
        if self.tab.is_none() && self.agents.page.is_none() && self.agents.browsing.contains(&of) {
            all.push(browser::button(&of, Some(m.id.clone())));
        }
        if self.repo.here && self.tab.is_none() && self.agents.page.is_none() && !self.now.session.is_empty() {
            all.push(style::sign(Icon::Branch, tr("Ändringar och commits", "Changes and commits"), style::QUIET, Message::Repo(crate::repo::Message::Show)));
        }
        let any = !self.now.session.transcript.plan.is_empty() || !self.now.session.changes.is_empty();
        if any && self.tab.is_none() && self.agents.page.is_none() && !self.narrow() {
            let look = if self.panel_shown() { style::CHOSEN } else { style::QUIET };
            all.push(style::sign(Icon::Panel, tr("Planen och filerna", "The plan and the files"), look, Message::Panel));
        }
        all
    }

    fn dialog(&self) -> Option<Element<'_, Message>> {
        if self.finding.open { Some(crate::find::view(self)) } else { self.picker.then(|| picker::view(self)) }
    }

    fn view(&self) -> Element<'_, Message> {
        let main = match (self.tab, &self.agents.page) {
            (Some(tab), _) => settings::view(self, tab),
            (None, Some(page)) => agents::view(self, page),
            (None, None) => composer::with(self, chat::view(self)),
        };
        steady(widget::toaster(&self.toasts, side::around(self, main)))
    }

    fn on_window_resize(&mut self, _: cosmic::iced::window::Id, width: f32, _: f32) {
        if (width < NARROW) != (self.width < NARROW) {
            self.side = None;
        }
        self.width = width;
    }

    fn subscription(&self) -> Subscription<Message> {
        let mut all = vec![happenings::listen_with(|e, status, _| match e {
            Happening::Keyboard(keyboard::Event::KeyPressed { key: Key::Named(Named::Escape), .. }) => Some(Message::Escape),
            Happening::Keyboard(keyboard::Event::KeyPressed { key: Key::Character(c), modifiers, .. })
                if modifiers.control() && !modifiers.alt() && !modifiers.shift() =>
            {
                let c = c.chars().next()?;
                // What a text field has use for is its own.
                (status == happenings::Status::Ignored || "nkb,ydf".contains(c)).then_some(Message::Shortcut(c))
            }
            _ => None,
        })];
        all.push(agents::watch());
        if self.agents.watched.held {
            all.push(browser::typed());
        }
        // Before that there is nothing to put the cursor in.
        all.push(cosmic::iced::window::open_events().map(|_| Message::Opened));
        if self.now.busy() {
            all.push(cosmic::iced::time::every(Duration::from_millis(500)).map(|_| Message::Tick));
        }
        Subscription::batch(all)
    }

    fn update(&mut self, message: Message) -> app::Task<Message> {
        let talk = |a: &Self| a.tab.is_none() && a.agents.page.is_none();
        let away = !talk(self);
        let mut then = self.update_all(message);
        // Coming back to the conversation, it is where it was.
        if away && talk(self) {
            let place = match self.now.follow {
                true => self.end(),
                false => cosmic::iced::widget::operation::scroll_to(chat_id(), AbsoluteOffset { x: 0.0, y: self.now.top }),
            };
            then = Task::batch([then, place]);
        }
        then.map(cosmic::Action::App)
    }
}

/// The computer's own agent, which decides most things for itself.
pub fn is_system(c: &Choice) -> bool {
    c.engine == engine::SYSTEM
}
