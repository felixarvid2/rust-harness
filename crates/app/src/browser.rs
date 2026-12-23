//! An agent's browser in the window: what is on its screen, as it changes. The
//! user can take over, sign in somewhere, and hand it back.

use cosmic::{
    Task,
    iced::{
        Alignment, Color, Length, Subscription,
        event::{self as happenings, Event as Happening},
        futures::{self, StreamExt},
        keyboard::{self, Key, key::Named},
        mouse::{Interaction, ScrollDelta},
        widget::row,
    },
    widget::{self, column, container, image, mouse_area, responsive, space, text, text_input},
};
use loriner_core::{
    browser::{self, Line, SIZE, keys},
    tools::unbase64,
    words::tr,
};
use serde_json::{Value, json};

use crate::{
    agents::{self, Page},
    app::{App, Message as All},
    icons::{Icon, colored},
    style::*,
};

#[derive(Debug, Clone)]
pub enum Message {
    /// Show the browser of this agent, or the one of the conversations: "".
    /// The tabs of the conversation named come first.
    Show(String, Option<String>),
    Line(u64, Line),
    Said(u64, Value),
    Closed(u64, Option<String>),
    Attached(u64, String, Result<Value, String>),
    Tab(String),
    CloseTab(String),
    Take(bool),
    Address(String),
    Go,
    Move(&'static str),
    Pointer(f32, f32),
    Button(bool),
    Wheel(ScrollDelta),
    Key(String, Option<String>),
    Pasted(Option<String>),
}

impl From<Message> for All {
    fn from(m: Message) -> All {
        All::Browser(m)
    }
}

struct Tab {
    id: String,
    who: Option<String>,
    url: String,
    title: String,
}

/// The browser that is on the screen.
#[derive(Default)]
pub struct Watched {
    /// Each time one is shown has a number, so that what comes late is not
    /// taken for the next one's.
    turn: u64,
    line: Option<Line>,
    tabs: Vec<Tab>,
    tab: Option<String>,
    session: Option<String>,
    prefer: Option<String>,
    frame: Option<image::Handle>,
    /// The page's size in its own points, which clicks are counted in.
    size: (f32, f32),
    pub held: bool,
    address: String,
    pointer: (f32, f32),
    problem: Option<String>,
    /// It was started from here, for the user to use.
    begun: bool,
}

impl Watched {
    /// It is not looked at any more, and the agent has it to itself again.
    pub fn let_go(&mut self) {
        if self.turn > 0 && (self.line.is_some() || self.problem.is_some()) {
            *self = Self { turn: self.turn + 1, ..Self::default() };
        }
    }

    fn send(&self, method: &str, params: Value) {
        if let (Some(l), Some(s)) = (&self.line, &self.session) {
            l.send(Some(s), method, params);
        }
    }

    fn mouse(&self, kind: &str, more: Value) {
        let mut p = json!({"type": kind, "x": self.pointer.0, "y": self.pointer.1});
        for (k, v) in more.as_object().into_iter().flatten() {
            p[k] = v.clone();
        }
        self.send("Input.dispatchMouseEvent", p);
    }

