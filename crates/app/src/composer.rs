//! Where the question is written, what is chosen for it, and what the agent
//! asks before it does something.

use cosmic::{
    iced::{
        Alignment, Background, Border, Color, Length,
        core::text::Wrapping,
        keyboard::{Key, key::Named},
        widget::row,
    },
    widget::{
        column, container, popover, scrollable, space, text,
        text_editor::{self, Binding, KeyPress, TextEditor},
        text_input,
    },
};
use loriner_core::{
    accounts::Account,
    browser::steps::NAME as STEPS,
    engine::{self, Choice},
    event,
    paths,
    permission::Mode,
    transcript::Entry,
    wire::Effort,
    words::tr,
};

use crate::{
    app::{self, App, Menu, Message},
    chat::{self, COLUMN},
    hint::Message as Hint,
    icons::{Icon, colored, icon},
    style::*,
    words,
};

pub fn mode_words(m: Mode) -> (Icon, &'static str, &'static str) {
    match m {
        Mode::Ask => (Icon::Shield, tr("Fråga först", "Ask first"), tr("Frågar innan något ändras eller körs", "Asks before anything is changed or run")),
        Mode::Edits => (Icon::Pencil, tr("Ändra filer", "Edit files"), tr("Ändrar i mappen, frågar om kommandon", "Edits in the folder, asks about commands")),
        Mode::Auto => (Icon::Bolt, tr("Helt själv", "On its own"), tr("Gör allt utan att fråga", "Does everything without asking")),
        Mode::Plan => (Icon::Steps, tr("Planera", "Plan"), tr("Läser och planerar, ändrar inget", "Reads and plans, changes nothing")),
    }
}

pub fn effort_words(e: Effort) -> &'static str {
    match e {
        Effort::Auto => tr("Automatisk", "Automatic"),
        Effort::Low => tr("Låg", "Low"),
        Effort::Medium => tr("Mellan", "Medium"),
        Effort::High => tr("Hög", "High"),
        Effort::Max => tr("Högsta", "Highest"),
    }
}

/// "Claude Code · Opus", "DeepSeek V4 Pro".
pub fn choice_words(a: &App, c: &Choice) -> String {
    let model = a.model.as_ref().filter(|m| m.id == c.model).map_or(c.model.as_str(), |m| m.name.as_str());
    if c.engine.is_empty() {
        return tr("Välj modell", "Choose a model").into();
    }
    if app::is_system(c) {
        return tr("Systemagenten", "The system agent").into();
    }
    match Account::from_engine(&c.engine) {
        Some(a) if model.is_empty() => a.name().into(),
        Some(a) => format!("{} · {model}", a.name()),
        None => model.into(),
    }
}

