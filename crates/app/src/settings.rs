//! Settings: accounts, API keys, the computer's own AI, tools and the rest.

use std::collections::{BTreeMap, HashMap, HashSet};

use cosmic::{
    Task,
    iced::{Alignment, Background, Border, Color, Length, core::text::Wrapping, task, widget::row},
    widget::{
        self, column, container, scrollable, space, text,
        text_editor::{self, TextEditor},
        text_input, toggler,
    },
};
use loriner_core::{
    accounts::{self, Account, Status, Step},
    config::{Config, Custom, KeyFrom, McpServer, id_from},
    engine::Choice,
    models::{self, Model},
    paths,
    providers::{Provider, Wire},
    search,
    words::{Language, speak, tr},
};
use tokio::sync::mpsc;

use crate::{
    app::{App, List, Message as All},
    icons::{Icon, colored, icon, mark},
    style::{search as search_field, *},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Accounts,
    Models,
    Mail,
    System,
    Tools,
    Usage,
    General,
}

impl Tab {
    pub fn all() -> Vec<Tab> {
        let mut all = vec![Tab::Accounts, Tab::Models, Tab::Mail, Tab::System, Tab::Tools, Tab::Usage, Tab::General];
        all.retain(|t| *t != Tab::System || loriner_core::system::present());
        all
    }

    pub fn name(self) -> &'static str {
        match self {
            Tab::Accounts => tr("Konton", "Accounts"),
            Tab::Models => tr("API-nycklar", "API keys"),
            Tab::Mail => tr("E-post", "Mail"),
            Tab::System => tr("Datorns egen AI", "The computer's own AI"),
            Tab::Tools => tr("Verktyg", "Tools"),
            Tab::Usage => tr("Förbrukning", "Usage"),
            Tab::General => tr("Allmänt", "General"),
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Tab::Accounts => Icon::Person,
            Tab::Models => Icon::Key,
            Tab::Mail => Icon::Letter,
            Tab::System => Icon::Chip,
            Tab::Tools => Icon::Plug,
            Tab::Usage => Icon::Chart,
            Tab::General => Icon::Sliders,
        }
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    // accounts
    Status(Account, Status),
    SignIn(Account),
    SignOut(Account),
    SignedOut(Account, Result<(), String>),
    MayInstall(Option<Account>),
    Install(Account),
    Step(Account, Step),
    Ended(Account, Result<(), String>),
    Code(Account, String),
    SendCode(Account),
    GiveUp(Account),
    // keys
    Search(String),
    Key(Option<String>),
    KeyText(String),
    SaveKey(String),
    RemoveKey(String),
    // a provider of one's own
    Custom(bool),
    Name(String),
    Base(String),
    Wire(Wire),
    CustomKey(String),
    CustomModels(String),
    AddCustom,
    RemoveCustom(String),
    // the search of the web
    Searched(String, Result<usize, String>),
    SearchAt(String),
    SaveSearchAt,
    // the rest
    SystemTools(bool),
    ServerName(String),
    ServerCommand(String),
    ServerEnv(String),
    AddServer,
    Server(String, bool),
    RemoveServer(String),
    Language(Language),
    Instructions(text_editor::Action),
    SaveInstructions,
}

/// Signing in or installing, while it goes on.
struct Job {
    installing: bool,
    said: Vec<String>,
    page: Option<String>,
    wants_code: bool,
    text: String,
    code: mpsc::UnboundedSender<String>,
    work: task::Handle,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.work.abort();
    }
}

#[derive(Default)]
struct Form {
    shown: bool,
    name: String,
    base: String,
    wire: Wire,
    key: String,
    models: String,
}

pub struct Settings {
    status: HashMap<Account, Status>,
    looking: HashSet<Account>,
    jobs: HashMap<Account, Job>,
    errors: HashMap<Account, String>,
    may_install: Option<Account>,
    search: String,
    /// The provider whose key is being written.
    key: Option<String>,
    key_text: String,
    trying: HashSet<String>,
    tried: HashMap<String, Result<usize, String>>,
    /// The address of a SearXNG, while it is written.
    search_at: String,
    form: Form,
    server: (String, String, String),
    pub mail: crate::mail::Form,
    instructions: text_editor::Content,
}

fn key_id() -> widget::Id {
    widget::Id::new("key")
}

impl Settings {
    pub fn new(config: &Config) -> Self {
        Self {
            status: HashMap::new(),
            looking: HashSet::new(),
            jobs: HashMap::new(),
            errors: HashMap::new(),
            may_install: None,
            search: String::new(),
            key: None,
            key_text: String::new(),
            trying: HashSet::new(),
            tried: HashMap::new(),
            search_at: String::new(),
            form: Form::default(),
            server: Default::default(),
            mail: Default::default(),
            instructions: text_editor::Content::with_text(&config.instructions),
        }
    }

    pub fn status(&self, a: Account) -> Option<&Status> {
        self.status.get(&a)
    }