    /// The tabs as they are now. Returns the one to show, if it is another.
    fn take(&mut self, tabs: &Value) -> Option<String> {
        let text = |t: &Value, k: &str| t[k].as_str().unwrap_or_default().to_string();
        let new: Vec<Tab> = tabs
            .as_array()
            .into_iter()
            .flatten()
            .map(|t| Tab { id: text(t, "id"), who: t["who"].as_str().map(str::to_string), url: text(t, "url"), title: text(t, "title") })
            .collect();
        let first = self.tabs.is_empty();
        // One that has just been opened is where something happens.
        let opened = new.iter().rfind(|t| !self.tabs.iter().any(|o| o.id == t.id)).map(|t| t.id.clone());
        let wanted = new.iter().rfind(|t| t.who.is_some() && t.who == self.prefer).map(|t| t.id.clone());
        let still = self.tab.clone().filter(|id| new.iter().any(|t| t.id == *id));
        let show = if first { wanted.or(opened) } else { opened.or(still) }.or_else(|| new.last().map(|t| t.id.clone()));
        self.tabs = new;
        if let Some(t) = show.as_ref().and_then(|id| self.tabs.iter().find(|t| t.id == *id))
            && !self.held
        {
            self.address.clone_from(&t.url);
        }
        show.filter(|id| self.tab.as_ref() != Some(id))
    }
}

impl App {
    pub fn update_browser(&mut self, m: Message) -> Task<All> {
        let w = &mut self.agents.watched;
        let turn = w.turn;
        match m {
            Message::Show(of, prefer) => {
                let profile = if of.is_empty() { browser::shared() } else { self.agents.home.browser(&of) };
                let begun = !browser::is_going(&profile);
                *w = Watched { turn: turn + 1, prefer, begun, ..Watched::default() };
                let turn = w.turn;
                self.agents.page = Some(Page::Browser(of));
                (self.tab, self.menu, self.problem) = (None, None, None);
                if self.narrow() {
                    self.close_side();
                }
                let said = futures::stream::once(async move { Line::open(&profile).await }).flat_map(move |l| match l {
                    Ok((line, events)) => {
                        let end = futures::stream::once(async move { Message::Closed(turn, None) });
                        let said = futures::stream::unfold(events, move |mut e| async move { Some((Message::Said(turn, e.recv().await?), e)) });
                        futures::stream::once(async move { Message::Line(turn, line) }).chain(said).chain(end).boxed()
                    }
                    Err(e) => futures::stream::once(async move { Message::Closed(turn, Some(e)) }).boxed(),
                });
                return Task::stream(said.map(All::from));
            }
            Message::Line(t, line) if t == turn => {
                w.line = Some(line.clone());
                let begun = w.begun;
                return cosmic::task::future(async move {
                    if begun {
                        let _ = line.call(None, "Keeper.hold", json!({"on": true})).await;
                    }
                    let tabs = line.call(None, "Keeper.tabs", json!({})).await.unwrap_or_default();
                    All::from(Message::Said(t, json!({"method": "Keeper.tabs", "params": {"tabs": tabs, "held": begun}})))
                });
            }
            Message::Said(t, v) if t == turn => {
                let p = &v["params"];
                match v["method"].as_str().unwrap_or_default() {
                    "Keeper.tabs" => {
                        // Somebody else may have it.
                        w.held &= p["held"] == true;
                        w.held |= w.begun && p["held"] == true;
                        if let Some(tab) = w.take(&p["tabs"]) {
                            return self.attach(tab);
                        }
                    }
                    "Page.screencastFrame" if v["sessionId"].as_str() == w.session.as_deref() => {
                        w.send("Page.screencastFrameAck", json!({"sessionId": p["sessionId"]}));
                        let of = |k: &str| p["metadata"][k].as_f64().filter(|n| *n > 0.0).map(|n| n as f32);
                        w.size = (of("deviceWidth").unwrap_or(SIZE.0 as f32), of("deviceHeight").unwrap_or(SIZE.1 as f32));
                        w.frame = p["data"].as_str().and_then(unbase64).map(image::Handle::from_bytes);
                    }
                    // The agent answers its own; the user's are answered here.
                    "Page.javascriptDialogOpening" if w.held => w.send("Page.handleJavaScriptDialog", json!({"accept": true})),
                    _ => {}
                }
            }
            Message::Closed(t, why) if t == turn => {
                let problem = why.unwrap_or_else(|| tr("Webbläsaren är stängd. Den öppnas igen när den behövs.", "The browser is closed. It is opened again when it is needed.").into());
                *w = Watched { turn: turn + 1, problem: Some(problem), ..Watched::default() };
            }
            Message::Attached(t, tab, Ok(v)) if t == turn && w.tab.as_ref() == Some(&tab) => {
                w.session = v["sessionId"].as_str().map(str::to_string);
                w.send("Page.enable", json!({}));
                w.send("Emulation.setDeviceMetricsOverride", json!({"width": SIZE.0, "height": SIZE.1, "deviceScaleFactor": 1, "mobile": false}));
                w.send("Page.startScreencast", json!({"format": "jpeg", "quality": 80, "maxWidth": SIZE.0, "maxHeight": SIZE.1}));
            }
            Message::Attached(_, _, Err(e)) => w.problem = Some(e),
            Message::Tab(id) => return self.attach(id),
            Message::CloseTab(id) => {
                if let Some(l) = w.line.as_ref().filter(|_| w.tabs.len() > 1) {
                    l.send(None, "Target.closeTarget", json!({"targetId": id}));
                }
            }
            Message::Take(on) => {
                w.held = on;
                w.begun = false;
                if let Some(l) = &w.line {
                    l.send(None, "Keeper.hold", json!({"on": on}));
                }
            }
            Message::Address(t) => w.address = t,
            Message::Go => {
                let t = w.address.trim();
                let url = if t.contains("://") { t.to_string() } else { format!("https://{t}") };
                if url.starts_with("http://") || url.starts_with("https://") {
                    w.send("Page.navigate", json!({"url": url}));
                    w.address = url;
                }
            }
            Message::Move("reload") => w.send("Page.reload", json!({})),
            Message::Move(by) => w.send("Runtime.evaluate", json!({"expression": format!("history.{by}()")})),
            Message::Pointer(x, y) => {
                w.pointer = (x, y);
                if w.held {
                    w.mouse("mouseMoved", json!({"button": "none"}));
                }
            }
            Message::Button(down) if w.held => {
                let kind = if down { "mousePressed" } else { "mouseReleased" };
                w.mouse(kind, json!({"button": "left", "buttons": u8::from(down), "clickCount": 1}));
            }
            Message::Wheel(d) if w.held => {
                let (x, y) = match d {
                    ScrollDelta::Lines { x, y } => (x * 60.0, y * 60.0),
                    ScrollDelta::Pixels { x, y } => (x, y),
                };
                w.mouse("mouseWheel", json!({"deltaX": -x, "deltaY": -y}));
            }
            Message::Key(k, _) if w.held && k == "Control+v" => {
                return cosmic::iced::clipboard::read().map(|t| All::from(Message::Pasted(t)));
            }
            Message::Key(k, text) if w.held => match text {
                // Letters that take more than one key are written as they are.
                Some(t) => w.send("Input.insertText", json!({"text": t})),
                None => {
                    for one in keys::press(&k).into_iter().flatten() {
                        w.send("Input.dispatchKeyEvent", one);
                    }
                }
            },
            Message::Pasted(Some(t)) if w.held => w.send("Input.insertText", json!({"text": t})),
            _ => {}
        }
        Task::none()
    }