/// The page with the composer under it.
pub fn with<'a>(a: &'a App, page: El<'a>) -> El<'a> {
    let mut notes: Vec<El> = Vec::new();
    if let Some(p) = &a.problem {
        notes.push(
            container(
                row![
                    colored(Icon::Alert, 16, bad),
                    text::body(p.as_str()).wrapping(Wrapping::WordOrGlyph).width(Length::Fill),
                    sign(Icon::Cross, tr("Stäng", "Close"), QUIET, Message::ClearProblem),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([6, 8, 6, 14])
            .class(lined(|t| Color { a: 0.1, ..bad(t) }, |t| Color { a: 0.35, ..bad(t) }, 12.0))
            .into(),
        );
    }
    if let Some(q) = a.now.session.transcript.asks.first() {
        notes.push(asks(a, q));
    }
    if let Some((entry, files)) = &a.now.going {
        notes.push(going(a, *entry, files));
    } else if a.now.was_longer && !a.now.busy() {
        let inside = row![
            colored(Icon::Undo, 14, soft_ink),
            one(soft(tr("Du har gått tillbaka. Det som togs bort finns kvar tills du skickar något.", "You went back. What was taken away is kept until you send something."))).width(Length::Fill),
            word(None, tr("Ångra", "Undo"), QUIET, Message::Forward),
        ];
        notes.push(container(inside.spacing(9).align_y(Alignment::Center)).padding([4, 8, 4, 14]).class(lined(raised, hair, 12.0)).into());
    }
    if let Some(n) = &a.now.next {
        let when = if a.now.hears() && a.now.images.is_empty() {
            tr("Agenten får det vid nästa steg:", "The agent gets it at its next step:")
        } else {
            tr("Skickas när agenten är klar:", "Sent when the agent is done:")
        };
        let inside = row![
            colored(Icon::Up, 14, soft_ink),
            soft(when),
            one(text::caption(n.as_str())).width(Length::Fill),
            sign(Icon::Pencil, tr("Ändra", "Edit"), QUIET, Message::TakeBack),
        ];
        notes.push(
            container(inside.spacing(9).align_y(Alignment::Center)).padding([4, 8, 4, 14]).class(lined(raised, hair, 12.0)).into(),
        );
    }
    if a.hints.is_open() {
        notes.push(crate::hint::view(a));
    }
    if let Some(run) = crate::agents::under(a) {
        let below = container(run).padding([0, 16, 14, 16]).max_width(COLUMN + 32.0);
        return column![page, container(below).center_x(Length::Fill)].into();
    }
    // The composer keeps its place whatever comes above it, and so its focus.
    let gap = if notes.is_empty() { 0.0 } else { 8.0 };
    let notes = container(cosmic::widget::column::with_children(notes).spacing(8)).padding([0.0, 0.0, gap, 0.0]);
    let below = column![notes, composer(a)].width(Length::Fill).max_width(COLUMN);
    column![page, container(container(below).padding([0, 16, 14, 16]).max_width(COLUMN + 32.0)).center_x(Length::Fill)].into()
}

/// Whether to go back to before a question, and what happens to the files.
fn going<'a>(a: &'a App, entry: usize, files: &'a [String]) -> El<'a> {
    let after = a.now.session.transcript.entries[entry..].iter().filter(|e| matches!(e, Entry::User { .. })).count();
    let about = if after == 1 {
        tr("Frågan och svaret på den tas bort ur samtalet.", "The question and its answer are taken out of the conversation.").to_string()
    } else {
        format!("{after} {}", tr("frågor och svaren på dem tas bort ur samtalet.", "questions and their answers are taken out of the conversation."))
    };
    let mut all = column![
        row![colored(Icon::Undo, 17, accent), text::heading(tr("Gå tillbaka till före frågan?", "Go back to before the question?"))].spacing(10).align_y(Alignment::Center),
        soft(about).wrapping(Wrapping::WordOrGlyph),
    ]
    .spacing(9);
    let mut buttons = row![].spacing(8);
    if files.is_empty() {
        buttons = buttons.push(word(None, tr("Gå tillbaka", "Go back"), PRIMARY, Message::ReallyBack(false)));
    } else {
        const FEW: usize = 6;
        let mut list = column![soft(tr("Filer som har ändrats sedan dess:", "Files that have changed since:"))].spacing(2);
        for f in files.iter().take(FEW) {
            let path = std::path::Path::new(f);
            let shown = path.strip_prefix(&a.now.session.meta.cwd).map_or_else(|_| paths::short(path), |p| p.display().to_string());
            list = list.push(one_end(text::caption(shown)));
        }
        if files.len() > FEW {
            list = list.push(soft(format!("… {} {}", files.len() - FEW, tr("till", "more"))));
        }
        all = all.push(list);
        buttons = buttons
            .push(word(None, tr("Gå tillbaka med filerna", "Go back with the files"), PRIMARY, Message::ReallyBack(true)))
            .push(word(None, tr("Bara samtalet", "Only the conversation"), NORMAL, Message::ReallyBack(false)));
    }
    all = all.push(buttons.push(word(None, tr("Nej", "No"), NORMAL, Message::Back(None))));
    container(all).padding(14).width(Length::Fill).class(lined(raised, |t| Color { a: 0.45, ..accent(t) }, 16.0)).into()
}

/// The agent wants to do something.
fn asks<'a>(a: &'a App, q: &'a event::Ask) -> El<'a> {
    let more = a.now.session.transcript.asks.len() - 1;
    let what = match q.tool.kind {
        event::Kind::Edit => tr("Får jag ändra filen?", "May I change the file?"),
        event::Kind::Run => tr("Får jag köra kommandot?", "May I run the command?"),
        event::Kind::Web if q.tool.name == STEPS => tr("Får jag använda webbläsaren?", "May I use the browser?"),
        event::Kind::Web => tr("Får jag hämta sidan?", "May I fetch the page?"),
        event::Kind::Mail => tr("Får jag använda e-posten?", "May I use the mail?"),
        event::Kind::Send => tr("Får jag skicka brevet?", "May I send this letter?"),
        event::Kind::Read | event::Kind::Search => tr("Får jag läsa det här?", "May I read this?"),
        _ => tr("Får jag göra det här?", "May I do this?"),
    };
    let mut head = row![colored(chat::picture(q.tool.kind), 17, warn), text::heading(what), one(soft(q.tool.name.as_str())).width(Length::Fill)]
        .spacing(10)
        .align_y(Alignment::Center);
    if more > 0 {
        head = head.push(soft(format!("+{more} {}", tr("till", "more"))));
    }
    let detail: El = match &q.diff {
        Some(d) => column![one_end(soft(q.tool.title.as_str())), chat::changes(d, Some(260.0))].spacing(6).into(),
        None => container(scrollable(container(mono(q.detail.as_str())).padding([10, 14]).width(Length::Fill)))
            .max_height(200)
            .width(Length::Fill)
            .class(filled(|t| shade(t, 0.06), 10.0))
            .into(),
    };
    let mut buttons = row![word(Some(Icon::Check), tr("Tillåt", "Allow"), PRIMARY, Message::Answer(event::Choice::Once))].spacing(8).align_y(Alignment::Center);
    if let Some(rule) = &q.always {
        let button = word(None, tr("Tillåt alltid", "Always allow"), NORMAL, Message::Answer(event::Choice::Always));
        buttons = buttons.push(tip(button, rule.as_str())).push(one(soft(rule.as_str())).width(Length::Fill));
    } else {
        buttons = buttons.push(space::horizontal().width(Length::Fill));
    }
    buttons = buttons.push(soft("Ctrl Y / Ctrl D")).push(word(None, tr("Neka", "Deny"), DANGER, Message::Answer(event::Choice::Deny)));
    container(column![head, detail, buttons].spacing(11))
        .padding(14)
        .width(Length::Fill)
        .class(lined(raised, |t| Color { a: 0.55, ..warn(t) }, 16.0))
        .into()
}

fn keys(k: KeyPress, hints: bool) -> Option<Binding<Message>> {
    let hint = |m: Hint| Some(Binding::Custom(Message::Hint(m)));
    match k.key.as_ref() {
        Key::Named(Named::ArrowUp) if hints => hint(Hint::Move(-1)),
        Key::Named(Named::ArrowDown) if hints => hint(Hint::Move(1)),
        Key::Named(Named::Enter | Named::Tab) if hints && !k.modifiers.shift() => hint(Hint::Take(None)),
        Key::Named(Named::Enter) if matches!(k.status, text_editor::Status::Focused { .. }) => {
            Some(if k.modifiers.shift() || k.modifiers.alt() { Binding::Enter } else { Binding::Custom(Message::Send) })
        }
        // The window's own.
        Key::Named(Named::Escape) => None,
        Key::Character(c) if k.modifiers.command() && matches!(c, "n" | "k" | "b" | "," | "y" | "d" | "f") => None,
        Key::Character("v") if k.modifiers.command() => {
            let paste = Binding::from_key_press(k)?;
            Some(Binding::Sequence(vec![paste, Binding::Custom(Message::Paste)]))
        }
        _ => Binding::from_key_press(k),
    }
}

fn composer(a: &App) -> El<'_> {
    let hint = if a.now.busy() {
        if a.now.hears() {
            tr("Säg något till agenten medan den arbetar", "Tell the agent something while it works")
        } else {
            tr("Skriv nästa fråga medan agenten arbetar", "Write the next question while the agent works")
        }
    } else if a.now.session.is_empty() {
        tr("Beskriv vad du vill ha gjort. @ för filer, / för promptar", "Describe what you want done. @ for files, / for prompts")
    } else {
        tr("Fortsätt samtalet", "Go on with the conversation")
    };
    let field = TextEditor::new(&a.now.editor)
        .id(app::editor_id())
        // With a menu of its own the field cannot have a name: libcosmic then
        // mixes up the two parts it is made of, and falls over.
        .context_menu(false)
        .placeholder(hint)
        .on_action(Message::Edit)
        .key_binding(|k| keys(k, a.hints.is_open()))
        .padding([12, 14])
        .size(14.5)
        .min_height(46)
        .max_height(260)
        .style(|t, _| text_editor::Style {
            background: Background::Color(Color::TRANSPARENT),
            border: Border::default(),
            placeholder: shade(t, 0.5),
            value: ink(t),
            selection: Color { a: 0.35, ..accent(t) },
        });
    let mut all = column![].width(Length::Fill);
    if !a.now.images.is_empty() {
        let mut line = row![].spacing(6).padding([10, 12, 0, 12]);
        for (i, (name, _)) in a.now.images.iter().enumerate() {
            let inside = row![icon(Icon::Picture, 14), container(one(text::caption(name.as_str()))).max_width(180), icon(Icon::Cross, 12)]
                .spacing(7)
                .align_y(Alignment::Center);
            line = line.push(tip(press(inside, CHIP, Message::DropImage(i)), tr("Ta bort bilden", "Remove the picture")));
        }
        all = all.push(line.wrap());
    }
    all = all.push(field).push(chips(a));
    container(all)
        .width(Length::Fill)
        .class(lined(raised, |t| shade(t, if t.cosmic().is_dark { 0.16 } else { 0.18 }), 16.0))
        .into()
}

fn chip<'a>(i: Icon, label: String, look: Look, most: f32, m: Message) -> El<'a> {
    let inside = row![icon(i, 14), container(one(text::caption(label))).max_width(most), icon(Icon::Down, 12)].spacing(6).align_y(Alignment::Center);
    press(inside, look, m).padding([6, 9]).into()
}

/// A chip with its menu above it when it is open.
fn opens<'a>(a: &App, m: Menu, chip: El<'a>, menu: impl FnOnce() -> El<'a>) -> El<'a> {
    let mut p = popover(chip).position(popover::Position::Top).on_close(Message::Menu(None));
    if a.menu == Some(m) {
        p = p.popup(container(menu()).padding([0, 0, 8, 0]));
    }
    p.into()
}

fn chips(a: &App) -> El<'_> {
    let m = &a.now.session.meta;
    let small = a.width < 700.0;
    let toggle = |menu: Menu| Message::Menu(if a.menu == Some(menu) { None } else { Some(menu) });
    let mut line = row![].spacing(6).align_y(Alignment::Center).padding([0, 8, 8, 8]);
    let sees = a.model.as_ref().is_none_or(|m| m.images);
    if sees && !app::is_system(&m.choice) {
        line = line.push(sign(Icon::Picture, tr("Bifoga bilder (de kan också klistras in)", "Attach pictures (they can be pasted too)"), QUIET, Message::AddImages));
    }
    // The folder is settled with the first question.
    if a.now.session.is_empty() && m.agent.is_none() && !app::is_system(&m.choice) {
        let name = m.cwd.file_name().map_or_else(|| "/".into(), |n| n.to_string_lossy().into_owned());
        let name = if m.cwd == paths::home() { "~".into() } else { name };
        line = line.push(opens(a, Menu::Folder, chip(Icon::Folder, name, CHIP, 150.0, toggle(Menu::Folder)), || folders(a)));
    }
    let who = if m.choice.is_agent() { Icon::Agent } else { Icon::Spark };
    line = line.push(chip(who, choice_words(a, &m.choice), if a.ready() { CHIP } else { LIT }, if small { 120.0 } else { 220.0 }, Message::Picker(true)));
    if !app::is_system(&m.choice) {
        let (i, name, _) = mode_words(m.mode);
        let look = match m.mode {
            Mode::Auto => WARY,
            Mode::Plan => LIT,
            _ => CHIP,
        };
        line = line.push(opens(a, Menu::Mode, chip(i, if small { String::new() } else { name.into() }, look, 120.0, toggle(Menu::Mode)), || {
            let items = Mode::ALL.into_iter().map(|x| {
                let (i, name, about) = mode_words(x);
                choice(Some(i), name, about, x == m.mode, Message::Mode(x))
            });
            menu(items.collect(), 320.0)
        }));
        if m.choice.engine != engine::GOOGLE {
            let label = if m.choice.effort == Effort::Auto || small { tr("Tanke", "Effort").into() } else { effort_words(m.choice.effort).to_string() };
            line = line.push(opens(a, Menu::Effort, chip(Icon::Bulb, if small { String::new() } else { label }, CHIP, 90.0, toggle(Menu::Effort)), || {
                let mut items = vec![head(tr("Hur mycket modellen tänker", "How much the model thinks"))];
                items.extend(Effort::ALL.into_iter().map(|e| choice(None, effort_words(e), "", e == m.choice.effort, Message::Effort(e))));
                menu(items, 230.0)
            }));
        }
    }
    line = line.push(space::horizontal().width(Length::Fill));
    let t = a.now.session.transcript.totals;
    if t.turns > 0 {
        line = line.push(opens(a, Menu::Context, meter(a, toggle(Menu::Context)), || context(a)));
    }
    let empty = a.now.editor.text().trim().is_empty() && a.now.images.is_empty();
    let busy = a.now.busy();
    let round = |i: Icon, about: &'static str, look: Look, m: Option<Message>| {
        tip(press(container(icon(i, 17)).center(Length::Fill), Look { radius: 17.0, ..look }, m).padding(0).width(34).height(34), about)
    };
    line = line.push(if busy && empty {
        round(Icon::Stop, tr("Stoppa (Esc)", "Stop (Esc)"), NORMAL, Some(Message::Stop))
    } else {
        let about = if busy && !a.now.hears() { tr("Skicka när agenten är klar (Enter)", "Send when the agent is done (Enter)") } else { tr("Skicka (Enter)", "Send (Enter)") };
        round(Icon::Up, about, PRIMARY, (!empty).then_some(Message::Send))
    });
    line.into()
}

