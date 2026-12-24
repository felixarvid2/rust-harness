//! A part of the page that is made and measured again only when what it shows
//! has changed. Everything else on the screen is made anew for every letter
//! that is written, which is too much work for a long conversation.

use std::{
    any::Any,
    cell::RefCell,
    hash::{DefaultHasher, Hash, Hasher},
    rc::Rc,
};

use cosmic::{
    Element, Theme,
    iced::{
        Event, Length, Rectangle, Size, Vector,
        core::{
            Layout, Shell, Widget,
            clipboard::{Clipboard, DndDestinationRectangles},
            layout::{Limits, Node},
            mouse, overlay, renderer,
            widget::{Operation, Tree, tree},
        },
    },
};

use loriner_core::words::swedish;

use crate::{
    app::Message,
    style::{El, accent, bad, good, ink, page},
};

type Renderer = cosmic::Renderer;
/// With what it is made of, if it has borrowed that. It goes first.
type Made = (Element<'static, Message>, Option<Rc<dyn Any>>);

/// `key` says what it looks like: with the same one as last time, what was
/// made then is used again.
pub fn kept<'a>(key: impl Hash, make: impl FnOnce() -> Element<'static, Message> + 'a) -> El<'a> {
    keeping(key, move || (make(), None))
}

pub fn keeping<'a>(key: impl Hash, make: impl FnOnce() -> Made + 'a) -> El<'a> {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    Element::new(Kept { key: h.finish(), make: Some(Box::new(make)), made: None, shelf: None })
}

/// What decides how everything looks and is not asked for when it is drawn, for
/// the key of what is `kept`.
pub fn looks() -> u64 {
    let t = cosmic::theme::active();
    let mut h = std::hash::DefaultHasher::new();
    for c in [ink(&t), accent(&t), good(&t), bad(&t), page(&t)] {
        c.into_rgba8().hash(&mut h);
    }
    swedish().hash(&mut h);
    (cosmic::font::default(), cosmic::font::mono()).hash(&mut h);
    h.finish()
}

struct Kept<'a> {
    key: u64,
    make: Option<Box<dyn FnOnce() -> Made + 'a>>,
    made: Option<Made>,
    /// Where it is put when this widget goes, for the next one to find.
    shelf: Option<Rc<RefCell<Option<Made>>>>,
}

#[derive(Default)]
struct State {
    key: Option<u64>,
    shelf: Rc<RefCell<Option<Made>>>,
    measured: Option<(Limits, Node)>,
}

impl Drop for Kept<'_> {
    fn drop(&mut self) {
        if let Some(shelf) = &self.shelf {
            *shelf.borrow_mut() = self.made.take();
        }
    }
}

impl Kept<'_> {
    fn made(&self) -> &dyn Widget<Message, Theme, Renderer> {
        self.made.as_ref().expect("diff comes first").0.as_widget()
    }

    fn made_mut(&mut self) -> &mut dyn Widget<Message, Theme, Renderer> {
        self.made.as_mut().expect("diff comes first").0.as_widget_mut()
    }
}

impl Widget<Message, Theme, Renderer> for Kept<'_> {
    /// Asked for before it is known whether anything has to be made.
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Shrink)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn diff(&mut self, tree: &mut Tree) {
        let state = tree.state.downcast_mut::<State>();
        let old = state.shelf.borrow_mut().take().filter(|_| state.key == Some(self.key) && tree.children.len() == 1);
        self.shelf = Some(state.shelf.clone());
        if old.is_some() {
            self.made = old;
            return;
        }
        let Some(make) = self.make.take() else { return };
        let mut new = make();
        state.key = Some(self.key);
        state.measured = None;
        if tree.children.len() != 1 {
            tree.children = vec![Tree::new(new.0.as_widget())];
        }
        tree.children[0].diff(new.0.as_widget_mut());
        self.made = Some(new);
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &Limits) -> Node {
        let state = tree.state.downcast_mut::<State>();
        if let Some((l, n)) = &state.measured
            && l == limits
        {
            return n.clone();
        }
        let node = self.made_mut().layout(&mut tree.children[0], renderer, limits);
        state.measured = Some((*limits, node.clone()));
        node
    }

    fn draw(&self, tree: &Tree, r: &mut Renderer, t: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        self.made().draw(&tree.children[0], r, t, style, layout, cursor, viewport);
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.made_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        self.made_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        if shell.is_layout_invalid() {
            tree.state.downcast_mut::<State>().measured = None;
        }
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        self.made().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.made.as_mut()?.0.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }

    fn drag_destinations(&self, tree: &Tree, layout: Layout<'_>, renderer: &Renderer, to: &mut DndDestinationRectangles) {
        self.made().drag_destinations(&tree.children[0], layout, renderer, to);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;

    #[test]
    fn it_is_made_again_only_when_it_looks_different() {
        let times = Cell::new(0);
        let make = |key: &str| {
            kept(key, || {
                times.set(times.get() + 1);
                cosmic::widget::text("x").into()
            })
        };
        let mut tree = Tree::empty();
        for (key, so_far) in [("a", 1), ("a", 1), ("b", 2), ("a", 3), ("a", 3)] {
            let mut e = make(key);
            tree.diff(e.as_widget_mut());
            assert_eq!(times.get(), so_far, "{key}");
        }
    }
}
