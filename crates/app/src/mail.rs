//! Settings: the mailboxes that agents may be let in to.

use cosmic::{
    Task,
    iced::{Alignment, Length, core::text::Wrapping, task},
    widget::{column, container, row, text, text_input},
};
use loriner_core::{
    accounts::Step,
    mail::{self, Mailbox},
    words::tr,
};
use tokio::sync::mpsc;

use crate::{
    app::{App, Message as All},
    icons::Icon,
    style::*,
};

#[derive(Debug, Clone)]
pub enum Message {
    MayInstall(bool),
    Install,
    Said(Step),
    Installed(Result<(), String>),
    Show(bool),
    /// A new password for one that is connected.
    Again(String),
    Address(String),
    Name(String),
    Password(String),
    Connect,
    Connected(Result<(), String>),
    GiveUp,
    Remove(String),
}

impl From<Message> for All {
    fn from(m: Message) -> Self {
        All::Mail(m)
    }
}

#[derive(Default)]
pub struct Form {
    /// Himalaya is there. Looked for when the settings are opened.
    installed: bool,
    may_install: bool,
    shown: bool,
    address: String,
    name: String,
    password: String,
    /// What is going on, until it is done or let go of.
    work: Option<Work>,
    said: String,
    error: Option<String>,
    /// What is being tried: address, mailbox and password. The fields may be
    /// written in meanwhile.
    trying: Option<(String, Mailbox, String)>,
}

struct Work(task::Handle);

impl Drop for Work {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Form {
    pub fn look(&mut self) {
        self.installed = mail::program().is_some();
    }

    fn begin(&mut self, t: Task<All>) -> Task<All> {
        let (t, handle) = t.abortable();
        self.error = None;
        self.said.clear();
        self.work = Some(Work(handle));
        t
    }
}

impl App {
    pub fn update_mail(&mut self, m: Message) -> Task<All> {
        let f = &mut self.settings.mail;
        match m {
            Message::MayInstall(on) => f.may_install = on,
            Message::Install => {
                f.may_install = false;
                let (steps, mut told) = mpsc::unbounded_channel();
                let work = cosmic::task::future(async move { All::from(Message::Installed(mail::install(steps).await)) });
                let news = futures::stream::poll_fn(move |c| told.poll_recv(c));
                let news = Task::stream(futures::StreamExt::map(news, |s| All::from(Message::Said(s))));
                return f.begin(Task::batch([work, news]));
            }
            Message::Said(Step::Said(t)) => f.said = t,
            Message::Said(_) => {}
            Message::Installed(done) => {
                f.work = None;
                f.look();
                match done {
                    Ok(()) => f.shown = true,
                    Err(e) => f.error = Some(e),
                }
            }
            Message::Show(on) => {
                f.shown = on;
                f.error = None;
                f.password.clear();
            }
            Message::Again(address) => {
                f.shown = true;
                f.error = None;
                f.password.clear();
                f.name = self.config.mail.get(&address).map(|m| m.name.clone()).unwrap_or_default();
                f.address = address;
            }
            Message::Address(t) => f.address = t,
            Message::Name(t) => f.name = t,
            Message::Password(t) => f.password = t,
            Message::Connect => {
                let password = mail::password(&f.password);
                let address = match mail::address(&f.address) {
                    Ok(a) if !password.is_empty() => a,
                    Ok(_) => return Task::none(),
                    Err(e) => {
                        f.error = Some(e);
                        return Task::none();
                    }
                };
                f.address.clone_from(&address);
                let m = Mailbox { name: f.name.trim().into(), ..self.config.mail.get(&address).cloned().unwrap_or_default() };
                f.trying = Some((address.clone(), m.clone(), password.clone()));
                return f.begin(cosmic::task::future(async move { All::from(Message::Connected(mail::check(&address, &m, &password).await)) }));
            }
            Message::Connected(done) => {
                f.work = None;
                if let Err(e) = done {
                    f.error = Some(e);
                    return Task::none();
                }
                let Some((address, m, password)) = f.trying.take() else { return Task::none() };
                *f = Form { installed: f.installed, ..Form::default() };
                if let Err(e) = self.keys.set(&mail::key_name(&address), &password) {
                    self.problem = Some(e);
                    return Task::none();
                }
                self.config.mail.insert(address.clone(), m);
                self.save_config();
                return self.toast(format!("{address}: {}", tr("ansluten", "connected")));
            }
            Message::GiveUp => f.work = None,
            Message::Remove(address) => {
                self.config.mail.remove(&address);
                self.save_config();
                mail::forget(&address);
                if let Err(e) = self.keys.remove(&mail::key_name(&address)) {
                    self.problem = Some(e);
                }
            }
        }
        Task::none()
    }
}

fn say(m: Message) -> All {
    All::Mail(m)
}

fn about<'a>(t: &'a str) -> El<'a> {
    soft(t).wrapping(Wrapping::WordOrGlyph).width(Length::Fill).into()
}

fn field<'a>(name: &'a str, hint: &'a str, value: &'a str, to: fn(String) -> Message) -> El<'a> {
    let input = text_input::text_input(hint, value).on_input(move |t| say(to(t))).on_submit(|_| say(Message::Connect)).width(Length::Fill);
    column![soft(name), input].spacing(4).width(Length::Fill).into()
}