fn folders(a: &App) -> El<'_> {
    let here = &a.now.session.meta.cwd;
    let mut items = vec![head(tr("Mappen att arbeta i", "The folder to work in"))];
    for f in a.config.folders.iter().filter(|f| f.is_dir()).take(7) {
        let line = row![icon(Icon::Folder, 15), one_end(text::body(paths::short(f))).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
        let line = if f == here { line.push(colored(Icon::Check, 15, accent)) } else { line };
        items.push(press(line, QUIET, Message::Folder(f.clone())).padding([7, 10]).width(Length::Fill).into());
    }
    items.push(
        container(
            text_input::text_input(tr("~/projekt", "~/projects"), a.folder_text.as_str())
                .on_input(Message::FolderText)
                .on_submit(|t| Message::Folder(t.into()))
                .width(Length::Fill),
        )
        .padding([6, 6, 4, 6])
        .into(),
    );
    items.push(choice(Some(Icon::Search), tr("Bläddra…", "Browse…"), "", false, Message::Browse));
    if a.repo.here && !loriner_core::git::is_copy(here) {
        items.push(choice(
            Some(Icon::Branch),
            tr("Egen arbetskopia", "A working copy of its own"),
            tr("En egen gren, så att flera kan arbeta samtidigt", "A branch of its own, so that several can work at once"),
            false,
            Message::Repo(crate::repo::Message::Copy),
        ));
    }
    menu(items, 340.0)
}

