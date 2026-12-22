//! The list of models, over the rest of the window: agents with accounts of
//! their own, and the providers that there are keys for.

use cosmic::{
    iced::{Alignment, Length, widget::row},
    widget::{column, container, scrollable, text, text_input},
};
use sele_core::{
    accounts::{Account, Status},
    engine::{self, Choice},
    models::Model,
    words::tr,
};

use crate::{
    app::{self, App, List, Message},
    composer::choice_words,
    icons::{Icon, colored, icon},
    settings::Tab,
    style::*,
    words,
};

/// So many of a provider's models are shown before one asks for the rest.
const FEW: usize = 6;
const MANY: usize = 60;

pub fn matches(m: &Model, owner: &str, search: &str) -> bool {
    let whole = format!("{} {} {owner}", m.id, m.name).to_lowercase();
    search.to_lowercase().split_whitespace().all(|w| whole.contains(w))
}

fn line<'a>(a: &'a App, c: Choice, name: String, about: String, end: String) -> El<'a> {
    let now = a.choice();
    let on = now.engine == c.engine && now.model == c.model;
    let mut inside = row![one(text::body(name)), one(soft(about)).width(Length::Fill), soft(end)].spacing(10).align_y(Alignment::Center);
    if on {
        inside = inside.push(colored(Icon::Check, 15, accent));
    }
    press(inside, if on { CHOSEN } else { QUIET }, Message::Choose(c)).padding([7, 10, 7, 44]).width(Length::Fill).into()
}

fn model<'a>(a: &'a App, engine: &str, m: &'a Model) -> El<'a> {
    let mut end = Vec::new();
    if let Some(w) = m.window {
        end.push(words::count(w));
    }
    if let Some(p) = m.price {
        end.push(if p.input + p.output == 0.0 { tr("gratis", "free").into() } else { format!("${} / ${}", p.input, p.output) });
    }
    let about = if m.name == m.id { String::new() } else { m.id.clone() };
    line(a, Choice::new(engine, &m.id), m.name.clone(), about, end.join("  ·  "))
}

fn group<'a>(picture: El<'a>, name: &'a str, about: String, again: Option<Message>) -> El<'a> {
    let mut r = row![picture, text::heading(name), one(soft(about)).width(Length::Fill)].spacing(10).align_y(Alignment::Center);
    if let Some(m) = again {
        r = r.push(sign(Icon::Again, tr("Hämta listan igen", "Fetch the list again"), QUIET, m));
    }
    r.padding([10, 6, 4, 10]).into()
}

/// A provider's models, as many as there is reason to show.
fn models<'a>(a: &'a App, engine: &'a str, owner: &str, to: &mut Vec<El<'a>>) {
    let quiet = |t: String| container(soft(t)).padding([4, 10, 6, 44]).into();
    match a.lists.get(engine) {
        Some(List::Ready(list)) => {
            let hits: Vec<&Model> = list.iter().filter(|m| matches(m, owner, &a.search)).collect();
            let most = if a.more.contains(engine) { usize::MAX } else if a.search.is_empty() { FEW } else { MANY };
            to.extend(hits.iter().take(most).map(|m| model(a, engine, m)));
            if hits.len() > most {
                let label = format!("{} {} {}", tr("Visa", "Show"), hits.len() - most, tr("till", "more"));
                to.push(press(text::caption(label), Look { ink: accent, ..QUIET }, Message::More(engine.into())).padding([6, 10, 6, 44]).width(Length::Fill).into());
            }
        }
        Some(List::Loading) => to.push(quiet(tr("Hämtar…", "Fetching…").into())),
        Some(List::Failed(e)) => to.push(container(painted(text::caption(e.as_str()), in_bad)).padding([4, 10, 6, 44]).into()),
        None => {}
    }
}

