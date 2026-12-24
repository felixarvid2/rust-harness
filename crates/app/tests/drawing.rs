//! The window is drawn by our own copy of iced's renderer (vendor/), which cuts
//! everything to the part of the window that has changed. What is drawn piece
//! by piece has to be the same as what is drawn at once.

use iced_tiny_skia::{
    Layer, Renderer,
    clip::Clip,
    damage,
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
    scene_with(seed, 0)
}

/// `changes` has a bit for each thing that is to be another colour, and one
/// for each that is not there.
fn scene_with(seed: u64, changes: u64) -> Renderer {
    let mut d = Dice(seed * 7919 + 1);
    let mut thing = 0;
    let mut change = || {
        thing += 1;
        (changes >> (thing % 32) & 1 == 1, changes >> (32 + thing % 32) & 1 == 1)
    };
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
            let (other, gone) = change();
            if !gone {
                r.fill_quad(quad, Background::Color(if other { Color::from_rgb(0.2, 0.7, 0.3) } else { color }));
            }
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
        let (other, gone) = change();
        if !gone {
            r.fill_text(text, at, if other { Color::WHITE } else { color }, all);
        }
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

/// What is under something large is not drawn at all, but in pieces as small as
/// these it always is.
#[test]
fn what_is_covered_is_not_missed() {
    let whole = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let bytes = (WIDTH * HEIGHT * 4) as usize;
    let tiles: Vec<Rectangle> = (0..12).map(|i| Rectangle::new(Point::new((i % 4 * 100) as f32, (i / 4 * 100) as f32), Size::new(100.0, 100.0))).collect();
    for seed in 1..=150 {
        let mut d = Dice(seed + 4000);
        let mut r = scene(seed);
        // Cards on top of it, with more on them and beside them.
        for _ in 0..3 {
            let card = Rectangle { x: d.between(-10.0, 60.0), y: d.between(-10.0, 60.0), width: d.between(250.0, 400.0), height: d.between(180.0, 300.0) };
            let layer = Rectangle { x: d.between(-10.0, 40.0), y: d.between(-10.0, 40.0), width: 380.0, height: 280.0 };
            r.start_layer(if d.coin() { whole } else { layer });
            for bounds in [d.rectangle(), if d.coin() { card } else { card.round() }, d.rectangle()] {
                let border = Border { color: d.color(), width: d.between(0.0, 3.0), radius: d.between(0.0, 25.0).into() };
                let color = d.color();
                r.fill_quad(Quad { bounds, border, ..Quad::default() }, Background::Color(color));
            }
            r.end_layer();
        }
        let (mut at_once, mut in_tiles) = (vec![0; bytes], vec![0; bytes]);
        draw(&mut r, &mut at_once, &[whole]);
        draw(&mut r, &mut in_tiles, &tiles);
        let far = at_once.iter().zip(&in_tiles).filter(|(a, b)| a.abs_diff(**b) > 3).count();
        assert!(far < 20, "scene {seed}: {far}");
    }
}

#[test]
fn only_what_has_changed_is_drawn() {
    let whole = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    let bytes = (WIDTH * HEIGHT * 4) as usize;
    let mut less = 0;
    for seed in 1..=150 {
        let mut d = Dice(seed + 77);
        // A few of them.
        let changes = d.next() & d.next() & d.next() & d.next();
        let (mut old, mut new) = (scene(seed), scene_with(seed, changes));
        let (mut picture, mut wanted) = (vec![0; bytes], vec![0; bytes]);
        draw(&mut old, &mut picture, &[whole]);
        draw(&mut new, &mut wanted, &[whole]);
        let parts = iced_tiny_skia::graphics::damage::diff(old.layers(), new.layers(), |l| vec![l.bounds], Layer::damage);
        let parts = damage::group(parts, whole);
        for (i, a) in parts.iter().enumerate() {
            assert!(parts[i + 1..].iter().all(|b| !a.intersects(b)), "scene {seed}: drawn twice");
        }
        less += usize::from(parts.iter().map(Rectangle::area).sum::<f32>() < whole.area() / 2.0);
        draw(&mut new, &mut picture, &parts);
        let far = picture.iter().zip(&wanted).filter(|(a, b)| a.abs_diff(**b) > 40).count();
        assert_eq!(far, 0, "scene {seed}");
    }
    assert!(less > 30, "{less}");
}

#[test]
fn what_comes_after_something_new_is_the_same() {
    let at = |x: f32| Rectangle::new(Point::new(x, 0.0), Size::new(10.0, 10.0));
    let differ = |a: &[f32], b: &[f32]| damage::list(a, b, |x| vec![at(*x)], |a, b| a == b);
    assert_eq!(differ(&[1.0, 2.0, 3.0], &[1.0, 2.0, 3.0]), []);
    assert_eq!(differ(&[1.0, 2.0, 3.0], &[1.0, 9.0, 2.0, 3.0]), [at(9.0)]);
    assert_eq!(differ(&[1.0, 9.0, 2.0], &[1.0, 2.0]), [at(9.0)]);
    assert_eq!(differ(&[1.0, 2.0], &[1.0, 5.0]), [at(2.0), at(5.0)]);
    assert_eq!(differ(&[1.0, 2.0, 3.0, 4.0], &[5.0, 2.0, 3.0, 6.0]), [at(1.0), at(5.0), at(4.0), at(6.0)]);
}
