//! What everything on the screen is built of. The colours are the desktop's
//! own, so the app follows its light and dark themes and its accent.

use std::borrow::Cow;

use cosmic::{
    Element,
    iced::{
        Alignment, Background, Border, Color, Degrees, Gradient, Length, Shadow, Vector,
        core::text::{Ellipsize, EllipsizeHeightLimit, Wrapping},
        gradient,
        widget::row,
    },
    theme,
    widget::{self, button, column, container, space, text},
};

use loriner_core::accounts::Account;

use crate::{
    app::Message,
    icons::{Icon, colored, icon},
};

pub type El<'a> = Element<'a, Message>;
pub type Paint = fn(&cosmic::Theme) -> Color;

const BRAND: [Color; 2] = [Color::from_rgb8(0x7b, 0x5c, 0xff), Color::from_rgb8(0x17, 0xa2, 0xc4)];

// --- colours ----------------------------------------------------------------------

pub fn ink(t: &cosmic::Theme) -> Color {
    t.cosmic().on_bg_color().into()
}

/// The text's colour, so much of it.
pub fn shade(t: &cosmic::Theme, alpha: f32) -> Color {
    Color { a: alpha, ..ink(t) }
}

pub fn soft_ink(t: &cosmic::Theme) -> Color {
    shade(t, 0.66)
}

pub fn accent(t: &cosmic::Theme) -> Color {
    t.cosmic().accent_text_color().into()
}

pub fn good(t: &cosmic::Theme) -> Color {
    t.cosmic().success_text_color().into()
}

pub fn warn(t: &cosmic::Theme) -> Color {
    t.cosmic().warning_text_color().into()
}

pub fn bad(t: &cosmic::Theme) -> Color {
    t.cosmic().destructive_text_color().into()
}

fn weak(c: Color, alpha: f32) -> Color {
    Color { a: alpha, ..c }
}

/// The page that the conversation lies on: a little apart from the window.
pub fn page(t: &cosmic::Theme) -> Color {
    let c: Color = t.cosmic().bg_color().into();
    let to = if t.cosmic().is_dark { 0.0 } else { 1.0 };
    let mix = |a: f32| a + (to - a) * if t.cosmic().is_dark { 0.28 } else { 0.75 };
    Color::from_rgb(mix(c.r), mix(c.g), mix(c.b))
}

/// A card on the page.
pub fn raised(t: &cosmic::Theme) -> Color {
    let p = page(t);
    if t.cosmic().is_dark {
        Color::from_rgb(p.r + 0.055, p.g + 0.055, p.b + 0.06)
    } else {
        Color::WHITE
    }
}

// --- text -------------------------------------------------------------------------

type Text<'a> = widget::Text<'a, cosmic::Theme>;

fn soft_style(t: &cosmic::Theme) -> cosmic::iced::widget::text::Style {
    cosmic::iced::widget::text::Style { color: Some(soft_ink(t)), ..Default::default() }
}

pub fn soft<'a>(s: impl Into<Cow<'a, str>> + 'a) -> Text<'a> {
    text::caption(s).class(theme::Text::Custom(soft_style))
}

pub fn painted<'a>(t: Text<'a>, color: fn(&cosmic::Theme) -> cosmic::iced::widget::text::Style) -> Text<'a> {
    t.class(theme::Text::Custom(color))
}

macro_rules! inks {
    ($($name:ident $of:ident)*) => {$(
        pub fn $name(t: &cosmic::Theme) -> cosmic::iced::widget::text::Style {
            cosmic::iced::widget::text::Style { color: Some($of(t)), ..Default::default() }
        }
    )*};
}
inks! { in_good good in_warn warn in_bad bad in_soft soft_ink in_accent accent }

/// On one line, with three dots where it is cut.
pub fn one<'a>(t: Text<'a>) -> Text<'a> {
    t.wrapping(Wrapping::None).ellipsize(Ellipsize::End(EllipsizeHeightLimit::Lines(1)))
}

