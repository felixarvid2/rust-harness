//! The conversation as it is drawn.

use std::rc::Rc;

use cosmic::{
    iced::{
        Alignment, Background, Border, Length,
        core::text::Wrapping,
        widget::{row, scrollable::{Direction, Scrollbar}},
    },
    widget::{self, column, container, markdown, mouse_area, scrollable, space, text},
};
use loriner_core::{
    engine,
    event::{Kind, Tool},
    paths,
    transcript::{Entry, State},
    words::tr,
};

use crate::{
    app::{self, App, Message},
    icons::{Icon, colored, icon, mark},
    kept::{keeping, kept, looks},
    live::Shown,
    settings::Tab,
    style::*,
    words,
};

/// The width that is good to read.
pub const COLUMN: f32 = 820.0;
/// So many lines of a tool's output or a diff are drawn.
const LINES: usize = 400;
/// A change this small is shown without asking.
const SMALL: usize = 24;

/// Above the conversation: its name and folder.
pub fn title(a: &App) -> El<'_> {
    if a.tab.is_some() {
        return text::heading(tr("Inställningar", "Settings")).into();
    }
    if let Some(t) = crate::agents::title(a) {
        return text::heading(t).into();
    }
    let m = &a.now.session.meta;
    if m.title.is_empty() {
        return text::heading("Loriner").into();
    }
    let most = (a.width - 420.0).max(120.0);
    row![
        container(one(text::heading(m.title.as_str()))).max_width(most * 0.65),
        container(match m.agent.as_ref().and_then(|id| a.agents.get(id)) {
            Some(s) => one(soft(s.bot.name.as_str())),
            None => one_end(soft(paths::short(&m.cwd))),
        })
        .max_width(most * 0.35),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .into()
}

pub fn view(a: &App) -> El<'_> {
    if a.now.session.is_empty() {
        return welcome(a);
    }
    let l = &a.now;
    let mut all = column![].spacing(12).width(Length::Fill);
    if l.from > 0 {
        let label = format!("{} ({})", tr("Visa tidigare", "Show earlier"), l.from);
        all = all.push(container(word(None, label, CHIP, Message::Earlier)).center_x(Length::Fill));
    }
    let entries = &l.session.transcript.entries;
    // Tools that were used one after the other lie closer together.
    let mut tools: Vec<El> = Vec::new();
    let look = looks();
    let to = l.to.unwrap_or(entries.len());
    for (i, e) in entries.iter().enumerate().take(to).skip(l.from) {
        if matches!(e, Entry::Tool { .. } | Entry::Thinking { .. }) {
            tools.push(same(a, i, e, look));
            continue;
        }
        if !tools.is_empty() {
            all = all.push(widget::column::with_children(std::mem::take(&mut tools)).spacing(2));
        }
        all = all.push(same(a, i, e, look));
    }
    if !tools.is_empty() {
        all = all.push(widget::column::with_children(tools).spacing(2));
    }
    if to < entries.len() {
        let label = format!("{} ({})", tr("Visa senare", "Show later"), entries.len() - to);
        all = all.push(container(word(None, label, CHIP, Message::Later)).center_x(Length::Fill));
    } else if l.busy() {
        all = all.push(working(a));
    }
    let inside = container(all).max_width(COLUMN).padding([20, 24, 12, 24]);
    let page = scrollable(container(inside).center_x(Length::Fill))
        .id(app::chat_id())
        .on_scroll(Message::Scrolled)
        .width(Length::Fill)
        .height(Length::Fill);
    // The page must keep its place among the widgets, or its scrolling is lost.
    let down: El = if l.follow { space::horizontal().width(0).into() } else { sign(Icon::Down, tr("Till slutet", "To the end"), Look { rest: raised, over: |t| shade(t, 0.2), ink, radius: 15.0 }, Message::ToEnd) };
    cosmic::iced::widget::stack![page, container(down).padding(12).align_right(Length::Fill).align_bottom(Length::Fill)].into()
}

fn resting(t: &cosmic::Theme) -> cosmic::iced::Color {
    shade(t, 0.2)
}