    pub fn signed_in(&self) -> Vec<Account> {
        Account::ALL.into_iter().filter(|a| matches!(self.status.get(a), Some(Status::SignedIn(_)))).collect()
    }

    /// Ask the programs whether they are signed in, those that are not known.
    pub fn look(&mut self, again: bool) -> Task<Message> {
        self.mail.look();
        let mut tasks = Vec::new();
        for a in Account::ALL {
            let known = matches!(self.status.get(&a), Some(Status::SignedIn(_)));
            if (again || !known) && self.looking.insert(a) {
                tasks.push(cosmic::task::future(async move { Message::Status(a, accounts::status(a).await) }));
            }
        }
        Task::batch(tasks)
    }

    /// A list of models came. True: it was a key that was tried.
    pub fn trying(&mut self, id: &str, list: &Result<Vec<Model>, String>) -> bool {
        let tried = self.trying.remove(id);
        if tried {
            self.tried.insert(id.into(), list.as_ref().map(Vec::len).map_err(Clone::clone));
        }
        tried && list.is_ok()
    }

    fn begin(&mut self, a: Account, installing: bool) -> Task<All> {
        self.errors.remove(&a);
        self.may_install = None;
        let (steps, mut told) = mpsc::unbounded_channel();
        let (code, codes) = mpsc::unbounded_channel();
        let work = cosmic::task::future(async move {
            let done = if installing { accounts::install(a, steps).await } else { accounts::sign_in(a, steps, codes).await };
            All::Settings(Message::Ended(a, done))
        });
        let news = futures::stream::poll_fn(move |c| told.poll_recv(c));
        let news = Task::stream(futures::StreamExt::map(news, move |s| All::Settings(Message::Step(a, s))));
        let (task, work) = Task::batch([work, news]).abortable();
        self.jobs.insert(a, Job { installing, said: Vec::new(), page: None, wants_code: false, text: String::new(), code, work });
        task
    }
}

/// "npx -y server 'a folder'" as a shell would take it apart.
fn split(line: &str) -> Vec<String> {
    let (mut out, mut word, mut quote, mut any) = (Vec::new(), String::new(), None, false);
    for c in line.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => word.push(c),
            (None, '"' | '\'') => {
                quote = Some(c);
                any = true;
            }
            (None, c) if c.is_whitespace() => {
                if any || !word.is_empty() {
                    out.push(std::mem::take(&mut word));
                }
                any = false;
            }
            (None, c) => word.push(c),
        }
    }
    if any || !word.is_empty() {
        out.push(word);
    }
    out
}