    fn attach(&mut self, tab: String) -> Task<All> {
        let w = &mut self.agents.watched;
        w.send("Page.stopScreencast", json!({}));
        (w.session, w.frame) = (None, None);
        if let Some(t) = w.tabs.iter().find(|t| t.id == tab) {
            w.address.clone_from(&t.url);
        }
        w.tab = Some(tab.clone());
        let (Some(line), turn) = (w.line.clone(), w.turn) else { return Task::none() };
        cosmic::task::future(async move {
            let done = line.call(None, "Target.attachToTarget", json!({"targetId": tab, "flatten": true})).await;
            All::from(Message::Attached(turn, tab, done))
        })
    }
}

/// While the user has it, what is typed goes there.
pub fn typed() -> Subscription<All> {
    happenings::listen_with(|e, status, _| match e {
        Happening::Keyboard(keyboard::Event::KeyPressed { key, modifiers, text, .. }) if status == happenings::Status::Ignored => {
            let name = match &key {
                Key::Named(Named::Control | Named::Shift | Named::Alt | Named::AltGraph | Named::Super | Named::CapsLock) => return None,
                Key::Named(n) => format!("{n:?}"),
                Key::Character(c) => c.to_string(),
                Key::Unidentified => String::new(),
            };
            // With Control it is a command. AltGr is also Control and Alt.
            let command = modifiers.control() != modifiers.alt();
            if let Some(t) = text.filter(|t| !command && !t.chars().any(char::is_control) && t.as_str() != " ") {
                return Some(Message::Key(name, Some(t.to_string())).into());
            }
            let held = [(modifiers.control(), "Control+"), (modifiers.alt(), "Alt+"), (modifiers.shift(), "Shift+")];
            let held: String = held.into_iter().filter(|(on, _)| *on).map(|(_, n)| n).collect();
            Some(Message::Key(format!("{held}{name}"), None).into())
        }
        _ => None,
    })
}

/// To the browser of an agent, or of the conversations.
pub fn button<'a>(of: &str, who: Option<String>) -> El<'a> {
    sign(Icon::Globe, tr("Se webbläsaren", "See the browser"), QUIET, All::from(Message::Show(of.into(), who)))
}

pub fn title<'a>(a: &'a App, of: &str) -> &'a str {
    a.agents.get(of).map_or(tr("Samtalens webbläsare", "The conversations' browser"), |s| s.bot.name.as_str())
}