/// What goes on right now, and for how long.
fn working(a: &App) -> El<'_> {
    let t = &a.now.session.transcript;
    let time = t.elapsed().map_or(0, |d| d.as_millis() as u64);
    let what = if !t.asks.is_empty() {
        tr("Väntar på ditt svar", "Waiting for your answer").to_string()
    } else if let Some(p) = &t.preparing {
        format!("{} {p}", tr("Förbereder", "Preparing"))
    } else {
        match t.entries.last() {
            Some(Entry::Thinking { .. }) => tr("Tänker", "Thinking").into(),
            Some(Entry::Tool { state: State::Running, .. }) => tr("Kör", "Running").into(),
            _ => tr("Arbetar", "Working").into(),
        }
    };
    // Three dots that take turns, at the pace of the clock.
    let turn = (time / 500 % 3) as usize;
    let dots = (0..3).map(|i| dot(6.0, if i == turn { accent as Paint } else { resting }));
    row![
        widget::row::with_children(dots.collect::<Vec<_>>()).spacing(4),
        soft(if time < 1000 { what } else { format!("{what} · {}", words::seconds(time)) }),
    ]
    .spacing(10)
    .align_y(Alignment::Center)
    .padding([4, 8])
    .into()
}

/// An entry, which is made again only when it has changed. What is never
/// longer or shorter without being another is known by its length.
fn same<'a>(a: &'a App, i: usize, e: &'a Entry, look: u64) -> El<'a> {
    let l = &a.now;
    let last = i + 2 >= l.session.transcript.entries.len();
    let (size, state, more) = match e {
        // Its parts are kept one by one, since the last is being written.
        Entry::Text(t) => match l.shown.get(i) {
            Some(Shown::Text(c, _)) => {
                // A link's address can come at the very end.
                let done = i + 1 < l.session.transcript.entries.len() || !l.busy();
                return container(in_parts(c, (l.era, i, done), t.len())).padding([0, 8]).into();
            }
            _ => (t.len(), 0, false),
        },
        Entry::User { text, .. } => (text.len(), 0, l.busy()),
        Entry::Thinking { text, took } => (text.len(), *took, false),
        Entry::Tool { tool, output, diff, state, took } => {
            (output.len() + tool.title.len(), *took * 8 + *state as u64 * 2 + u64::from(diff.is_some()), matches!(l.shown.get(i), Some(Shown::Lines(..))))
        }
        Entry::Notice(t) => (t.len(), 0, false),
        Entry::Error(t) => (t.len(), 0, !l.busy() && last),
        Entry::End { took, .. } => (0, *took, false),
    };
    let key = (l.era, i, look, l.flipped.contains(&i), size, state, more);
    kept(key, move || entry(a, i, e))
}

