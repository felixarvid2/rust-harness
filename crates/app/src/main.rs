//! sele: an AI agent harness for the Linux desktop. Without arguments, or
//! with a folder, it opens the window; the rest is for the terminal (cli.rs).

mod app;
mod chat;
mod cli;
mod composer;
mod icons;
mod live;
mod picker;
mod settings;
mod side;
mod style;
mod words;

use sele_core::words::tr;

/// The window's size when it opens.
pub const SIZE: (f32, f32) = (1180.0, 800.0);

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(status) = cli::run(&args) {
        std::process::exit(status);
    }
    let folder = args.first().map(|f| sele_core::paths::expand(f));
    let folder = folder.map(|f| f.canonicalize().unwrap_or(f));
    if let Some(f) = folder.as_ref().filter(|f| !f.is_dir()) {
        eprintln!("sele: {}: {}", f.display(), tr("ingen sådan mapp (se sele --help)", "no such folder (see sele --help)"));
        std::process::exit(2);
    }
    let settings = cosmic::app::Settings::default()
        .size(cosmic::iced::Size::new(SIZE.0, SIZE.1))
        // Under X11 the renderer cannot draw on a window that is see-through.
        .transparent(std::env::var_os("WAYLAND_DISPLAY").is_some_and(|d| !d.is_empty()))
        .size_limits(cosmic::iced::Limits::NONE.min_width(400.0).min_height(420.0));
    if let Err(e) = cosmic::app::run::<app::App>(settings, app::Flags { folder }) {
        eprintln!("sele: {e}");
        std::process::exit(1);
    }
}
