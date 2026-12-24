//! Beside the conversation: the list of them on the left, the plan and the
//! changed files on the right.

use std::path::Path;

use cosmic::{
    iced::{Alignment, Background, Border, Length, widget::row},
    widget::{button, column, container, popover, scrollable, space, text, text_input},
};
use loriner_core::{
    event::StepStatus,
    paths,
    session::{self, Meta},
    words::tr,
};

use crate::{
    agents,
    app::{self, App, Menu, Message},
    groups,
    icons::{Icon, colored, icon},
    kept::{kept, looks},
    settings::Tab,
    style::*,
};

const SIDE: f32 = 264.0;
const PANEL: f32 = 292.0;
/// More than this is not drawn: everything drawn costs time with every letter.
const MOST_FILES: usize = 100;
/// So many conversations at first, and so many more each time they are asked for.
pub const TALKS: usize = 60;

/// The page with what is beside it.
pub fn around<'a>(a: &'a App, main: El<'a>) -> El<'a> {
    let alone = a.narrow() && a.side_shown();
    let mut all = row![];
    if a.side_shown() {
        let side = if a.tab.is_some() { settings(a) } else { conversations(a) };
        let width = if alone { Length::Fill } else { Length::Fixed(SIDE) };
        all = all.push(container(side).width(width).height(Length::Fill));
    }
    if !alone {
        let left = if a.side_shown() { 0 } else { 8 };
        let lie = container(main).width(Length::Fill).height(Length::Fill).clip(true).class(lined(page, hair, 14.0));
        all = all.push(container(lie).padding([0, 8, 8, left]).width(Length::Fill).height(Length::Fill));
        if a.panel_shown() {
            all = all.push(container(panel(a)).width(PANEL).height(Length::Fill).padding([0, 8, 8, 0]));
        }
    }
    // The window has no background of its own here.
    let round = !a.maximized();
    let ground = cosmic::theme::Container::custom(move |t| container::Style {
        background: Some(Background::Color(t.cosmic().background(t.transparent).base.into())),
        border: Border { radius: if round { bottom(t) } else { 0.0.into() }, ..Default::default() },
        text_color: Some(ink(t)),
        icon_color: Some(ink(t)),
        ..Default::default()
    });
    container(all.width(Length::Fill).height(Length::Fill)).class(ground).into()
}

/// The window's lower corners.
fn bottom(t: &cosmic::Theme) -> cosmic::iced::border::Radius {
    let r = t.cosmic().radius_s().map(|r| if r < 4.0 { r } else { r + 4.0 });
    [0.0, 0.0, (r[2] - 1.0).max(0.0), (r[3] - 1.0).max(0.0)].into()
}

fn line<'a>(i: Icon, label: &'a str, on: bool, message: Message) -> El<'a> {
    let inside = row![icon(i, 16), one(text::body(label)).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
    press(inside, if on { CHOSEN } else { QUIET }, message).padding([8, 10]).width(Length::Fill).into()
}

fn folder_name(p: &Path) -> String {
    if p == paths::home() {
        return tr("Hemmappen", "Home").into();
    }
    p.file_name().map_or_else(|| p.display().to_string(), |n| n.to_string_lossy().into_owned())
}

/// By folder, the one used last at the top.
pub fn by_folder<'a>(metas: &[&'a Meta]) -> Vec<(&'a Path, Vec<&'a Meta>)> {
    let mut all: Vec<(&Path, Vec<&Meta>)> = Vec::new();
    for m in metas.iter().copied() {
        match all.iter_mut().find(|(f, _)| *f == m.cwd) {
            Some((_, l)) => l.push(m),
            None => all.push((&m.cwd, vec![m])),
        }
    }
    all
}