/// How full the model's memory is.
fn share(a: &App) -> Option<f32> {
    let t = &a.now.session.transcript.totals;
    let window = t.window.or(a.model.as_ref().and_then(|m| m.window))?;
    (window > 0 && t.held > 0).then(|| (t.held as f32 / window as f32).min(1.0))
}

fn meter(a: &App, m: Message) -> El<'_> {
    let part = share(a);
    let label = part.map_or_else(String::new, |p| format!("{} %", (p * 100.0).ceil()));
    let look = if part.is_some_and(|p| p > 0.8) { WARY } else { QUIET };
    let inside = row![icon(Icon::Gauge, 15), text::caption(label)].spacing(5).align_y(Alignment::Center);
    tip(press(inside, look, m), tr("Minne och kostnad", "Memory and cost"))
}

fn context(a: &App) -> El<'_> {
    let t = &a.now.session.transcript.totals;
    let mut all = column![].spacing(7).padding([8, 10]);
    let pair = |name: &'static str, value: String| row![soft(name).width(Length::Fill), text::caption(value)].spacing(10);
    if let Some(p) = share(a) {
        let window = t.window.or(a.model.as_ref().and_then(|m| m.window)).unwrap_or(0);
        let full = ((p * 1000.0) as u16).clamp(1, 1000);
        let mut bar = row![container(space::horizontal()).width(Length::FillPortion(full)).height(6).class(filled(if p > 0.8 { warn } else { accent }, 3.0))];
        if full < 1000 {
            bar = bar.push(container(space::horizontal()).width(Length::FillPortion(1000 - full)).height(6));
        }
        all = all.push(pair(tr("Modellens minne", "The model's memory"), format!("{} / {}", words::count(t.held), words::count(window))));
        all = all.push(container(bar).class(filled(|t| shade(t, 0.12), 3.0)));
    }
    all = all.push(pair(tr("Svar", "Answers"), t.turns.to_string()));
    all = all.push(pair(tr("Tid", "Time"), words::time(t.took)));
    all = all.push(pair(tr("Läst", "Read"), words::count(t.usage.input)));
    if t.usage.cached > 0 {
        all = all.push(pair(tr("varav ur cachen", "of it from the cache"), format!("{} %", t.usage.cached * 100 / t.usage.input.max(1))));
    }
    all = all.push(pair(tr("Skrivet", "Written"), words::count(t.usage.output)));
    if t.cost > 0.0 {
        all = all.push(pair(tr("Kostnad", "Cost"), words::money(t.cost)));
    }
    let mut items: Vec<El> = vec![all.into()];
    if !a.now.busy() && !a.now.session.meta.choice.is_agent() {
        items.push(choice(
            Some(Icon::Squeeze),
            tr("Sammanfatta samtalet", "Sum up the conversation"),
            tr("Frigör minne: modellen får en sammanfattning", "Frees memory: the model gets a summary"),
            false,
            Message::Compact,
        ));
    }
    menu(items, 300.0)
}