pub fn view(a: &App) -> El<'_> {
    let search = a.search.trim();
    let mut all: Vec<El> = Vec::new();

    if search.is_empty() && a.config.recent.len() > 1 {
        all.push(head(tr("Senast använda", "Used last")));
        for c in a.config.recent.iter().take(4) {
            let owner = a.config.provider(&c.engine).map(|p| p.name).unwrap_or_default();
            let on = a.choice().engine == c.engine && a.choice().model == c.model;
            let name = if on { choice_words(a, c) } else { named(a, c) };
            let mut inside = row![icon(if c.is_agent() { Icon::Agent } else { Icon::Spark }, 15), one(text::body(name)), one(soft(owner)).width(Length::Fill)]
                .spacing(10)
                .align_y(Alignment::Center);
            if on {
                inside = inside.push(colored(Icon::Check, 15, accent));
            }
            all.push(press(inside, if on { CHOSEN } else { QUIET }, Message::Choose(Choice::new(&c.engine, &c.model))).padding([7, 10]).width(Length::Fill).into());
        }
    }

    // The agents, each with its account.
    for account in Account::ALL {
        let engine = account.engine();
        let status = a.settings.status(account);
        let hit = |list: &List| matches!(list, List::Ready(l) if l.iter().any(|m| matches(m, account.name(), search)));
        let named = account.name().to_lowercase().contains(&search.to_lowercase());
        if !search.is_empty() && !named && !a.lists.get(engine).is_some_and(hit) {
            continue;
        }
        match status {
            Some(Status::SignedIn(who)) => {
                all.push(group(face(account, 24.0), account.name(), who.clone(), None));
                if named || search.is_empty() {
                    all.push(line(a, Choice::new(engine, ""), tr("Kontots standardmodell", "The account's usual model").into(), String::new(), String::new()));
                }
                models(a, engine, account.name(), &mut all);
            }
            Some(Status::Unknown(e)) if search.is_empty() => all.push(group(face(account, 24.0), account.name(), e.clone(), None)),
            _ => {}
        }
    }
    if sele_core::system::present() && (search.is_empty() || "systemagenten system agent goose".contains(&search.to_lowercase())) {
        all.push(group(badge(Icon::Chip, 24.0), tr("Datorns egen agent", "The computer's own agent"), String::new(), None));
        all.push(line(
            a,
            Choice::new(engine::SYSTEM, ""),
            tr("Systemagenten", "The system agent").into(),
            sele_core::system::agent_model().unwrap_or_default(),
            String::new(),
        ));
    }

    for (p, list) in a.lists_of_providers() {
        let hit = !matches!(list, List::Ready(l) if !l.iter().any(|m| matches(m, &p.name, search)));
        if !hit || (!search.is_empty() && !matches!(list, List::Ready(_))) {
            continue;
        }
        all.push(group(tile(&p.name, 24.0), &p.name, String::new(), Some(Message::Refresh(p.id.clone()))));
        models(a, &p.id, &p.name, &mut all);
    }
    if all.is_empty() {
        let words = if search.is_empty() {
            tr("Här blir det en lista när du har loggat in eller lagt till en nyckel.", "There will be a list here once you have signed in or added a key.")
        } else {
            tr("Ingen modell heter så.", "No model has that name.")
        };
        all.push(container(soft(words)).padding(16).into());
    }

    let field = text_input::search_input(tr("Sök modell", "Search for a model"), a.search.as_str())
        .id(app::search_id())
        .on_input(Message::Search)
        .on_clear(Message::Search(String::new()))
        .width(Length::Fill);
    let foot = row![
        word(Some(Icon::Person), tr("Logga in", "Sign in"), QUIET, Message::ShowSettings(Some(Tab::Accounts))),
        word(Some(Icon::Key), tr("Lägg till API-nyckel", "Add an API key"), QUIET, Message::ShowSettings(Some(Tab::Models))),
        cosmic::widget::space::horizontal().width(Length::Fill),
        word(None, tr("Stäng", "Close"), NORMAL, Message::Picker(false)),
    ]
    .spacing(6);
    let list = scrollable(cosmic::widget::column::with_children(all).spacing(1).padding([0, 8, 0, 0])).height(Length::Fill);
    let width = (a.width - 40.0).min(640.0);
    container(column![field, list, foot].spacing(10)).padding(14).width(width).height(560).class(floating()).into()
}

fn named(a: &App, c: &Choice) -> String {
    if app::is_system(c) {
        return tr("Systemagenten", "The system agent").into();
    }
    let known = match a.lists.get(&c.engine) {
        Some(List::Ready(l)) => l.iter().find(|m| m.id == c.model).map(|m| m.name.clone()),
        _ => None,
    };
    let model = known.unwrap_or_else(|| c.model.clone());
    match Account::from_engine(&c.engine) {
        Some(a) if model.is_empty() => a.name().into(),
        Some(a) => format!("{} · {model}", a.name()),
        None => model,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sele_core::models::guess;

    #[test]
    fn search_takes_every_word() {
        let m = guess("openrouter", "deepseek/deepseek-v4-pro");
        assert!(matches(&m, "OpenRouter", ""));
        assert!(matches(&m, "OpenRouter", "Deep pro"));
        assert!(matches(&m, "OpenRouter", "openr v4"));
        assert!(!matches(&m, "OpenRouter", "deep flash"));
    }
}