/// A path is best cut at its beginning.
pub fn one_end<'a>(t: Text<'a>) -> Text<'a> {
    t.wrapping(Wrapping::None).ellipsize(Ellipsize::Start(EllipsizeHeightLimit::Lines(1)))
}

pub fn mono<'a>(s: impl Into<Cow<'a, str>> + 'a) -> widget::selectable_text::SelectableText<'a> {
    widget::selectable_text::SelectableText::new(s.into())
        .font(cosmic::font::mono())
        .size(12.5)
        .line_height(cosmic::iced::core::text::LineHeight::Relative(1.45))
        .wrapping(Wrapping::WordOrGlyph)
}

// --- surfaces ---------------------------------------------------------------------

pub fn filled(color: impl Fn(&cosmic::Theme) -> Color + 'static, radius: f32) -> theme::Container<'static> {
    theme::Container::custom(move |t| container::Style {
        background: Some(Background::Color(color(t))),
        border: Border { radius: radius.into(), ..Default::default() },
        ..Default::default()
    })
}

/// A card with a thin line around it.
pub fn lined(fill: Paint, line: impl Fn(&cosmic::Theme) -> Color + 'static, radius: f32) -> theme::Container<'static> {
    theme::Container::custom(move |t| container::Style {
        background: Some(Background::Color(fill(t))),
        border: Border { radius: radius.into(), width: 1.0, color: line(t) },
        ..Default::default()
    })
}

pub fn hair(t: &cosmic::Theme) -> Color {
    shade(t, if t.cosmic().is_dark { 0.1 } else { 0.13 })
}

/// What floats over the rest: menus and the model list.
pub fn floating() -> theme::Container<'static> {
    theme::Container::custom(|t| container::Style {
        background: Some(Background::Color(raised(t))),
        text_color: Some(ink(t)),
        icon_color: Some(ink(t)),
        border: Border { radius: 14.0.into(), width: 1.0, color: shade(t, 0.16) },
        shadow: Shadow { color: Color { a: 0.35, ..Color::BLACK }, offset: Vector::new(0.0, 6.0), blur_radius: 24.0 },
        ..Default::default()
    })
}

pub fn card<'a>(content: impl Into<El<'a>>) -> El<'a> {
    container(content).padding([14, 16]).width(Length::Fill).class(lined(raised, hair, 14.0)).into()
}

/// A dot, for something that goes on or waits.
pub fn dot<'a>(size: f32, color: impl Fn(&cosmic::Theme) -> Color + 'static) -> El<'a> {
    container(space::horizontal().width(size)).height(size).width(size).class(filled(color, size / 2.0)).into()
}

/// A coloured tile with a letter, for a provider that has no picture here.
pub fn tile<'a>(name: &str, size: f32) -> El<'a> {
    // The same name always has the same colour.
    let hash = name.bytes().fold(7u32, |h, b| h.wrapping_mul(31).wrapping_add(u32::from(b)));
    let hue = (hash % 360) as f32;
    let letter = name.chars().next().unwrap_or('?').to_uppercase().to_string();
    let letter = text(letter).size(size * 0.46).font(cosmic::font::bold()).class(theme::Text::Color(Color::WHITE));
    container(letter)
        .center(size)
        .class(theme::Container::custom(move |_| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                gradient::Linear::new(Degrees(135.0))
                    .add_stop(0.0, from_hue(hue, 0.56))
                    .add_stop(1.0, from_hue(hue + 38.0, 0.4)),
            ))),
            border: Border { radius: (size * 0.28).into(), ..Default::default() },
            ..Default::default()
        }))
        .into()
}

/// A standing agent: round and with eyes, unlike everything else.
pub fn agent_face<'a>(name: &str, size: f32) -> El<'a> {
    let hash = name.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    let hue = ((hash ^ (hash >> 13)) % 360) as f32;
    let eye = || container(space::horizontal().width(size * 0.11)).height(size * 0.22).width(size * 0.11).class(filled(|_| Color::WHITE, size * 0.055));
    container(row![eye(), eye()].spacing(size * 0.17))
        .center(size)
        .class(theme::Container::custom(move |_| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(
                gradient::Linear::new(Degrees(155.0)).add_stop(0.0, from_hue(hue, 0.6)).add_stop(1.0, from_hue(hue + 48.0, 0.4)),
            ))),
            border: Border { radius: (size * 0.5).into(), ..Default::default() },
            ..Default::default()
        }))
        .into()
}

