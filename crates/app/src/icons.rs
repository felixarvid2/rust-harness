//! The app's own pictures, drawn with lines, so that they are there whatever
//! icon theme the desktop has.

use std::rc::Rc;

use cosmic::{
    iced::Color,
    theme,
    widget::{self, icon as cosmic_icon},
};

macro_rules! icons {
    ($($name:ident $lines:literal)*) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        pub enum Icon { $($name),* }

        impl Icon {
            #[cfg(test)]
            pub const ALL: &[Icon] = &[$(Icon::$name),*];

            pub fn svg(self) -> &'static str {
                match self {
                    $(Icon::$name => concat!(
                        r##"<svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round">"##,
                        $lines,
                        "</svg>"
                    )),*
                }
            }
        }
    };
}

icons! {
    Plus r#"<path d="M12 5v14M5 12h14"/>"#
    Sliders r#"<path d="M4 7h9M19 7h1M4 17h1M11 17h9"/><circle cx="16" cy="7" r="2.6"/><circle cx="8" cy="17" r="2.6"/>"#
    Folder r#"<path d="M3 18V6.5A1.5 1.5 0 0 1 4.500 5h4.300l2.200 2.500h8.500A1.500 1.500 0 0 1 21 9v9a1.500 1.500 0 0 1-1.500 1.500h-15A1.500 1.500 0 0 1 3 18z"/>"#
    Up r#"<path d="M12 19V5M6 11l6-6 6 6"/>"#
    Stop r##"<rect x="7" y="7" width="10" height="10" rx="2" fill="#000"/>"##
    File r#"<path d="M14 3H7a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h10a2 2 0 0 0 2-2V8zM14 3v5h5M9 13h6M9 17h4"/>"#
    Pencil r#"<path d="M4 20l1-4.500L16.500 4a2 2 0 0 1 3 0l.5.500a2 2 0 0 1 0 3L8.500 19zM14.500 6l3.500 3.500"/>"#
    Terminal r#"<rect x="3" y="4.500" width="18" height="15" rx="2.500"/><path d="M7 9.500l3 2.500-3 2.500M12.500 15H17"/>"#
    Search r#"<circle cx="11" cy="11" r="6.500"/><path d="M16 16l4.500 4.500"/>"#
    Globe r#"<circle cx="12" cy="12" r="9"/><path d="M3 12h18M12 3c3 3 3.500 6 3.500 9s-.5 6-3.500 9c-3-3-3.500-6-3.500-9s.5-6 3.500-9z"/>"#
    Agent r#"<rect x="4.500" y="8" width="15" height="11" rx="3"/><path d="M12 8V4.500M9.500 12.500v2M14.500 12.500v2M2.500 12.500v3M21.500 12.500v3"/>"#
    Wrench r#"<path d="M14.500 6.500a4.500 4.500 0 0 1 5.500-1l-3 3 .5 2 2 .5 3-3a4.500 4.500 0 0 1-6.300 5.300L8.500 21 3 15.500l7.700-7.700"/>"#
    Check r#"<path d="M5 12.500l4.500 4.500L19 7.500"/>"#
    Cross r#"<path d="M6 6l12 12M18 6L6 18"/>"#
    Down r#"<path d="M7 10l5 5 5-5"/>"#
    Right r#"<path d="M10 7l5 5-5 5"/>"#
    Left r#"<path d="M14 7l-5 5 5 5"/>"#
    Copy r#"<rect x="8.500" y="8.500" width="12" height="12" rx="2.500"/><path d="M15.500 5.500v-.5a2 2 0 0 0-2-2H5.500a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2"/>"#
    Trash r#"<path d="M4 6.500h16M9 6.500V4.500A1.500 1.500 0 0 1 10.500 3h3A1.500 1.500 0 0 1 15 4.500v2M6 6.500l1 13A1.500 1.500 0 0 0 8.500 21h7a1.500 1.500 0 0 0 1.500-1.500l1-13M10 11v5.500M14 11v5.500"/>"#
    Undo r#"<path d="M8 4L3.500 8.500 8 13M4 8.500h10a6 6 0 0 1 0 12H9"/>"#
    Picture r#"<rect x="3" y="4.500" width="18" height="15" rx="2.500"/><circle cx="8.500" cy="10" r="1.500"/><path d="M4 18l5.500-5 3.500 3 3-2.500 4.500 4"/>"#
    Bulb r#"<path d="M9 17.500h6M10 21h4M8.500 14.500A6 6 0 1 1 15.500 14.500c-.6.6-.5 1.500-.5 3H9c0-1.500.1-2.400-.5-3z"/>"#
    Shield r#"<path d="M12 3l7.500 3v5.500c0 4.500-3 8-7.500 9.500-4.500-1.500-7.500-5-7.500-9.500V6z"/>"#
    Bolt r#"<path d="M13 3L5 13.500h6L10.500 21 19 10.500h-6z"/>"#
    Steps r#"<path d="M10 6h10M10 12h10M10 18h10M3.500 6l1.300 1.300L7 5M3.500 12l1.300 1.300L7 11M3.500 18l1.300 1.300L7 17"/>"#
    Key r#"<circle cx="8" cy="15.500" r="4.500"/><path d="M11.300 12.200L20 3.500M16.500 7l3 3"/>"#
    Person r#"<circle cx="12" cy="8" r="4"/><path d="M4.500 20.500c.5-4 3.500-6 7.500-6s7 2 7.500 6"/>"#
    Letter r#"<rect x="3" y="5" width="18" height="14" rx="2.500"/><path d="M4 7.500l8 6 8-6"/>"#
    Plug r#"<path d="M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0zM12 17v4"/>"#
    Side r#"<rect x="3" y="4.500" width="18" height="15" rx="2.500"/><path d="M9.500 4.500v15"/>"#
    Panel r#"<rect x="3" y="4.500" width="18" height="15" rx="2.500"/><path d="M14.500 4.500v15"/>"#
    Alert r#"<path d="M12 4L2.800 19.500h18.400zM12 10v4.500M12 17v.1"/>"#
    Out r#"<path d="M14 4h6v6M20 4l-9 9M18 14v4.500a1.500 1.500 0 0 1-1.500 1.500h-11A1.500 1.500 0 0 1 4 18.500v-11A1.500 1.500 0 0 1 5.500 6H10"/>"#
    Again r#"<path d="M20 5v5h-5M19.500 10A8 8 0 1 0 20 14"/>"#
    Chip r#"<rect x="6" y="6" width="12" height="12" rx="2"/><path d="M10 10h4v4h-4zM9.500 3v3M14.500 3v3M9.500 18v3M14.500 18v3M3 9.500h3M3 14.500h3M18 9.500h3M18 14.500h3"/>"#
    Gauge r#"<path d="M4.500 18a9 9 0 1 1 15 0M12 14l4-5"/>"#
    Spark r#"<path d="M12 3c.8 5.500 3.500 8.200 9 9-5.500.8-8.200 3.500-9 9-.8-5.500-3.500-8.200-9-9 5.500-.8 8.200-3.500 9-9z"/>"#
    Clock r#"<circle cx="12" cy="12" r="8.500"/><path d="M12 7v5l3.500 2"/>"#
    Pause r#"<path d="M9 6v12M15 6v12"/>"#
    Play r#"<path d="M8 5.500v13l10.500-6.500z"/>"#
    Branch r#"<circle cx="7" cy="5.500" r="2.300"/><circle cx="7" cy="18.500" r="2.300"/><circle cx="17" cy="8.500" r="2.300"/><path d="M7 7.800v8.400M17 10.800c0 3.500-4 3-7.500 5.500"/>"#
    Dots r##"<circle cx="5.500" cy="12" r="1" fill="#000"/><circle cx="12" cy="12" r="1" fill="#000"/><circle cx="18.500" cy="12" r="1" fill="#000"/>"##
    Pin r#"<path d="M9 3.500h6M10 3.500v6l-3 4h10l-3-4v-6M12 13.500V21"/>"#
    Chart r#"<path d="M5 20V11M12 20V4M19 20v-6"/>"#
    Squeeze r#"<path d="M4 12h16M12 3v5.500M9 6l3 3 3-3M12 21v-5.500M9 18l3-3 3 3"/>"#
}

/// The icon in the colour of the text around it.
pub fn icon(i: Icon, size: u16) -> widget::Icon {
    cosmic_icon::icon(cosmic_icon::from_svg_bytes(i.svg().as_bytes()).symbolic(true)).size(size)
}

pub fn colored(i: Icon, size: u16, color: impl Fn(&cosmic::Theme) -> Color + 'static) -> widget::Icon {
    icon(i, size).class(theme::Svg::Custom(Rc::new(move |t| widget::svg::Style { color: Some(color(t)) })))
}

/// The app's mark: a strap and its buckle, with a prompt for a tongue.
pub const MARK: &[u8] = include_bytes!("../data/io.github.felixarvid2.Loriner.svg");

pub fn mark(size: u16) -> widget::Icon {
    cosmic_icon::icon(cosmic_icon::from_svg_bytes(MARK)).size(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_picture_is_whole() {
        for i in Icon::ALL {
            let s = i.svg();
            assert_eq!(s.matches('<').count(), s.matches('>').count(), "{i:?}");
            assert!(s.ends_with("</svg>") && s.matches('"').count() % 2 == 0, "{i:?}");
        }
    }
}