impl App {
    pub fn update_settings(&mut self, m: Message) -> Task<All> {
        let s = &mut self.settings;
        match m {
            Message::Status(a, status) => {
                s.looking.remove(&a);
                let signed_in = matches!(status, Status::SignedIn(_));
                s.status.insert(a, status);
                if signed_in && self.picker {
                    return self.fetch_agent(a.engine());
                }
            }
            Message::SignIn(a) => return s.begin(a, false),
            Message::MayInstall(a) => s.may_install = a,
            Message::Install(a) => return s.begin(a, true),
            Message::Step(a, step) => {
                if let Some(j) = s.jobs.get_mut(&a) {
                    match step {
                        Step::Said(t) => {
                            j.said.push(t);
                            if j.said.len() > 4 {
                                j.said.remove(0);
                            }
                        }
                        Step::Page(p) => j.page = Some(p),
                        Step::Code => j.wants_code = true,
                    }
                }
            }
            Message::Ended(a, done) => {
                let Some(j) = s.jobs.remove(&a) else { return Task::none() };
                let installing = j.installing;
                drop(j);
                s.looking.insert(a);
                let look = cosmic::task::future(async move { All::Settings(Message::Status(a, accounts::status(a).await)) });
                match done {
                    Err(e) => {
                        s.errors.insert(a, e);
                    }
                    // What was installed is there to be signed in with.
                    Ok(()) if installing => return Task::batch([look, s.begin(a, false)]),
                    Ok(()) => {
                        self.lists.remove(a.engine());
                        if !self.ready() {
                            let _ = self.choose(Choice::new(a.engine(), ""));
                        }
                        let told = self.toast(format!("{}: {}", a.name(), tr("inloggad", "signed in")));
                        return Task::batch([look, told]);
                    }
                }
                return look;
            }
            Message::Code(a, t) => {
                if let Some(j) = s.jobs.get_mut(&a) {
                    j.text = t;
                }
            }
            Message::SendCode(a) => {
                if let Some(j) = s.jobs.get_mut(&a)
                    && !j.text.trim().is_empty()
                {
                    let _ = j.code.send(std::mem::take(&mut j.text));
                }
            }
            Message::GiveUp(a) => {
                s.jobs.remove(&a);
            }
            Message::SignOut(a) => {
                return cosmic::task::future(async move { All::Settings(Message::SignedOut(a, accounts::sign_out(a).await)) });
            }
            Message::SignedOut(a, done) => {
                if let Err(e) = done {
                    s.errors.insert(a, e);
                }
                s.status.remove(&a);
                self.lists.remove(a.engine());
                return self.settings.look(false).map(All::Settings);
            }

            Message::Search(t) => s.search = t,
            Message::Key(id) => {
                s.key = id;
                s.key_text.clear();
                return if s.key.is_some() { text_input::focus(key_id()) } else { Task::none() };
            }
            Message::KeyText(t) => s.key_text = t,
            Message::SaveKey(id) => {
                let text = std::mem::take(&mut s.key_text);
                if text.trim().is_empty() {
                    return Task::none();
                }
                s.key = None;
                return self.save_key(&id, &text);
            }
            Message::RemoveKey(id) => {
                s.tried.remove(&id);
                self.lists.remove(&id);
                if let Some(p) = self.config.provider(&id) {
                    models::forget(&p);
                }
                if let Err(e) = self.keys.remove(&id) {
                    self.problem = Some(e);
                }
            }

            Message::Custom(on) => s.form.shown = on,
            Message::Name(t) => s.form.name = t,
            Message::Base(t) => s.form.base = t,
            Message::Wire(w) => s.form.wire = w,
            Message::CustomKey(t) => s.form.key = t,
            Message::CustomModels(t) => s.form.models = t,
            Message::AddCustom => {
                let f = &s.form;
                let id = id_from(&f.name);
                let base = f.base.trim().trim_end_matches('/').to_string();
                let models: Vec<String> = f.models.split([',', ' ', '\n']).map(str::trim).filter(|m| !m.is_empty()).map(Into::into).collect();
                let p = Provider {
                    id: id.clone(),
                    name: f.name.trim().into(),
                    wire: f.wire,
                    base: base.clone(),
                    env: Vec::new(),
                    key_page: None,
                    local: false,
                    custom: true,
                };
                if id.is_empty() || self.config.provider(&id).is_some() || search::service(&id).is_some() {
                    return self.toast(tr("Namnet saknas eller är upptaget.", "The name is missing or taken."));
                }
                if let Err(e) = p.check() {
                    return self.toast(e);
                }
                self.config.providers.insert(id.clone(), Custom { name: p.name, base, wire: p.wire, models });
                let key = std::mem::take(&mut s.form.key);
                s.form = Form::default();
                self.save_config();
                self.know_providers();
                if !key.trim().is_empty() {
                    return self.save_key(&id, &key);
                }
                return self.try_key(&id);
            }
            Message::RemoveCustom(id) => {
                self.config.providers.remove(&id);
                self.save_config();
                self.know_providers();
                return self.update_settings(Message::RemoveKey(id));
            }

            Message::SystemTools(on) => {
                self.config.system_tools = on;
                self.save_config();
            }
            Message::ServerName(t) => s.server.0 = t,
            Message::ServerCommand(t) => s.server.1 = t,
            Message::ServerEnv(t) => s.server.2 = t,
            Message::AddServer => {
                let name = id_from(&s.server.0);
                let mut words = split(&s.server.1);
                if name.is_empty() || words.is_empty() {
                    return self.toast(tr("Ett namn och ett kommando behövs.", "A name and a command are needed."));
                }
                let command = words.remove(0);
                let env: BTreeMap<String, String> =
                    split(&s.server.2).iter().filter_map(|p| p.split_once('=')).map(|(k, v)| (k.into(), v.into())).collect();
                s.server = Default::default();
                self.config.mcp.insert(name, McpServer { command, args: words, env, on: true });
                self.save_config();
            }
            Message::Server(name, on) => {
                if let Some(m) = self.config.mcp.get_mut(&name) {
                    m.on = on;
                }
                self.save_config();
            }
            Message::RemoveServer(name) => {
                self.config.mcp.remove(&name);
                self.save_config();
            }
            Message::Searched(id, r) => {
                s.trying.remove(&id);
                s.tried.insert(id, r);
            }
            Message::SearchAt(t) => s.search_at = t,
            Message::SaveSearchAt => {
                let at = std::mem::take(&mut s.search_at).trim().to_string();
                self.config.search = if at.is_empty() || at.contains("://") { at } else { format!("https://{at}") };
                s.tried.remove(SEARXNG);
                self.save_config();
                if !self.config.search.is_empty() {
                    return self.try_search(SEARXNG);
                }
            }
            Message::Language(l) => {
                speak(l);
                self.config.language = l;
                self.save_config();
            }
            Message::Instructions(action) => s.instructions.perform(action),
            Message::SaveInstructions => {
                self.config.instructions = s.instructions.text().trim().into();
                self.save_config();
                if self.problem.is_none() {
                    return self.toast(tr("Sparat. Det gäller från nästa fråga.", "Saved. It holds from the next question."));
                }
            }
        }
        Task::none()
    }