pub fn view(a: &App) -> El<'_> {
    let f = &a.settings.mail;
    let mut all = column![about(tr(
        "Agenterna kan söka, läsa, sortera och skriva brev i din Gmail. Programmet Himalaya talar med Googles servrar. Det en agent läser skickas till den modell du har valt.",
        "The agents can search, read, sort and write in your Gmail. The program Himalaya speaks with Google's servers. What an agent reads is sent to the model you have chosen.",
    ))]
    .spacing(10);
    for (address, m) in &a.config.mail {
        let has_key = a.keys.named(&mail::key_name(address)).is_some();
        let state = match (f.installed, has_key) {
            (false, _) => tr("Himalaya saknas", "Himalaya is missing"),
            (_, false) => tr("Applösenordet saknas", "The app password is missing"),
            _ if m.name.is_empty() => tr("Ansluten", "Connected"),
            _ => m.name.as_str(),
        };
        let light = if f.installed && has_key { dot(7.0, good) } else { dot(7.0, warn) };
        all = all.push(card(
            row![
                badge(Icon::Letter, 34.0),
                column![text::heading(address.as_str()), row![light, one(soft(state))].spacing(7).align_y(Alignment::Center)].width(Length::Fill),
                sign(Icon::Key, tr("Nytt applösenord", "New app password"), QUIET, say(Message::Again(address.clone()))),
                sign(Icon::Trash, tr("Koppla från", "Disconnect"), QUIET, say(Message::Remove(address.clone()))),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ));
    }
    all = all.push(if f.installed { connect(f, a.config.mail.is_empty()) } else { install(f) });
    all.push(about(tr(
        "Innan ett brev skickas visas det i sin helhet, med alla mottagare, utom i läget Helt själv. Vad en självständig agent får göra utan att fråga väljer du i dess inställningar.",
        "Before a letter is sent it is shown in full, with everyone it goes to, except in the mode On its own. What a standing agent may do without asking is chosen in its settings.",
    )))
    .into()
}

fn trouble(f: &Form) -> Option<El<'_>> {
    let e = f.error.as_deref()?;
    Some(painted(text::caption(e), in_bad).wrapping(Wrapping::WordOrGlyph).into())
}

fn install(f: &Form) -> El<'_> {
    let button: El = match (&f.work, f.may_install) {
        (Some(_), _) => word(None, tr("Avbryt", "Cancel"), NORMAL, say(Message::GiveUp)),
        (None, false) => word(None, tr("Installera", "Install"), PRIMARY, say(Message::MayInstall(true))),
        _ => row![].into(),
    };
    let what = if f.work.is_some() { tr("Installerar…", "Installing…") } else { tr("Behövs för e-posten", "Needed for the mail") };
    let mut all = column![
        row![badge(Icon::Letter, 34.0), column![text::heading("Himalaya"), soft(what)].width(Length::Fill), button].spacing(12).align_y(Alignment::Center)
    ]
    .spacing(12);
    if f.work.is_some() && !f.said.is_empty() {
        all = all.push(one(soft(f.said.as_str()).font(cosmic::font::mono())));
    }
    if f.may_install {
        all = all.push(about(tr(
            "Version 3.0.0 hämtas från projektets GitHub, kontrolleras och läggs i ~/.local/bin, bara för dig och utan root:",
            "Version 3.0.0 is fetched from the project's GitHub, checked and put in ~/.local/bin, only for you and without root:",
        )));
        all = all.push(container(mono(mail::install_command())).padding([8, 12]).width(Length::Fill).class(filled(|t| shade(t, 0.06), 8.0)));
        all = all.push(
            row![
                word(None, tr("Kör det", "Run it"), PRIMARY, say(Message::Install)),
                word(None, tr("Nej", "No"), NORMAL, say(Message::MayInstall(false))),
            ]
            .spacing(8),
        );
    }
    card(all.push_maybe(trouble(f)))
}

fn connect(f: &Form, first: bool) -> El<'_> {
    if !f.shown && !first {
        return row![word(Some(Icon::Plus), tr("Anslut en till", "Connect another"), NORMAL, say(Message::Show(true)))].into();
    }
    let password = secret(tr("16 bokstäver", "16 letters"), f.password.as_str(), |t| say(Message::Password(t))).on_submit(|_| say(Message::Connect));
    let ready = f.work.is_none() && !f.address.trim().is_empty() && !f.password.trim().is_empty();
    let mut buttons = row![word(None, tr("Anslut", "Connect"), PRIMARY, ready.then(|| say(Message::Connect)))].spacing(8).align_y(Alignment::Center);
    if f.work.is_some() {
        buttons = buttons.push(word(None, tr("Avbryt", "Cancel"), NORMAL, say(Message::GiveUp))).push(soft(tr("Loggar in…", "Signing in…")));
    } else if !first {
        buttons = buttons.push(word(None, tr("Avbryt", "Cancel"), NORMAL, say(Message::Show(false))));
    }
    let all = column![
        text::heading(tr("Anslut Gmail", "Connect Gmail")),
        about(tr(
            "Google kräver ett applösenord: ett eget lösenord för ett program, som du kan dra tillbaka när du vill. Tvåstegsverifiering måste vara på. Det sparas i en fil som bara du kan läsa.",
            "Google wants an app password: one for a single program, which you can take back whenever you like. 2-Step Verification has to be on. It is kept in a file that only you can read.",
        )),
        row![
            field(tr("Adress", "Address"), "namn@gmail.com", &f.address, Message::Address),
            field(tr("Ditt namn, som mottagaren ser det", "Your name, as others see it"), tr("får vara tomt", "may be empty"), &f.name, Message::Name),
        ]
        .spacing(10),
        column![
            soft(tr("Applösenord", "App password")),
            row![password, word(Some(Icon::Out), tr("Skapa ett", "Make one"), QUIET, All::Link(mail::PASSWORD_PAGE.into()))].spacing(8).align_y(Alignment::Center),
        ]
        .spacing(4),
        buttons,
    ]
    .spacing(12);
    card(all.push_maybe(trouble(f)))
}
