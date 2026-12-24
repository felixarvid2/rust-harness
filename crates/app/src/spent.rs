//! What the models have been used for, lately or ever.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use cosmic::{
    Task,
    iced::{Alignment, Length, widget::row},
    widget::{column, container, space, text},
};
use loriner_core::{
    session,
    usage::{self, Used},
    words::tr,
};

use crate::{
    app::{App, Message as All},
    style::*,
    words,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Since {
    Day,
    Week,
    #[default]
    Month,
    Ever,
}

impl Since {
    const ALL: [Since; 4] = [Since::Day, Since::Week, Since::Month, Since::Ever];

    fn name(self) -> &'static str {
        match self {
            Since::Day => tr("Ett dygn", "A day"),
            Since::Week => tr("7 dagar", "7 days"),
            Since::Month => tr("30 dagar", "30 days"),
            Since::Ever => tr("Allt", "Everything"),
        }
    }

    /// Seconds since 1970.
    fn begins(self) -> u64 {
        let days = match self {
            Since::Day => 1,
            Since::Week => 7,
            Since::Month => 30,
            Since::Ever => return 0,
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
        now.as_secs().saturating_sub(days * 24 * 3600)
    }
}

#[derive(Debug, Clone)]
pub enum Message {
    Since(Since),
    Counted(Since, Vec<(String, Used)>),
}

#[derive(Default)]
pub struct Spent {
    since: Since,
    all: Option<Vec<(String, Used)>>,
}

impl App {
    pub fn count_spent(&self) -> Task<All> {
        let since = self.spent.since;
        cosmic::task::future(async move {
            // With the conversations of the standing agents, which are not in the list.
            let all = tokio::task::spawn_blocking(move || usage::by_model(&session::list(), since.begins())).await.unwrap_or_default();
            All::Spent(Message::Counted(since, all))
        })
    }

    pub fn update_spent(&mut self, m: Message) -> Task<All> {
        match m {
            Message::Since(s) => {
                self.spent.since = s;
                return self.count_spent();
            }
            Message::Counted(s, all) if s == self.spent.since => self.spent.all = Some(all),
            Message::Counted(..) => {}
        }
        Task::none()
    }
}

pub fn view(a: &App) -> El<'_> {
    let choices = Since::ALL.map(|s| word(None, s.name(), if s == a.spent.since { CHOSEN } else { QUIET }, All::Spent(Message::Since(s))));
    let mut all = column![
        soft(tr("Räknat på samtal som har använts under tiden. Det du har gått tillbaka från är inte med.", "Counted over the conversations that were used in that time. What you have gone back from is not in it.")),
        row(choices).spacing(4),
    ]
    .spacing(12);
    let Some(models) = &a.spent.all else { return all.into() };
    if models.is_empty() {
        return all.push(soft(tr("Inget än.", "Nothing yet."))).into();
    }
    let sum = |f: fn(&Used) -> u64| models.iter().map(|(_, u)| f(u)).sum::<u64>();
    let cost: f64 = models.iter().map(|(_, u)| u.cost).sum();
    let big = |name: &'static str, value: String| column![soft(name), text::title3(value)].spacing(2).width(Length::Fill);
    all = all.push(card(
        row![
            big(tr("Svar", "Answers"), sum(|u| u.answers).to_string()),
            big(tr("Läst", "Read"), words::count(sum(|u| u.input))),
            big(tr("Skrivet", "Written"), words::count(sum(|u| u.output))),
            big(tr("Kostnad", "Cost"), if cost > 0.0 { words::money(cost) } else { "–".into() }),
        ]
        .spacing(12),
    ));
    let most = models.iter().map(|(_, u)| u.output).max().unwrap_or(0).max(1);
    let mut list = column![].spacing(14);
    for (who, u) in models {
        let mut about = vec![
            format!("{} {}", u.answers, if u.answers == 1 { tr("svar", "answer") } else { tr("svar", "answers") }),
            format!("{} in · {} {}", words::count(u.input), words::count(u.output), tr("ut", "out")),
        ];
        if u.cached > 0 {
            about.push(format!("{} % {}", u.cached * 100 / u.input.max(1), tr("ur cachen", "from the cache")));
        }
        about.push(words::time(u.took));
        let part = (u.output * 1000 / most).clamp(4, 1000) as u16;
        let mut bar = row![container(space::horizontal()).width(Length::FillPortion(part)).height(6).class(filled(accent, 3.0))];
        if part < 1000 {
            bar = bar.push(container(space::horizontal()).width(Length::FillPortion(1000 - part)).height(6));
        }
        let cost = if u.cost > 0.0 { words::money(u.cost) } else { String::new() };
        list = list.push(
            column![
                row![one(text::body(who.as_str())).width(Length::Fill), text::body(cost)].spacing(10).align_y(Alignment::Center),
                container(bar).class(filled(|t| shade(t, 0.1), 3.0)),
                soft(about.join("  ·  ")),
            ]
            .spacing(6),
        );
    }
    all.push(card(list)).into()
}