    fn save_key(&mut self, id: &str, key: &str) -> Task<All> {
        if let Err(e) = self.keys.set(id, key) {
            self.problem = Some(e);
            return Task::none();
        }
        self.try_key(id)
    }

    /// Fetching the list of models shows whether the key is good.
    fn try_key(&mut self, id: &str) -> Task<All> {
        let Some(p) = self.config.provider(id) else { return self.try_search(id) };
        self.settings.trying.insert(id.into());
        self.settings.tried.remove(id);
        self.fetch(&p, true)
    }

    /// And searching for something shows whether that works.
    fn try_search(&mut self, id: &str) -> Task<All> {
        let mut config = self.config.clone();
        if id != SEARXNG {
            config.search = id.into();
        }
        let Some(e) = search::engine(&config, &self.keys) else { return Task::none() };
        self.settings.trying.insert(id.into());
        self.settings.tried.remove(id);
        let id = id.to_string();
        cosmic::task::future(async move { say(Message::Searched(id, e.search("loriner").await.map(|h| h.len()))) })
    }
}

// --- how it looks -----------------------------------------------------------------

fn say(m: Message) -> All {
    All::Settings(m)
}

fn about<'a>(t: &'a str) -> El<'a> {
    soft(t).wrapping(Wrapping::WordOrGlyph).width(Length::Fill).into()
}

pub fn view(a: &App, tab: Tab) -> El<'_> {
    let inside = match tab {
        Tab::Accounts => all_accounts(a),
        Tab::Models => keys(a),
        Tab::Mail => crate::mail::view(a),
        Tab::System => system(a),
        Tab::Tools => tools(a),
        Tab::Usage => crate::spent::view(a),
        Tab::General => general(a),
    };
    let mut all = column![].spacing(12).width(Length::Fill);
    if let Some(p) = &a.problem {
        all = all.push(container(painted(text::body(p.as_str()), in_bad)).padding([4, 2]));
    }
    let inside = all.push(text::title3(tab.name())).push(inside);
    scrollable(container(container(inside).padding(28).max_width(776)).center_x(Length::Fill)).width(Length::Fill).height(Length::Fill).into()
}

fn all_accounts(a: &App) -> El<'_> {
    let mut all = column![about(tr(
        "Logga in i webbläsaren med det konto du redan har. Inloggningen görs av tillverkarens eget program, som också sköter den; Loriner ser aldrig lösenord eller nycklar.",
        "Sign in in the browser with the account you already have. It is done by the maker's own program, which also keeps it; Loriner never sees passwords or keys.",
    ))]
    .spacing(10);
    for x in Account::ALL {
        all = all.push(account(a, x));
    }
    all.push(about(tr(
        "Claude kräver Pro, Max, Team eller Enterprise. Google går genom Antigravity; vill du hellre använda en Gemini-nyckel finns den under API-nycklar.",
        "Claude needs Pro, Max, Team or Enterprise. Google goes through Antigravity; for a Gemini key, see API keys.",
    )))
    .into()
}

/// An account with what can be done with it right now.
pub fn account(a: &App, x: Account) -> El<'_> {
    let s = &a.settings;
    let status = s.status.get(&x);
    let what = match x {
        Account::Claude => tr("Ditt Claude-abonnemang", "Your Claude subscription"),
        Account::Codex => tr("Ditt ChatGPT-konto", "Your ChatGPT account"),
        Account::Google => tr("Ditt Google-konto (Gemini)", "Your Google account (Gemini)"),
    };
    let words: El = match status {
        Some(Status::SignedIn(who)) => {
            let who = if who.is_empty() { tr("Inloggad", "Signed in").into() } else { who.clone() };
            row![dot(7.0, good), one(soft(who))].spacing(7).align_y(Alignment::Center).into()
        }
        Some(Status::Unknown(e)) => one(painted(text::caption(e.as_str()), in_warn)).into(),
        _ => soft(what).into(),
    };
    let job = s.jobs.get(&x);
    let button: El = match status {
        _ if job.is_some() => word(None, tr("Avbryt", "Cancel"), NORMAL, say(Message::GiveUp(x))),
        None => soft(tr("Tittar efter…", "Looking…")).into(),
        Some(Status::NotInstalled) => word(None, tr("Installera", "Install"), NORMAL, say(Message::MayInstall(Some(x)))),
        Some(Status::SignedIn(_)) if a.tab.is_none() => word(None, tr("Använd", "Use"), PRIMARY, All::Choose(Choice::new(x.engine(), ""))),
        Some(Status::SignedIn(_)) => word(None, tr("Logga ut", "Sign out"), QUIET, say(Message::SignOut(x))),
        Some(_) => word(Some(Icon::Out), tr("Logga in", "Sign in"), PRIMARY, say(Message::SignIn(x))),
    };
    let mut all = column![
        row![face(x, 34.0), column![text::heading(x.name()), words].width(Length::Fill), button].spacing(12).align_y(Alignment::Center)
    ]
    .spacing(12);
    if let Some(j) = job {
        all = all.push(working(x, j));
    } else if s.may_install == Some(x) {
        all = all.push(
            column![
                about(tr(
                    "Tillverkarens eget installationsprogram hämtas och körs, bara för dig och utan root:",
                    "The maker's own installer is fetched and run, only for you and without root:",
                )),
                container(mono(x.install_command())).padding([8, 12]).width(Length::Fill).class(filled(|t| shade(t, 0.06), 8.0)),
                row![
                    word(None, tr("Kör det", "Run it"), PRIMARY, say(Message::Install(x))),
                    word(None, tr("Nej", "No"), NORMAL, say(Message::MayInstall(None))),
                ]
                .spacing(8),
            ]
            .spacing(8),
        );
    }
    if let Some(e) = s.errors.get(&x) {
        all = all.push(painted(text::caption(e.as_str()), in_bad).wrapping(Wrapping::WordOrGlyph));
    }
    card(all)
}