fn entry(a: &App, i: usize, e: &Entry) -> El<'static> {
    let l = &a.now;
    let flipped = l.flipped.contains(&i);
    match e {
        Entry::User { text: t, images } => {
            let said = widget::selectable_text::SelectableText::new(t.clone()).size(14).wrapping(Wrapping::WordOrGlyph);
            let mut inside = column![said].spacing(6);
            if *images > 0 {
                let n = if *images == 1 { tr("1 bild", "1 picture").into() } else { format!("{images} {}", tr("bilder", "pictures")) };
                inside = inside.push(row![colored(Icon::Picture, 14, soft_ink), soft(n)].spacing(6).align_y(Alignment::Center));
            }
            let back: El = if l.busy() || l.session.meta.run.is_some() {
                space::horizontal().width(0).into()
            } else {
                small_sign(Icon::Undo, tr("Gå tillbaka hit och skriv om", "Go back here and write it anew"), Message::Back(Some(i)))
            };
            let bubble = container(inside).padding([10, 15]).class(filled(|t| shade(t, 0.09), 16.0));
            row![
                space::horizontal().width(Length::FillPortion(1)),
                container(row![back, bubble].spacing(6).align_y(Alignment::Center))
                    .width(Length::FillPortion(5))
                    .align_x(cosmic::iced::alignment::Horizontal::Right),
            ]
            .padding([8, 0, 4, 0])
            .into()
        }
        Entry::Text(t) => container(text::body(t.clone())).padding([0, 8]).into(),
        Entry::Thinking { text: t, took } => {
            let label = if *took == 0 {
                tr("Tänker…", "Thinking…").to_string()
            } else if *took < 1000 {
                tr("Tänkte", "Thought").to_string()
            } else {
                format!("{} {}", tr("Tänkte i", "Thought for"), words::time(*took))
            };
            let last = t.lines().rev().map(str::trim).find(|l| !l.is_empty()).unwrap_or_default();
            let about = if *took == 0 && !flipped { last } else { "" };
            let line = fold(i, Icon::Bulb, soft_ink, &label, about, flipped, Vec::new());
            if flipped { folded(line, soft(t.trim().to_string()).wrapping(Wrapping::WordOrGlyph).into()) } else { line }
        }
        Entry::Tool { tool, output, diff, state, took } => {
            let lines = if let Some(Shown::Lines(p, m)) = l.shown.get(i) { Some((*p, *m)) } else { None };
            used(i, tool, output, diff.as_deref().zip(lines), *state, *took, flipped)
        }
        Entry::Notice(n) => row![colored(Icon::Spark, 14, soft_ink), soft(n.clone()).wrapping(Wrapping::WordOrGlyph)]
            .spacing(8)
            .padding([2, 8])
            .into(),
        Entry::Error(e) => {
            let mut buttons = row![].spacing(8);
            if !l.busy() && i + 2 >= l.session.transcript.entries.len() {
                buttons = buttons.push(word(Some(Icon::Again), tr("Försök igen", "Try again"), NORMAL, Message::Again));
                buttons = buttons.push(word(None, tr("Byt modell", "Change the model"), NORMAL, Message::Picker(true)));
            }
            let why = widget::selectable_text::SelectableText::new(e.clone()).size(14).wrapping(Wrapping::WordOrGlyph).width(Length::Fill);
            container(column![row![colored(Icon::Alert, 18, bad), why].spacing(10), buttons].spacing(10))
                .padding([12, 14])
                .width(Length::Fill)
                .class(lined(|t| cosmic::iced::Color { a: 0.08, ..bad(t) }, |t| cosmic::iced::Color { a: 0.35, ..bad(t) }, 12.0))
                .into()
        }
        Entry::End { who, took, usage, cost, stopped } => {
            let mut parts = Vec::new();
            if *stopped {
                parts.push(tr("Stoppad", "Stopped").to_string());
            }
            if !who.is_empty() {
                parts.push(who.clone());
            }
            parts.push(words::time(*took));
            if usage.input + usage.output > 0 {
                parts.push(format!("{} in · {} {}", words::count(usage.input), words::count(usage.output), tr("ut", "out")));
            }
            if let Some(c) = cost.filter(|c| *c > 0.0) {
                parts.push(words::money(c));
            }
            let mut line = row![soft(parts.join("  ·  "))].spacing(8).padding([0, 8]).align_y(Alignment::Center);
            let entries = &l.session.transcript.entries;
            if let Some(Entry::Text(t)) = entries[..i].iter().rev().take_while(|e| !matches!(e, Entry::User { .. })).find(|e| matches!(e, Entry::Text(_))) {
                line = line.push(small_sign(Icon::Copy, tr("Kopiera svaret", "Copy the answer"), Message::Copy(t.clone())));
            }
            if l.session.meta.agent.is_none() {
                line = line.push(small_sign(Icon::Branch, tr("Ett nytt samtal härifrån", "A new conversation from here"), Message::Branch(i + 1)));
            }
            line.into()
        }
    }
}

fn small_sign<'a>(i: Icon, about: &'static str, m: Message) -> El<'a> {
    tip(press(container(icon(i, 14)).center(Length::Fill), Look { ink: soft_ink, ..QUIET }, m).padding(0).width(26).height(26), about)
}

// --- text with marks --------------------------------------------------------------

/// Answers are drawn as usual, but their code can be copied.
struct Page;

impl<'a> markdown::Viewer<'a, Message, cosmic::Theme, cosmic::Renderer> for Page {
    fn on_link_click(url: markdown::Uri) -> Message {
        Message::Link(url.to_string())
    }

    fn code_block(&self, _: markdown::Settings, language: Option<&'a str>, code: &'a str, _: &'a [markdown::Text]) -> El<'a> {
        let code = code.trim_end();
        let shown = scrollable(container(mono(code).wrapping(Wrapping::None)).padding([2, 14, 12, 14]))
            .direction(Direction::Horizontal(Scrollbar::new().width(5).scroller_width(5)));
        let copy = press(
            row![icon(Icon::Copy, 13), text::caption(tr("Kopiera", "Copy"))].spacing(6).align_y(Alignment::Center),
            Look { ink: soft_ink, ..QUIET },
            Message::Copy(code.to_string()),
        );
        container(column![
            row![soft(language.unwrap_or_default()).width(Length::Fill), copy.padding([4, 8])]
                .align_y(Alignment::Center)
                .padding([4, 6, 0, 14]),
            shown,
        ])
        .width(Length::Fill)
        .class(lined(|t| shade(t, 0.045), hair, 12.0))
        .into()
    }
}

pub fn written(c: &markdown::Content) -> El<'_> {
    markdown::view_with(c.items(), sizes(), &Page)
}