/// A picture on the brand's colours.
pub fn badge<'a>(i: Icon, size: f32) -> El<'a> {
    on(i, size, BRAND)
}

/// One for each account, in colours that tell them apart.
pub fn face<'a>(a: Account, size: f32) -> El<'a> {
    let colors = match a {
        Account::Claude => [Color::from_rgb8(0xe0, 0x8a, 0x5f), Color::from_rgb8(0xb8, 0x53, 0x38)],
        Account::Codex => [Color::from_rgb8(0x2f, 0xb3, 0x8a), Color::from_rgb8(0x12, 0x73, 0x66)],
        Account::Google => [Color::from_rgb8(0x5a, 0x95, 0xf5), Color::from_rgb8(0x3f, 0x5b, 0xd8)],
    };
    on(Icon::Agent, size, colors)
}

fn on<'a>(i: Icon, size: f32, [from, to]: [Color; 2]) -> El<'a> {
    container(colored(i, (size * 0.56) as u16, |_| Color::WHITE))
        .center(size)
        .class(theme::Container::custom(move |_| container::Style {
            background: Some(Background::Gradient(Gradient::Linear(gradient::Linear::new(Degrees(135.0)).add_stop(0.0, from).add_stop(1.0, to)))),
            border: Border { radius: (size * 0.28).into(), ..Default::default() },
            ..Default::default()
        }))
        .into()
}

fn from_hue(hue: f32, light: f32) -> Color {
    let (s, h) = (0.52, hue.rem_euclid(360.0) / 60.0);
    let c = (1.0 - (2.0 * light - 1.0).abs()) * s;
    let x = c * (1.0 - (h.rem_euclid(2.0) - 1.0).abs());
    let (r, g, b) = match h as u8 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    let m = light - c / 2.0;
    Color::from_rgb(r + m, g + m, b + m)
}

// --- buttons ----------------------------------------------------------------------

/// How a button looks: its colour at rest, under the pointer, and its text.
#[derive(Clone, Copy)]
pub struct Look {
    pub rest: Paint,
    pub over: Paint,
    pub ink: Paint,
    pub radius: f32,
}

fn clear(_: &cosmic::Theme) -> Color {
    Color::TRANSPARENT
}

/// Nothing until the pointer is on it.
pub const QUIET: Look = Look { rest: clear, over: |t| shade(t, 0.09), ink, radius: 9.0 };
pub const CHOSEN: Look = Look { rest: |t| shade(t, 0.1), over: |t| shade(t, 0.14), ink, radius: 9.0 };
pub const CHIP: Look = Look { rest: |t| shade(t, 0.06), over: |t| shade(t, 0.12), ink, radius: 9.0 };
pub const PRIMARY: Look = Look {
    rest: |t| t.cosmic().accent_color().into(),
    over: |t| t.cosmic().accent.hover.into(),
    ink: |t| t.cosmic().on_accent_color().into(),
    radius: 10.0,
};
pub const DANGER: Look = Look { rest: |t| weak(bad(t), 0.13), over: |t| weak(bad(t), 0.24), ink: bad, radius: 10.0 };
pub const NORMAL: Look = Look { rest: |t| shade(t, 0.09), over: |t| shade(t, 0.15), ink, radius: 10.0 };
pub const WARY: Look = Look { rest: |t| weak(warn(t), 0.14), over: |t| weak(warn(t), 0.22), ink: warn, radius: 9.0 };
pub const LIT: Look = Look { rest: |t| weak(accent(t), 0.15), over: |t| weak(accent(t), 0.24), ink: accent, radius: 9.0 };