fn working(x: Account, j: &Job) -> El<'_> {
    let mut all = column![].spacing(9);
    let going = if j.installing {
        tr("Installerar…", "Installing…")
    } else if j.page.is_some() {
        tr("Logga in på sidan som har öppnats i webbläsaren. Det här fönstret märker när det är klart.", "Sign in on the page that has opened in the browser. This window notices when it is done.")
    } else {
        tr("Öppnar webbläsaren…", "Opening the browser…")
    };
    all = all.push(row![dot(7.0, accent), about(going)].spacing(9).align_y(Alignment::Center));
    if j.installing {
        for l in &j.said {
            all = all.push(one(soft(l.as_str()).font(cosmic::font::mono())));
        }
    }
    if let Some(p) = &j.page {
        all = all.push(
            row![
                word(Some(Icon::Out), tr("Öppna sidan igen", "Open the page again"), NORMAL, All::Link(p.clone())),
                word(Some(Icon::Copy), tr("Kopiera adressen", "Copy the address"), QUIET, All::Copy(p.clone())),
            ]
            .spacing(8),
        );
    }
    if j.wants_code {
        let field = text_input::text_input(tr("Kod från sidan, om den visar en", "The code from the page, if it shows one"), j.text.as_str())
            .on_input(move |t| say(Message::Code(x, t)))
            .on_submit(move |_| say(Message::SendCode(x)))
            .width(Length::Fill);
        all = all.push(row![field, word(None, tr("Skicka", "Send"), NORMAL, say(Message::SendCode(x)))].spacing(8).align_y(Alignment::Center));
    }
    all.into()
}