/// The same, but only what is new is made: the last part, while it grows.
fn in_parts(c: &markdown::Content, key: (u64, usize, bool), length: usize) -> El<'_> {
    let (look, sizes) = (looks(), sizes());
    let n = c.items().len();
    let parts = c.items().iter().enumerate().map(|(i, item)| {
        let grows = if i + 1 < n { 0 } else { length };
        keeping((key, look, i, grows), move || {
            let item = Rc::new(item.clone());
            // SAFETY: the item is on the heap, is never changed, and goes with
            // what is made of it, which is dropped before it.
            let lent: &'static markdown::Item = unsafe { &*Rc::as_ptr(&item) };
            (markdown::item(&Page, sizes, lent, i), Some(item))
        })
    });
    widget::column::with_children(parts.collect::<Vec<_>>()).spacing(sizes.spacing.0).into()
}

fn sizes() -> markdown::Settings {
    let t = cosmic::theme::active();
    let look = markdown::Style {
        font: cosmic::font::default(),
        inline_code_highlight: markdown::Highlight {
            background: Background::Color(shade(&t, 0.1)),
            border: Border { radius: 5.0.into(), ..Default::default() },
        },
        inline_code_padding: [0, 3].into(),
        inline_code_color: ink(&t),
        inline_code_font: cosmic::font::mono(),
        code_block_font: cosmic::font::mono(),
        link_color: accent(&t),
    };
    markdown::Settings {
        h1_size: 23.into(),
        h2_size: 20.into(),
        h3_size: 17.into(),
        h4_size: 15.into(),
        h5_size: 14.into(),
        h6_size: 14.into(),
        code_size: 13.into(),
        spacing: 11.into(),
        ..markdown::Settings::with_text_size(14.5, look)
    }
}

// --- tools ------------------------------------------------------------------------

pub fn picture(k: Kind) -> Icon {
    match k {
        Kind::Read => Icon::File,
        Kind::Edit => Icon::Pencil,
        Kind::Run => Icon::Terminal,
        Kind::Search => Icon::Search,
        Kind::Web => Icon::Globe,
        Kind::Mail | Kind::Send => Icon::Letter,
        Kind::Agent => Icon::Agent,
        Kind::Other => Icon::Wrench,
    }
}

/// A line that can be folded out.
fn fold(i: usize, picture: Icon, color: Paint, label: &str, about: &str, open: bool, end: Vec<El<'static>>) -> El<'static> {
    let mut line = row![colored(picture, 15, color), text::body(label.to_string()).wrapping(Wrapping::None)].spacing(9).align_y(Alignment::Center);
    line = line.push(one(soft(about.to_string()).font(cosmic::font::mono())).width(Length::Fill));
    for e in end {
        line = line.push(e);
    }
    line = line.push(colored(if open { Icon::Down } else { Icon::Right }, 14, soft_ink));
    press(line, QUIET, Message::Flip(i)).padding([6, 8]).width(Length::Fill).into()
}

/// What a line has folded out, with a line along its side.
fn folded(line: El<'static>, inside: El<'static>) -> El<'static> {
    let inside = container(inside).padding([4, 0, 10, 32]).width(Length::Fill);
    column![line, inside].into()
}