pub fn class(look: Look) -> theme::Button {
    let style = move |t: &cosmic::Theme, focused: bool, over: bool, alpha: f32| {
        let mut color = (look.ink)(t);
        color.a *= alpha;
        let mut back = if over { (look.over)(t) } else { (look.rest)(t) };
        back.a *= alpha;
        button::Style {
            background: (back.a > 0.0).then_some(Background::Color(back)),
            text_color: Some(color),
            icon_color: Some(color),
            border_radius: look.radius.into(),
            outline_width: if focused { 2.0 } else { 0.0 },
            outline_color: t.cosmic().accent_color().into(),
            ..button::Style::new()
        }
    };
    theme::Button::Custom {
        active: Box::new(move |f, t| style(t, f, false, 1.0)),
        disabled: Box::new(move |t| style(t, false, false, 0.45)),
        hovered: Box::new(move |f, t| style(t, f, true, 1.0)),
        pressed: Box::new(move |f, t| style(t, f, true, 1.0)),
    }
}

pub fn press<'a>(content: impl Into<El<'a>>, look: Look, message: impl Into<Option<Message>>) -> widget::Button<'a, Message> {
    button::custom(content).class(class(look)).padding([6, 10]).on_press_maybe(message.into())
}

/// A button with a word, and perhaps a picture before it.
pub fn word<'a>(i: Option<Icon>, label: impl Into<Cow<'a, str>> + 'a, look: Look, message: impl Into<Option<Message>>) -> El<'a> {
    let mut inside = row![].spacing(7).align_y(Alignment::Center);
    if let Some(i) = i {
        inside = inside.push(icon(i, 15));
    }
    press(inside.push(text::body(label).wrapping(Wrapping::None)), look, message).padding([7, 13]).into()
}

/// A button that is only a picture, with its meaning when the pointer stays.
pub fn sign<'a>(i: Icon, about: impl Into<Cow<'a, str>> + 'a, look: Look, message: impl Into<Option<Message>>) -> El<'a> {
    let b = press(container(icon(i, 16)).center(Length::Fill), look, message).padding(0).width(30).height(30);
    tip(b, about)
}

pub fn tip<'a>(content: impl Into<El<'a>>, about: impl Into<Cow<'a, str>> + 'a) -> El<'a> {
    widget::tooltip(content, text::caption(about), widget::tooltip::Position::Top).into()
}

/// A line in a menu.
pub fn choice<'a>(i: Option<Icon>, label: &'a str, about: &'a str, on: bool, message: Message) -> El<'a> {
    let mut line = row![].spacing(10).align_y(Alignment::Center).width(Length::Fill);
    if let Some(i) = i {
        line = line.push(icon(i, 16));
    }
    let mut words = column![one(text::body(label))].width(Length::Fill);
    if !about.is_empty() {
        words = words.push(soft(about));
    }
    line = line.push(words);
    if on {
        line = line.push(colored(Icon::Check, 16, accent));
    }
    press(line, QUIET, message).padding([7, 10]).width(Length::Fill).into()
}

pub fn menu<'a>(items: Vec<El<'a>>, width: f32) -> El<'a> {
    container(widget::column::with_children(items).spacing(2)).padding(6).width(width).class(floating()).into()
}

pub fn head<'a>(s: impl Into<Cow<'a, str>> + 'a) -> El<'a> {
    container(soft(s).font(cosmic::font::semibold())).padding([6, 10, 2, 10]).into()
}

/// A field to search in.
pub fn search<'a>(hint: &'a str, value: &'a str, to: impl Fn(String) -> Message + 'a) -> widget::text_input::TextInput<'a, Message> {
    let glass = container(colored(Icon::Search, 16, soft_ink)).padding([0, 4, 0, 10]);
    widget::text_input::text_input(hint, value).leading_icon(glass.into()).on_input(to).width(Length::Fill)
}

/// A field for a key: what is written there is not shown.
pub fn secret<'a>(hint: &'a str, value: &'a str, to: impl Fn(String) -> Message + 'a) -> widget::text_input::TextInput<'a, Message> {
    let key = container(colored(Icon::Key, 16, soft_ink)).padding([0, 4, 0, 10]);
    widget::text_input::text_input(hint, value).password().leading_icon(key.into()).on_input(to).width(Length::Fill)
}