fn keys(a: &App) -> El<'_> {
    let s = &a.settings;
    let search = s.search.trim().to_lowercase();
    let hit = |p: &&Provider| search.is_empty() || p.name.to_lowercase().contains(&search) || p.id.contains(&search);
    // Those that can be used come first.
    let (ready, rest): (Vec<_>, Vec<_>) = a.providers.iter().filter(hit).partition(|p| a.usable(p));
    let mut all = column![
        about(tr(
            "Nycklarna sparas i en fil som bara du kan läsa, och skickas bara till sin leverantör.",
            "The keys are kept in a file that only you can read, and are sent only to their provider.",
        )),
        row![
            search_field(tr("Sök leverantör", "Search for a provider"), s.search.as_str(), |t| say(Message::Search(t))),
            word(Some(Icon::Plus), tr("Egen leverantör", "Your own provider"), NORMAL, say(Message::Custom(!s.form.shown))),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(10);
    if s.form.shown {
        all = all.push(custom(&s.form));
    }
    for p in ready.into_iter().chain(rest) {
        all = all.push(provider(a, p));
    }
    all.into()
}

fn provider<'a>(a: &'a App, p: &'a Provider) -> El<'a> {
    let s = &a.settings;
    let from = a.keys.source(p);
    let state: El = if s.trying.contains(&p.id) {
        soft(tr("Provar nyckeln…", "Trying the key…")).into()
    } else {
        match (s.tried.get(&p.id), &from) {
            (Some(Ok(n)), _) => row![dot(7.0, good), soft(match search::service(&p.id) {
                Some(_) => tr("Fungerar", "It works").to_string(),
                None => format!("{} {n} {}", tr("Fungerar:", "It works:"), tr("modeller", "models")),
            })].spacing(7).align_y(Alignment::Center).into(),
            (Some(Err(e)), _) => painted(text::caption(e.as_str()), in_bad).wrapping(Wrapping::WordOrGlyph).into(),
            (None, KeyFrom::Saved) => row![dot(7.0, good), soft(tr("Nyckel sparad", "Key saved"))].spacing(7).align_y(Alignment::Center).into(),
            (None, KeyFrom::Environment) => row![dot(7.0, good), soft(tr("Nyckel från miljön", "Key from the environment"))].spacing(7).align_y(Alignment::Center).into(),
            (None, KeyFrom::Local) => one(soft(format!("{} · {}", tr("På den här datorn", "On this computer"), p.base))).into(),
            (None, KeyFrom::Missing) => one(soft(p.base.trim_start_matches("https://"))).into(),
        }
    };
    let mut buttons = row![].spacing(4).align_y(Alignment::Center);
    let open = s.key.as_deref() == Some(&p.id);
    match from {
        _ if p.custom && !open => {
            buttons = buttons
                .push(word(None, tr("Nyckel", "Key"), QUIET, say(Message::Key(Some(p.id.clone())))))
                .push(sign(Icon::Trash, tr("Ta bort leverantören", "Remove the provider"), QUIET, say(Message::RemoveCustom(p.id.clone()))));
        }
        _ if open => buttons = buttons.push(sign(Icon::Cross, tr("Stäng", "Close"), QUIET, say(Message::Key(None)))),
        KeyFrom::Saved => {
            buttons = buttons
                .push(word(None, tr("Byt", "Change"), QUIET, say(Message::Key(Some(p.id.clone())))))
                .push(sign(Icon::Trash, tr("Ta bort nyckeln", "Remove the key"), QUIET, say(Message::RemoveKey(p.id.clone()))));
        }
        KeyFrom::Local => buttons = buttons.push(word(None, tr("Prova", "Try"), QUIET, All::Refresh(p.id.clone()))),
        KeyFrom::Environment | KeyFrom::Missing => {
            buttons = buttons.push(word(Some(Icon::Plus), tr("Nyckel", "Key"), NORMAL, say(Message::Key(Some(p.id.clone())))));
        }
    }
    let mut all = column![
        row![tile(&p.name, 32.0), column![text::heading(p.name.as_str()), state].width(Length::Fill), buttons].spacing(12).align_y(Alignment::Center)
    ]
    .spacing(10);
    if p.local {
        // Whether it runs shows when it is tried.
        all = match a.lists.get(&p.id) {
            Some(List::Ready(l)) => all.push(soft(format!("{} {}", l.len(), tr("modeller", "models")))),
            Some(List::Failed(_)) => all.push(soft(tr("Svarar inte: den är inte igång.", "No answer: it is not running."))),
            Some(List::Loading) => all.push(soft(tr("Hämtar…", "Fetching…"))),
            None => all,
        };
    }
    if open {
        let id = p.id.clone();
        let field = secret(tr("Klistra in nyckeln", "Paste the key"), s.key_text.as_str(), |t| say(Message::KeyText(t)))
            .id(key_id())
            .on_submit(move |_| say(Message::SaveKey(id.clone())));
        let mut line = row![field].spacing(8).align_y(Alignment::Center);
        if let Some(page) = p.key_page.as_ref().filter(|p| !p.is_empty()) {
            line = line.push(word(Some(Icon::Out), tr("Skapa en", "Make one"), QUIET, All::Link(page.clone())));
        }
        all = all.push(line.push(word(None, tr("Spara", "Save"), PRIMARY, say(Message::SaveKey(p.id.clone())))));
    }
    card(all)
}

fn named<'a>(name: &'a str, field: impl Into<El<'a>>) -> El<'a> {
    column![soft(name), field.into()].spacing(4).width(Length::Fill).into()
}

fn custom(f: &Form) -> El<'_> {
    let input = |hint: &'static str, value: &str, to: fn(String) -> Message| -> El<'_> {
        text_input::text_input(hint, value.to_string()).on_input(move |t| say(to(t))).width(Length::Fill).into()
    };
    let mut wires = row![].spacing(6);
    for w in [Wire::Chat, Wire::Responses, Wire::Anthropic, Wire::Gemini] {
        let name = match w {
            Wire::Chat => "OpenAI Chat",
            Wire::Responses => "OpenAI Responses",
            Wire::Anthropic => "Anthropic",
            Wire::Gemini => "Gemini",
        };
        wires = wires.push(press(text::body(name), if f.wire == w { LIT } else { CHIP }, say(Message::Wire(w))));
    }
    let key: El = secret(tr("Om det behövs en", "If one is needed"), f.key.as_str(), |t| say(Message::CustomKey(t))).into();
    card(
        column![
            text::heading(tr("Egen leverantör", "Your own provider")),
            row![
                named(tr("Namn", "Name"), input("Min server", &f.name, Message::Name)),
                named(tr("Adress", "Address"), input("https://…/v1", &f.base, Message::Base)),
            ]
            .spacing(10),
            named(tr("Protokoll", "Protocol"), wires.wrap()),
            row![
                named(tr("API-nyckel", "API key"), key),
                named(tr("Modeller, om listan inte går att hämta", "Models, if the list cannot be fetched"), input(tr("modell-1, modell-2", "model-1, model-2"), &f.models, Message::CustomModels)),
            ]
            .spacing(10),
            row![
                word(None, tr("Lägg till", "Add"), PRIMARY, say(Message::AddCustom)),
                word(None, tr("Avbryt", "Cancel"), NORMAL, say(Message::Custom(false))),
            ]
            .spacing(8),
        ]
        .spacing(12),
    )
}