fn used(i: usize, tool: &Tool, output: &str, diff: Option<(&str, (usize, usize))>, state: State, took: u64, flipped: bool) -> El<'static> {
    let lines = diff.map(|d| d.1);
    // A small change is shown at once, everything else when asked for.
    let small = lines.is_some_and(|(p, m)| p + m > 0 && p + m <= SMALL);
    let open = small != flipped;
    let mut end: Vec<El> = Vec::new();
    if let Some((p, m)) = lines {
        end.push(painted(text::caption(format!("+{p}")), in_good).into());
        end.push(painted(text::caption(format!("−{m}")), in_bad).into());
    }
    let color: Paint = match state {
        State::Running => accent,
        State::Failed => bad,
        _ => soft_ink,
    };
    match state {
        State::Running => end.push(dot(7.0, accent)),
        State::Failed => end.push(painted(text::caption(tr("misslyckades", "failed")), in_bad).into()),
        State::Stopped => end.push(soft(tr("stoppad", "stopped")).into()),
        State::Ok if took >= 1000 => end.push(soft(words::time(took)).into()),
        State::Ok => {}
    }
    let line = fold(i, picture(tool.kind), color, &tool.name, &tool.title, open, end);
    if !open {
        return line;
    }
    let mut inside = column![].spacing(8).width(Length::Fill);
    // The line above has room for its beginning only.
    if tool.kind == Kind::Run || tool.title.len() > 90 {
        inside = inside.push(mono(tool.title.clone()));
    }
    match diff {
        Some((d, _)) => inside = inside.push(changes(d, None)),
        None if output.trim().is_empty() => {
            let word = if state == State::Running { tr("Inget än.", "Nothing yet.") } else { tr("Inget att visa.", "Nothing to show.") };
            inside = inside.push(soft(word));
        }
        None => inside = inside.push(printed(output)),
    }
    folded(line, inside.into())
}

/// The end of a tool's output.
fn printed(output: &str) -> El<'static> {
    let output = output.trim_end();
    let from = output.rmatch_indices('\n').nth(LINES).map_or(0, |(i, _)| i + 1);
    container(scrollable(container(mono(output[from..].to_string())).padding([10, 14]).width(Length::Fill)))
        .max_height(320)
        .width(Length::Fill)
        .class(lined(|t| shade(t, 0.045), hair, 10.0))
        .into()
}

/// The lines that came and went in a unified diff.
pub fn count_lines(diff: &str) -> (usize, usize) {
    let lines = || diff.lines().filter(|l| !l.starts_with("+++") && !l.starts_with("---"));
    (lines().filter(|l| l.starts_with('+')).count(), lines().filter(|l| l.starts_with('-')).count())
}

/// A diff with its colours.
pub fn changes(diff: &str, height: Option<f32>) -> El<'static> {
    let mut lines = column![].width(Length::Fill);
    let shown = diff.lines().filter(|l| !l.starts_with("---") && !l.starts_with("+++") && !l.starts_with('\\'));
    let mut left = 0;
    for (n, l) in shown.enumerate() {
        if n >= LINES {
            left += 1;
            continue;
        }
        let (color, back): (Paint, Paint) = match l.as_bytes().first() {
            Some(b'+') => (good, |t| cosmic::iced::Color { a: 0.11, ..good(t) }),
            Some(b'-') => (bad, |t| cosmic::iced::Color { a: 0.11, ..bad(t) }),
            Some(b'@') => (soft_ink, |t| shade(t, 0.05)),
            _ => (ink, |_| cosmic::iced::Color::TRANSPARENT),
        };
        let active = cosmic::theme::active();
        let line = mono(if l.is_empty() { " ".to_string() } else { l.to_string() }).class(cosmic::theme::Text::Color(color(&active)));
        lines = lines.push(container(line).padding([0, 12]).width(Length::Fill).class(filled(back, 0.0)));
    }
    if left > 0 {
        lines = lines.push(container(soft(format!("… {left} {}", tr("rader till", "lines more")))).padding([4, 12]));
    }
    let lines = container(lines).padding([8, 0]).width(Length::Fill);
    container(scrollable(lines))
        .max_height(height.unwrap_or(420.0))
        .width(Length::Fill)
        .class(lined(|t| shade(t, 0.03), hair, 10.0))
        .into()
}

// --- before the first question ----------------------------------------------------

/// The first words with a standing agent.
fn meet<'a>(s: &'a crate::agents::Seen) -> El<'a> {
    let hint = tr(
        "Fråga vad den har gjort, eller säg vad den ska komma ihåg eller göra annorlunda.",
        "Ask what it has done, or tell it what to remember or do differently.",
    );
    let all = column![agent_face(&s.bot.name, 72.0), text::title2(s.bot.name.as_str()), text::body(s.bot.about.as_str()), soft(hint)]
        .spacing(12)
        .align_x(Alignment::Center);
    container(all).padding(24).center(Length::Fill).into()
}

