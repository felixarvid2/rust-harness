//! The window is drawn by our own copy of iced's renderer (vendor/), which cuts
//! everything to the part of the window that has changed. What is drawn piece
//! by piece has to be the same as what is drawn at once.

use iced_tiny_skia::{
    Renderer,
    clip::Clip,
    core::{
        Background, Border, Color, Font, Pixels, Point, Rectangle, Renderer as _, Size, alignment,
        renderer::Quad,
        text::{Alignment, LineHeight, Renderer as _, Shaping, Text, Wrapping},
    },
    graphics::Viewport,
};

const WIDTH: u32 = 400;
const HEIGHT: u32 = 300;

/// The same numbers every time.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * ((self.next() % 10_007) as f32 / 10_007.0)
    }

    fn coin(&mut self) -> bool {
        self.next().is_multiple_of(2)
    }

    fn rectangle(&mut self) -> Rectangle {
        let r = Rectangle {
            x: self.between(-30.0, 380.0),
            y: self.between(-30.0, 280.0),
            width: self.between(1.0, 300.0),
            height: self.between(1.0, 200.0),
        };
        if self.coin() { r } else { r.round() }
    }

    fn color(&mut self) -> Color {
        Color::from_rgba(
            self.between(0.0, 1.0),
            self.between(0.0, 1.0),
            self.between(0.0, 1.0),
            if self.coin() { 1.0 } else { self.between(0.0, 1.0) },
        )
    }
}

trait Round {
    fn round(self) -> Self;
}

impl Round for Rectangle {
    fn round(self) -> Self {
        Rectangle { x: self.x.round(), y: self.y.round(), width: self.width.round().max(1.0), height: self.height.round().max(1.0) }
    }
}

fn scene(seed: u64) -> Renderer {
    let mut d = Dice(seed * 7919 + 1);
    let mut r = Renderer::new(Font::DEFAULT, Pixels(14.0));
    let all = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    r.reset(all);
    for _ in 0..5 {
        let layer = d.rectangle();
        r.start_layer(layer);
        for _ in 0..4 {
            let radius = match d.next() % 4 {
                0 => 0.0,
                1 => d.between(0.0, 8.0),
                2 => d.between(8.0, 30.0),
                _ => 200.0,
            };
            let width = if d.coin() { 0.0 } else { d.between(0.5, 3.0) };
            let quad = Quad { bounds: d.rectangle(), border: Border { color: d.color(), width, radius: radius.into() }, ..Quad::default() };
            let color = d.color();
            r.fill_quad(quad, Background::Color(color));
        }
        let text = Text {
            content: "Hej på dig, 0123 fjäll\nrad två är här\nrad tre".into(),
            bounds: Size::new(300.0, 200.0),
            size: Pixels(d.between(9.0, 28.0)),
            line_height: LineHeight::default(),
            font: Font::DEFAULT,
            align_x: Alignment::Left,
            align_y: alignment::Vertical::Top,
            shaping: Shaping::Advanced,
            wrapping: Wrapping::Word,
            ellipsize: Default::default(),
        };
        let at = Point::new(d.between(-20.0, 300.0), d.between(-20.0, 250.0));
        let color = d.color();
        r.fill_text(text, at, color, all);
        r.end_layer();
    }
    r
}

fn draw(r: &mut Renderer, picture: &mut [u8], parts: &[Rectangle]) {
    let view = Viewport::with_physical_size(Size::new(WIDTH, HEIGHT), 1.0);
    let mut pixels = tiny_skia::PixmapMut::from_bytes(picture, WIDTH, HEIGHT).unwrap();
    r.draw(&mut pixels, &mut Clip::new(WIDTH, HEIGHT), &view, parts, Color::from_rgb(0.1, 0.1, 0.12));
}

#[test]
fn piece_by_piece_is_the_same_as_at_once() {
    let whole = [Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32))];
    let bytes = (WIDTH * HEIGHT * 4) as usize;
    let mut drawn = 0;
    for seed in 1..=150 {
        let mut r = scene(seed);
        let mut at_once = vec![0; bytes];
        draw(&mut r, &mut at_once, &whole);
        drawn += usize::from(at_once.chunks(4).any(|p| p != &at_once[..4]));

        // First all of it, and then some parts again on top.
        let mut d = Dice(seed);
        let parts: Vec<Rectangle> = (0..6).filter_map(|_| d.rectangle().round().intersection(&whole[0])).collect();
        let mut again = at_once.clone();
        draw(&mut r, &mut again, &parts);

        // The edge of a shape that is cut may be rounded a little differently.
        let far = at_once.iter().zip(&again).filter(|(a, b)| a.abs_diff(**b) > 40).count();
        assert_eq!(far, 0, "scene {seed}");
        let near = at_once.iter().zip(&again).filter(|(a, b)| a.abs_diff(**b) > 3).count();
        assert!(near < bytes / 500, "scene {seed}: {near}");
    }
    // By chance there may be nothing in one or two of them.
    assert!(drawn > 140, "{drawn}");
}