fn switch<'a>(name: &'a str, words: &'a str, on: bool, to: impl Fn(bool) -> Message + 'a) -> El<'a> {
    row![
        column![text::heading(name), about(words)].spacing(2).width(Length::Fill),
        toggler(on).on_toggle(move |v| say(to(v))),
    ]
    .spacing(14)
    .align_y(Alignment::Center)
    .into()
}

fn system(a: &App) -> El<'_> {
    let agent = match loriner_core::system::agent() {
        Ok(g) => {
            let model = loriner_core::system::agent_model().unwrap_or_default();
            row![dot(7.0, good), one(soft(format!("{model} · {}", g.url)))].spacing(7).align_y(Alignment::Center)
        }
        Err(e) => row![dot(7.0, warn), soft(e).wrapping(Wrapping::WordOrGlyph)].spacing(7).align_y(Alignment::Center),
    };
    let port = loriner_core::system::local_port().map_or_else(String::new, |p| format!("127.0.0.1:{p}"));
    column![
        about(tr(
            "Det här bygget har en egen AI. Den går att använda härifrån också.",
            "This system has an AI of its own. It can be used from here too.",
        )),
        card(
            row![
                badge(Icon::Chip, 34.0),
                column![text::heading(tr("Systemagenten", "The system agent")), agent].width(Length::Fill),
                word(None, tr("Använd", "Use"), NORMAL, All::Choose(Choice::new(loriner_core::engine::SYSTEM, ""))),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ),
        card(
            row![
                badge(Icon::Spark, 34.0),
                column![text::heading(tr("Den lokala modellen", "The local model")), soft(port)].width(Length::Fill),
                word(None, tr("Välj modell", "Choose a model"), NORMAL, All::Picker(true)),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ),
        card(switch(
            tr("Låt alla modeller titta på systemet", "Let every model look at the system"),
            tr(
                "Tjänster, paket, nätverk och hårdvara, bara för att läsa. Det som läses skickas till den leverantör du har valt.",
                "Services, packages, network and hardware, for reading only. What is read is sent to the provider you have chosen.",
            ),
            a.config.system_tools,
            Message::SystemTools,
        )),
    ]
    .spacing(10)
    .into()
}

const SEARXNG: &str = "searxng";

/// What the agents search the web with.
fn searching(a: &App) -> El<'_> {
    let s = &a.settings;
    let with = match search::engine(&a.config, &a.keys) {
        Some(e) => format!("{} {}.", tr("Agenterna söker med", "The agents search with"), e.name),
        None => tr("Med en av de här kan agenterna söka på nätet.", "With one of these, the agents can search the web.").into(),
    };
    let mut all = column![
        text::heading(tr("Webbsökning", "Web search")),
        soft(format!(
            "{with} {}",
            tr(
                "De frågar inte först, och det de söker efter skickas till tjänsten. Claude, Codex och Google söker med sitt eget.",
                "They do not ask first, and what they search for is sent to the service. Claude, Codex and Google search with their own.",
            )
        ))
        .wrapping(Wrapping::WordOrGlyph)
        .width(Length::Fill),
    ]
    .spacing(10);
    for p in search::services() {
        all = all.push(provider(a, p));
    }
    let at = a.config.search.as_str();
    let own = at.contains("://");
    let state: El = match s.tried.get(SEARXNG) {
        _ if s.trying.contains(SEARXNG) => soft(tr("Provar…", "Trying…")).into(),
        Some(Err(e)) => painted(text::caption(e.as_str()), in_bad).wrapping(Wrapping::WordOrGlyph).into(),
        _ if own => row![dot(7.0, good), one(soft(at))].spacing(7).align_y(Alignment::Center).into(),
        _ => soft(tr("En egen söktjänst, utan nyckel", "A search service of your own, without a key")).into(),
    };
    let mut line = row![tile("SearXNG", 32.0), column![text::heading("SearXNG"), state].width(Length::Fill)].spacing(12).align_y(Alignment::Center);
    if own {
        // The field is empty: nothing is what is saved.
        line = line.push(sign(Icon::Trash, tr("Ta bort", "Remove"), QUIET, say(Message::SaveSearchAt)));
        return all.push(card(line)).into();
    }
    let field = text_input::text_input("https://searx…", s.search_at.as_str())
        .on_input(|t| say(Message::SearchAt(t)))
        .on_submit(|_| say(Message::SaveSearchAt))
        .width(Length::Fill);
    let save = row![field, word(None, tr("Spara", "Save"), NORMAL, say(Message::SaveSearchAt))].spacing(8).align_y(Alignment::Center);
    all.push(card(column![line, save].spacing(10))).into()
}