fn conversations(a: &App) -> El<'_> {
    let mut list = column![groups::beside(a), agents::beside(a), space::vertical().height(6)].spacing(2).padding([0, 10, 10, 10]);
    if a.metas.is_empty() {
        list = list.push(
            container(soft(tr("Samtalen samlas här, mapp för mapp.", "Conversations gather here, folder by folder."))).padding([8, 10]),
        );
    }
    let look = looks();
    let mut pinned = a.metas.iter().filter(|m| m.pinned).peekable();
    if pinned.peek().is_some() {
        let name = soft(tr("Fästa", "Pinned")).font(cosmic::font::semibold());
        list = list.push(row![colored(Icon::Pin, 14, soft_ink), name].spacing(8).align_y(Alignment::Center).padding([10, 4, 2, 10]));
        list = pinned.fold(list, |l, m| l.push(conversation(a, m, look)));
    }
    let shown = a.talks.min(a.metas.len());
    let recent: Vec<&Meta> = a.metas[..shown].iter().filter(|m| !m.pinned).collect();
    for (folder, metas) in by_folder(&recent) {
        let new = press(container(icon(Icon::Plus, 14)).center(Length::Fill), QUIET, Message::New(Some(folder.into())))
            .padding(0)
            .width(24)
            .height(24);
        let name = one(soft(folder_name(folder)).font(cosmic::font::semibold())).width(Length::Fill);
        list = list.push(
            row![
                tip(row![colored(Icon::Folder, 14, soft_ink), name].spacing(8).align_y(Alignment::Center).width(Length::Fill), paths::short(folder)),
                tip(new, tr("Nytt samtal i mappen", "New conversation in the folder")),
            ]
            .align_y(Alignment::Center)
            .padding([10, 4, 2, 10]),
        );
        for m in metas {
            list = list.push(conversation(a, m, look));
        }
    }
    if shown < a.metas.len() {
        let label = format!("{} ({})", tr("Visa fler", "Show more"), a.metas.len() - shown);
        list = list.push(container(word(None, label, CHIP, Message::MoreTalks)).padding([8, 0]).center_x(Length::Fill));
    }
    let foot = column![line(Icon::Sliders, tr("Inställningar", "Settings"), false, Message::ShowSettings(Some(Tab::Accounts)))].padding([6, 10, 10, 10]);
    column![
        row![
            line(Icon::Plus, tr("Nytt samtal", "New conversation"), a.agents.page.is_none() && a.now.session.is_empty() && a.now.session.meta.agent.is_none(), Message::New(None)),
            sign(Icon::Search, tr("Sök i alla samtal (Ctrl F)", "Search all conversations (Ctrl F)"), QUIET, Message::Find(crate::find::Message::Open(true))),
        ]
        .spacing(2)
        .align_y(Alignment::Center)
        .padding([0, 10, 4, 10]),
        scrollable(list).height(Length::Fill).width(Length::Fill),
        foot,
    ]
    .height(Length::Fill)
    .into()
}

fn conversation<'a>(a: &'a App, m: &'a Meta, look: u64) -> El<'a> {
    if a.deleting.as_deref() == Some(&m.id) {
        return container(
            row![
                one(text::body(tr("Ta bort samtalet?", "Delete it?"))).width(Length::Fill),
                press(text::body(tr("Ja", "Yes")), DANGER, Message::ReallyDelete(m.id.clone())).padding([4, 10]),
                press(text::body(tr("Nej", "No")), NORMAL, Message::Delete(None)).padding([4, 10]),
            ]
            .spacing(6)
            .align_y(Alignment::Center),
        )
        .padding([3, 4, 3, 10])
        .into();
    }
    let here = a.agents.page.is_none() && a.now.id() == m.id;
    if let (true, Some(name)) = (here, &a.renaming) {
        let field = text_input::text_input("", name.as_str()).on_input(Message::Rename).on_submit(|_| Message::Renamed).id(app::name_id()).width(Length::Fill);
        return container(field).padding([2, 0]).into();
    }
    let live = if a.now.id() == m.id { Some(&a.now) } else { a.others.get(&m.id) };
    // Which of the colours the dot has.
    const DOTS: [Paint; 3] = [warn, accent, good];
    let (color, ago) = match live {
        Some(l) if !l.session.transcript.asks.is_empty() => (Some(0), None),
        Some(l) if l.busy() => (Some(1), None),
        Some(l) if l.unseen => (Some(2), None),
        _ if here => (None, None),
        _ => (None, Some(session::ago(m.updated))),
    };
    let key = (&m.id, &m.title, here, color, ago.clone(), look);
    let open = kept(key, move || {
        let inside = row![one(text::body(m.title.clone())).width(Length::Fill)].spacing(8).align_y(Alignment::Center);
        let inside = inside.push_maybe(color.map(|c: usize| dot(8.0, DOTS[c]))).push_maybe(ago.map(soft));
        button::custom(inside)
            .class(class(if here { CHOSEN } else { QUIET }))
            .padding([7, 10])
            .width(Length::Fill)
            .on_press(Message::Open(m.id.clone()))
            .into()
    });
    if here {
        let mut more = popover(sign(Icon::Dots, tr("Mer", "More"), QUIET, Message::Menu(Some(Menu::Talk)))).position(popover::Position::Bottom).on_close(Message::Menu(None));
        if a.menu == Some(Menu::Talk) {
            more = more.popup(menu(
                vec![
                    choice(Some(Icon::Pencil), tr("Byt namn", "Rename"), "", false, Message::Rename(m.title.clone())),
                    choice(Some(Icon::Pin), if m.pinned { tr("Lossa", "Unpin") } else { tr("Fäst överst", "Pin at the top") }, "", false, Message::Pin),
                    choice(Some(Icon::Copy), tr("Kopiera som Markdown", "Copy as Markdown"), "", false, Message::CopyAll),
                    choice(Some(Icon::Out), tr("Spara som fil…", "Save as a file…"), "", false, Message::Export),
                    choice(Some(Icon::Trash), tr("Ta bort", "Delete"), "", false, Message::Delete(Some(m.id.clone()))),
                ],
                240.0,
            ));
        }
        row![open, more]
            .spacing(2)
            .align_y(Alignment::Center)
            .into()
    } else {
        open
    }
}