pub fn view<'a>(a: &'a App, of: &'a str) -> El<'a> {
    let w = &a.agents.watched;
    let small = a.width < 700.0;
    let quiet = |i, about, m| sign(i, about, QUIET, w.held.then(|| All::from(m)));
    let back = agents::Message::Show((!of.is_empty()).then(|| Page::One(of.into(), agents::Part::Activity)));
    let mut top = row![
        sign(Icon::Cross, tr("Stäng", "Close"), QUIET, agents::say(back)),
        quiet(Icon::Left, tr("Bakåt", "Back"), Message::Move("back")),
        quiet(Icon::Again, tr("Ladda om", "Reload"), Message::Move("reload")),
    ]
    .spacing(4)
    .align_y(Alignment::Center);
    let mut address = text_input::text_input(tr("Adress", "Address"), w.address.as_str()).width(Length::Fill);
    if w.held {
        address = address.on_input(|t| Message::Address(t).into()).on_submit(|_| Message::Go.into());
    }
    top = top.push(address);
    top = top.push(match (w.line.is_some(), w.held) {
        (false, _) => space::horizontal().width(0).into(),
        (true, true) => word(Some(Icon::Check), tr("Lämna tillbaka", "Hand back"), PRIMARY, All::from(Message::Take(false))),
        (true, false) => word(Some(Icon::Person), tr("Ta över", "Take over"), NORMAL, All::from(Message::Take(true))),
    });
    let mut all = column![top].spacing(10);
    if w.tabs.len() > 1 {
        let mut line = row![].spacing(4);
        for t in &w.tabs {
            let name = if t.title.is_empty() { t.url.as_str() } else { t.title.as_str() };
            let on = w.tab.as_ref() == Some(&t.id);
            let inside = container(one(text::caption(name))).max_width(if small { 90 } else { 160 });
            line = line.push(press(inside, if on { CHOSEN } else { QUIET }, All::from(Message::Tab(t.id.clone()))).padding([6, 10]));
            if on && w.held {
                line = line.push(sign(Icon::Cross, tr("Stäng fliken", "Close the tab"), QUIET, All::from(Message::CloseTab(t.id.clone()))));
            }
        }
        all = all.push(line.wrap());
    }
    if w.held {
        all = all.push(
            row![
                colored(Icon::Person, 15, accent),
                soft(tr(
                    "Du styr. Agenten väntar tills du lämnar tillbaka. Det du loggar in på finns kvar till nästa gång.",
                    "You are in control. The agent waits until you hand it back. What you sign in to is kept until the next time.",
                ))
                .width(Length::Fill),
            ]
            .spacing(8)
            .align_y(Alignment::Center)
            .padding([0, 4]),
        );
    }
    let screen: El = match (&w.frame, &w.problem) {
        (Some(f), _) => responsive(move |room| {
            let scale = (room.width / w.size.0).min(room.height / w.size.1);
            let (wide, high) = (w.size.0 * scale, w.size.1 * scale);
            let picture = widget::image(f.clone()).width(wide).height(high).content_fit(cosmic::iced::ContentFit::Fill);
            let area = mouse_area(picture)
                .on_move(move |p| Message::Pointer(p.x / scale, p.y / scale).into())
                .on_press(Message::Button(true).into())
                .on_release(Message::Button(false).into())
                .on_scroll(|d| Message::Wheel(d).into())
                .interaction(if w.held { Interaction::Pointer } else { Interaction::Idle });
            container(area).center_x(Length::Fill).into()
        })
        .into(),
        (None, Some(p)) => container(soft(p.as_str())).center(Length::Fill).into(),
        _ => container(soft(tr("Öppnar webbläsaren…", "Opening the browser…"))).center(Length::Fill).into(),
    };
    let held = w.held;
    let line = move |t: &cosmic::Theme| if held { accent(t) } else { Color { a: 0.12, ..ink(t) } };
    let frame = container(screen).padding(4).width(Length::Fill).height(Length::Fill).class(lined(raised, line, 10.0));
    container(all.push(frame)).padding([10, 18, 18, 18]).into()
}