fn tools(a: &App) -> El<'_> {
    let mut all = column![searching(a), space::vertical().height(8), text::heading("MCP"), about(tr(
        "MCP-servrar ger modellerna fler verktyg. De startas som program på den här datorn och gäller från nästa samtal.",
        "MCP servers give the models more tools. They are started as programs on this computer, and hold from the next conversation.",
    ))]
    .spacing(10);
    for (name, m) in &a.config.mcp {
        let line = std::iter::once(&m.command).chain(&m.args).cloned().collect::<Vec<_>>().join(" ");
        all = all.push(card(
            row![
                colored(Icon::Plug, 18, soft_ink),
                column![text::heading(name.as_str()), one(soft(line).font(cosmic::font::mono()))].width(Length::Fill),
                toggler(m.on).on_toggle(|on| say(Message::Server(name.clone(), on))),
                sign(Icon::Trash, tr("Ta bort", "Remove"), QUIET, say(Message::RemoveServer(name.clone()))),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ));
    }
    let (name, command, env) = &a.settings.server;
    let input = |hint: &'static str, value: &'_ str, to: fn(String) -> Message| -> El<'_> {
        text_input::text_input(hint, value.to_string()).on_input(move |t| say(to(t))).width(Length::Fill).into()
    };
    all.push(card(
        column![
            text::heading(tr("Lägg till en server", "Add a server")),
            named(tr("Namn", "Name"), input("github", name, Message::ServerName)),
            named(tr("Kommando", "Command"), input("npx -y @modelcontextprotocol/server-…", command, Message::ServerCommand)),
            named(tr("Miljövariabler, om det behövs", "Environment variables, if needed"), input("TOKEN=…", env, Message::ServerEnv)),
            row![word(None, tr("Lägg till", "Add"), PRIMARY, say(Message::AddServer))],
        ]
        .spacing(12),
    ))
    .into()
}

fn general(a: &App) -> El<'_> {
    let field = TextEditor::new(&a.settings.instructions)
        .placeholder(tr("T.ex. Svara kort. Skriv kommentarer på svenska.", "E.g. Answer briefly. Write comments in English."))
        .on_action(|x| say(Message::Instructions(x)))
        .padding(12)
        .size(14)
        .min_height(120)
        .max_height(320)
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
        });
    let changed = a.settings.instructions.text().trim() != a.config.instructions;
    let file = |name: &'static str, p: String| row![soft(name).width(140), soft(p).font(cosmic::font::mono())].spacing(8);
    let mut languages = row![].spacing(6);
    for l in Language::ALL {
        let look = if l == a.config.language { LIT } else { CHIP };
        languages = languages.push(press(text::body(l.name()), look, say(Message::Language(l))).padding([7, 12]));
    }
    column![
        card(
            column![
                // In both, for the one who cannot read the other.
                text::heading("Språk · Language"),
                about(tr("Gäller fönstret och terminalen. Modellerna svarar på det språk du skriver.", "For the window and the terminal. The models answer in the language you write in.")),
                languages.wrap(),
            ]
            .spacing(10),
        ),
        card(
            column![
                text::heading(tr("Egna instruktioner", "Your own instructions")),
                about(tr(
                    "Följer med varje fråga, till alla modeller. En AGENTS.md eller CLAUDE.md i mappen läses också.",
                    "Goes with every question, to every model. An AGENTS.md or CLAUDE.md in the folder is read too.",
                )),
                field,
                row![word(None, tr("Spara", "Save"), PRIMARY, changed.then(|| say(Message::SaveInstructions)))],
            ]
            .spacing(10),
        ),
        card(
            column![
                text::heading(tr("Filer", "Files")),
                file(tr("Inställningar", "Settings"), paths::short(&Config::path())),
                file(tr("Samtal", "Conversations"), paths::short(&loriner_core::session::folder())),
            ]
            .spacing(6),
        ),
        card(
            row![
                mark(40),
                column![text::heading(format!("Loriner {}", env!("CARGO_PKG_VERSION"))), soft(tr("En agent för Linux, skriven i Rust", "An agent for Linux, written in Rust"))]
                    .width(Length::Fill),
                press(
                    row![icon(Icon::Out, 14), text::body("GitHub")].spacing(7).align_y(Alignment::Center),
                    QUIET,
                    All::Link(env!("CARGO_PKG_REPOSITORY").into()),
                ),
            ]
            .spacing(12)
            .align_y(Alignment::Center),
        ),
        space::vertical().height(4),
    ]
    .spacing(10)
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_command_line_is_taken_apart() {
        assert_eq!(split("npx -y  server 'en mapp' \"\""), ["npx", "-y", "server", "en mapp", ""]);
        assert!(split("  ").is_empty());
    }

    #[test]
    fn a_tried_key_is_told_once() {
        let mut s = Settings::new(&Config::default());
        assert!(!s.trying("deepseek", &Ok(Vec::new())));
        s.trying.insert("deepseek".into());
        assert!(!s.trying("deepseek", &Err("401".into())));
        assert_eq!(s.tried["deepseek"], Err("401".into()));
        s.trying.insert("deepseek".into());
        assert!(s.trying("deepseek", &Ok(Vec::new())));
    }
}