fn settings(a: &App) -> El<'_> {
    let mut all = column![line(Icon::Left, tr("Till samtalen", "To the conversations"), false, Message::ShowSettings(None)), space::vertical().height(10)]
        .spacing(2)
        .padding([0, 10, 10, 10]);
    for t in Tab::all() {
        all = all.push(line(t.icon(), t.name(), a.tab == Some(t), Message::ShowSettings(Some(t))));
    }
    all.into()
}

// --- the plan and the files -------------------------------------------------------

fn panel(a: &App) -> El<'_> {
    let mut all = column![].spacing(10);
    let plan = &a.now.session.transcript.plan;
    if !plan.is_empty() {
        let done = plan.iter().filter(|s| s.status == StepStatus::Done).count();
        let mut steps = column![title(Icon::Steps, tr("Plan", "Plan"), format!("{done}/{}", plan.len()))].spacing(9);
        for s in plan {
            let (mark, words): (El, _) = match s.status {
                StepStatus::Done => (colored(Icon::Check, 14, good).into(), painted(text::body(s.text.as_str()), in_soft)),
                StepStatus::Doing => {
                    (container(dot(8.0, accent)).center(14).into(), text::body(s.text.as_str()).font(cosmic::font::semibold()))
                }
                StepStatus::Todo => (container(dot(6.0, |t| shade(t, 0.3))).center(14).into(), text::body(s.text.as_str())),
            };
            steps = steps.push(row![container(mark).padding([3, 0, 0, 0]), words.width(Length::Fill)].spacing(9));
        }
        all = all.push(card(steps));
    }
    let files = &a.now.files;
    if !files.is_empty() {
        let mut list = column![title(Icon::File, tr("Ändrade filer", "Changed files"), files.len().to_string())].spacing(4);
        for f in files.iter().take(MOST_FILES) {
            let path = Path::new(&f.path);
            let shown = path.strip_prefix(&a.now.session.meta.cwd).map_or_else(|_| paths::short(path), |p| p.display().to_string());
            let look = press(one_end(text::body(shown)), QUIET, Message::Repo(crate::repo::Message::File(f.path.clone()))).padding([3, 6]).width(Length::Fill);
            let undo = (!a.now.busy()).then(|| Message::PutBack(f.path.clone()));
            list = list.push(
                row![
                    tip(look, f.path.clone()),
                    painted(text::caption(format!("+{}", f.plus)), in_good),
                    painted(text::caption(format!("−{}", f.minus)), in_bad),
                    sign(Icon::Undo, tr("Återställ filen", "Put the file back"), QUIET, undo),
                ]
                .spacing(7)
                .align_y(Alignment::Center),
            );
        }
        if files.len() > MOST_FILES {
            list = list.push(soft(format!("… {} {}", files.len() - MOST_FILES, tr("till", "more"))));
        }
        all = all.push(card(list));
    }
    scrollable(all).height(Length::Fill).width(Length::Fill).into()
}

fn title<'a>(i: Icon, name: &'a str, about: String) -> El<'a> {
    row![colored(i, 15, soft_ink), text::heading(name).width(Length::Fill), soft(about)].spacing(8).align_y(Alignment::Center).into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use loriner_core::{engine::Choice, permission::Mode, session::Session};

    #[test]
    fn folders_come_in_the_order_they_were_used() {
        let meta = |cwd: &str, title: &str| {
            let mut m = Session::new(cwd.into(), Choice::new("x", "y"), Mode::Ask).meta;
            m.title = title.into();
            m
        };
        let metas = [meta("/a", "1"), meta("/b", "2"), meta("/a", "3")];
        let all = by_folder(&metas.iter().collect::<Vec<_>>());
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].0, Path::new("/a"));
        assert_eq!(all[0].1.iter().map(|m| m.title.as_str()).collect::<Vec<_>>(), ["1", "3"]);
    }
}