fn welcome(a: &App) -> El<'_> {
    if let Some(s) = a.now.session.meta.agent.as_ref().and_then(|id| a.agents.get(id))
        && a.ready()
    {
        return meet(s);
    }
    let mut all = column![mark(64), text::title2(tr("Vad ska vi göra?", "What shall we do?"))]
        .spacing(14)
        .align_x(Alignment::Center)
        .width(Length::Fill);
    if a.ready() {
        all = all.push(soft(tr(
            "Loriner läser, skriver och kör i mappen du väljer, och frågar innan något ändras.",
            "Loriner reads, writes and runs in the folder you choose, and asks before anything is changed.",
        )).align_x(Alignment::Center));
        let ideas: [(Icon, &str, &str); 4] = [
            (Icon::Search, tr("Förklara projektet", "Explain the project"), tr("Förklara vad projektet i den här mappen gör och hur det är uppbyggt.", "Explain what the project in this folder does and how it is built.")),
            (Icon::Alert, tr("Hitta en bugg", "Find a bug"), tr("Leta efter buggar i koden här och föreslå hur de kan rättas. Ändra inget än.", "Look for bugs in the code here and suggest how to fix them. Change nothing yet.")),
            (Icon::Steps, tr("Planera något nytt", "Plan something new"), tr("Gör en plan för hur vi kan lägga till ", "Make a plan for how we can add ")),
            (Icon::Terminal, tr("Bygg och testa", "Build and test"), tr("Bygg projektet, kör testerna och rätta det som inte går igenom.", "Build the project, run the tests and fix what does not pass.")),
        ];
        let columns = if a.width < 560.0 { 1 } else { 2 };
        let mut grid = column![].spacing(10).max_width(620);
        for two in ideas.chunks(columns) {
            let mut line = row![].spacing(10);
            for (i, name, whole) in two {
                let inside = column![row![colored(*i, 16, accent), text::heading(*name)].spacing(9).align_y(Alignment::Center), soft(*whole)].spacing(6);
                let look = Look { rest: raised, over: |t| shade(t, 0.12), ink, radius: 14.0 };
                line = line.push(press(inside, look, Message::Say((*whole).into())).padding([13, 15]).width(Length::FillPortion(1)).height(92));
            }
            grid = grid.push(line);
        }
        all = all.push(space::vertical().height(8)).push(grid);
    } else {
        all = all
            .push(soft(tr("Välj vem som ska svara. Du kan lägga till fler när som helst.", "Choose who is to answer. More can be added at any time.")))
            .push(space::vertical().height(8))
            .push(begin(a));
    }
    let inside = container(all).padding([24, 24]).center_x(Length::Fill);
    // In the middle when there is room, otherwise it can be scrolled.
    container(scrollable(inside)).center_y(Length::Fill).width(Length::Fill).into()
}

/// The ways to get a model, when there is none.
fn begin(a: &App) -> El<'_> {
    let mut all = column![].spacing(8).max_width(560).width(Length::Fill);
    for account in loriner_core::accounts::Account::ALL {
        all = all.push(crate::settings::account(a, account));
    }
    let way = |picture: El<'static>, name: &'static str, about: String, m: Message| -> El<'static> {
        let words = column![text::heading(name), soft(about)].width(Length::Fill);
        let inside = row![picture, words, icon(Icon::Right, 16)].spacing(12).align_y(Alignment::Center);
        press(inside, Look { rest: raised, over: |t| shade(t, 0.12), ink, radius: 14.0 }, m).padding([12, 16]).width(Length::Fill).into()
    };
    all = all.push(way(
        badge(Icon::Key, 34.0),
        tr("API-nyckel", "API key"),
        tr("DeepSeek, OpenCode, OpenScale, OpenRouter och ett trettiotal till", "DeepSeek, OpenCode, OpenScale, OpenRouter and some thirty more").into(),
        Message::ShowSettings(Some(Tab::Models)),
    ));
    if loriner_core::system::present() {
        all = all.push(way(
            badge(Icon::Chip, 34.0),
            tr("Datorns egen agent", "The computer's own agent"),
            loriner_core::system::agent_model().unwrap_or_else(|| tr("Den som följer med systemet", "The one that comes with the system").into()),
            Message::Choose(engine::Choice::new(engine::SYSTEM, "")),
        ));
    }
    mouse_area(all).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_of_a_diff() {
        assert_eq!(count_lines("--- a\n+++ b\n@@ -1 +1,2 @@\n-x\n+y\n+z\n w\n"), (2, 1));
    }
}
