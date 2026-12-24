//! loriner: an AI agent harness for the Linux desktop. Without arguments, or
//! with a folder, it opens the window; the rest is for the terminal (cli.rs).

mod agents;
mod app;
mod background;
mod browser;
mod chat;
mod cli;
mod cli_agents;
mod cli_groups;
mod composer;
mod find;
mod groups;
mod hint;
mod icons;
mod kept;
mod live;
mod mail;
mod notify;
mod picker;
mod repo;
mod settings;
mod side;
mod spent;
mod steady;
mod style;
mod words;

use loriner_core::{config::Config, words::tr};

/// The window's size when it opens.
pub const SIZE: (f32, f32) = (1180.0, 800.0);

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    // What is wrong with the file is told later, by those who need it.
    loriner_core::words::speak(Config::load().map(|c| c.language).unwrap_or_default());
    if let Some(status) = cli::run(&args) {
        std::process::exit(status);
    }
    // From a notification: the window begins with this conversation.
    let open = if args.first().is_some_and(|a| a == "--open") && args.len() == 2 { args.drain(..).nth(1) } else { None };
    let folder = args.first().map(|f| loriner_core::paths::expand(f));
    let folder = folder.map(|f| f.canonicalize().unwrap_or(f));
    if let Some(f) = folder.as_ref().filter(|f| !f.is_dir()) {
        eprintln!("loriner: {}: {}", f.display(), tr("ingen sådan mapp (se loriner --help)", "no such folder (see loriner --help)"));
        std::process::exit(2);
    }
    let settings = cosmic::app::Settings::default()
        .size(cosmic::iced::Size::new(SIZE.0, SIZE.1))
        // Under X11 the renderer cannot draw on a window that is see-through.
        .transparent(std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()))
        .size_limits(cosmic::iced::Limits::NONE.min_width(400.0).min_height(420.0));
    let settings = match icon_theme() {
        Some(name) => settings.default_icon_theme(name),
        None => settings,
    };
    if let Err(e) = cosmic::app::run::<app::App>(settings, app::Flags { folder, open }) {
        eprintln!("loriner: {e}");
        std::process::exit(1);
    }
}

/// The buttons of the window take their pictures from the desktop's icons.
/// Where COSMIC's are not installed: those of GNOME or KDE.
fn icon_theme() -> Option<&'static str> {
    let dirs = std::env::var("XDG_DATA_DIRS").ok().filter(|d| !d.is_empty());
    let dirs = dirs.unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    let there = |theme: &str| std::env::split_paths(&dirs).any(|d| d.join("icons").join(theme).is_dir());
    if there("Cosmic") { None } else { ["Adwaita", "breeze"].into_iter().find(|t| there(t)) }
}
