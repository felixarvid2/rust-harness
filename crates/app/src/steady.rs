//! Around the whole page, to keep the window from going round and round while
//! it waits for the cursor to blink.
//!
//! Who asks to be drawn again at some time is to be drawn at that time. When
//! another later time is asked for before it has come, as by a text field for
//! every letter, iced forgets about the first but still wakes up for it, and
//! from then on it does not sleep at all until the later one. That was most
//! of what it cost to write in Loriner. So here a time that has been asked
//! for stands until it has been.

use std::time::Instant;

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
        window::{self, RedrawRequest},
    },
};

use crate::app::Message;

type Renderer = cosmic::Renderer;

pub fn steady<'a>(page: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    Element::new(Steady(page.into()))
}

struct Steady<'a>(Element<'a, Message>);

#[derive(Default)]
struct State {
    /// The time that iced wakes up at.
    due: Option<Instant>,
    /// Something has happened since the last picture.
    news: bool,
}

impl State {
    /// What to ask iced for, when this is what is wanted.
    fn ask(&mut self, wanted: RedrawRequest, now: Instant) -> RedrawRequest {
        let RedrawRequest::At(at) = wanted else { return wanted };
        match self.due {
            Some(due) if due > now => {
                self.due = Some(due.min(at));
                RedrawRequest::At(due.min(at))
            }
            // It came while something else was seen to, and iced may not know.
            // A picture at once makes it forget all times.
            Some(_) if self.news => {
                self.due = None;
                RedrawRequest::NextFrame
            }
            _ => {
                self.due = Some(at);
                wanted
            }
        }
    }
}

impl Widget<Message, Theme, Renderer> for Steady<'_> {
    fn size(&self) -> Size<Length> {
        self.0.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.0.as_widget().size_hint()
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(self.0.as_widget())]
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.children[0].diff(self.0.as_widget_mut());
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &Limits) -> Node {
        self.0.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn draw(&self, tree: &Tree, r: &mut Renderer, t: &Theme, style: &renderer::Style, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle) {
        self.0.as_widget().draw(&tree.children[0], r, t, style, layout, cursor, viewport);
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.0.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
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
        self.0.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
        let state = tree.state.downcast_mut::<State>();
        let picture = matches!(event, Event::Window(window::Event::RedrawRequested(_)));
        state.news |= !picture;
        let ask = state.ask(shell.redraw_request(), Instant::now());
        Shell::replace_redraw_request(shell, ask);
        state.news &= !picture;
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        self.0.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.0.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }

    fn drag_destinations(&self, tree: &Tree, layout: Layout<'_>, renderer: &Renderer, to: &mut DndDestinationRectangles) {
        self.0.as_widget().drag_destinations(&tree.children[0], layout, renderer, to);
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_time_stands_until_it_has_been() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let ask = |s: &mut State, wanted, now| s.ask(RedrawRequest::At(at(wanted)), at(now));
        let mut s = State::default();
        assert_eq!(ask(&mut s, 500, 0), RedrawRequest::At(at(500)));
        // Another letter does not put it off, but something can be sooner.
        assert_eq!(ask(&mut s, 540, 40), RedrawRequest::At(at(500)));
        assert_eq!(ask(&mut s, 300, 80), RedrawRequest::At(at(300)));
        // It has been, and nothing else has happened.
        assert_eq!(ask(&mut s, 800, 301), RedrawRequest::At(at(800)));
        // It has been, but iced had its hands full.
        s.news = true;
        assert_eq!(ask(&mut s, 1300, 802), RedrawRequest::NextFrame);
        assert_eq!(ask(&mut s, 1310, 810), RedrawRequest::At(at(1310)));
        assert_eq!(s.ask(RedrawRequest::Wait, at(2000)), RedrawRequest::Wait);
    }
}
