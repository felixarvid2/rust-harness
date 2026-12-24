//! Rectangles with round corners, borders and one colour, which is nearly all
//! that a window is made of. (Not in iced: see README.md.)
//!
//! How much of each pixel is covered is worked out from its distance to the
//! edge, as a graphics card would, and only for the pixels at the edges. What
//! is between them is one colour all the way, and nothing outside what is to
//! be drawn on is looked at.
use crate::clip::Pixels;
use crate::core::{Color, Rectangle};

/// A colour as it is in the picture: blue, green, red and alpha, with the
/// alpha multiplied in already.
type Premultiplied = [f32; 4];

pub struct Shape {
    pub bounds: Rectangle,
    /// From the top left, with the sun.
    pub radius: [f32; 4],
}

impl Shape {
    /// The same with this much taken off all around.
    pub fn inside(&self, by: f32) -> Self {
        let b = self.bounds;

        Self {
            bounds: Rectangle {
                x: b.x + by,
                y: b.y + by,
                width: b.width - 2.0 * by,
                height: b.height - 2.0 * by,
            },
            radius: self.radius.map(|r| (r - by).max(0.0)),
        }
    }

    fn is_empty(&self) -> bool {
        self.bounds.width <= 0.0 || self.bounds.height <= 0.0
    }

    fn row(&self, y: i32) -> Row {
        let b = self.bounds;
        let (top, bottom) = (b.y, b.y + b.height);
        let (left, right) = (b.x, b.x + b.width);
        let middle = y as f32 + 0.5;
        let round = |at_top: f32, at_bottom: f32| {
            if middle < top + at_top {
                (at_top, top + at_top - middle)
            } else if middle > bottom - at_bottom {
                (at_bottom, middle - (bottom - at_bottom))
            } else {
                (0.0, 0.0)
            }
        };
        let [top_left, top_right, bottom_right, bottom_left] = self.radius;

        Row {
            covered: overlap(y as f32, top, bottom),
            left,
            right,
            round_left: round(top_left, bottom_left),
            round_right: round(top_right, bottom_right),
        }
    }
}

/// How much of the pixel from here to the next is between the two.
fn overlap(at: f32, from: f32, to: f32) -> f32 {
    ((at + 1.0).min(to) - at.max(from)).clamp(0.0, 1.0)
}

/// One row of pixels through a shape.
struct Row {
    covered: f32,
    left: f32,
    right: f32,
    /// The radius of the corner that the row goes through, and how far from
    /// the middle of its circle it does so.
    round_left: (f32, f32),
    round_right: (f32, f32),
}

impl Row {
    /// How much of a pixel in the row is inside.
    fn at(&self, x: i32) -> f32 {
        let middle = x as f32 + 0.5;
        let corner = |(radius, down): (f32, f32), across: f32| {
            (radius + 0.5 - (across * across + down * down).sqrt())
                .clamp(0.0, 1.0)
        };
        let (l, r) = (self.round_left, self.round_right);

        if l.0 > 0.0 && middle < self.left + l.0 {
            corner(l, self.left + l.0 - middle)
        } else if r.0 > 0.0 && middle > self.right - r.0 {
            corner(r, middle - (self.right - r.0))
        } else {
            self.covered * overlap(x as f32, self.left, self.right)
        }
    }

    /// The pixels that are covered as much as each other, from here up to there.
    fn even(&self) -> (i32, i32) {
        (
            (self.left + self.round_left.0).ceil() as i32,
            (self.right - self.round_right.0).floor() as i32,
        )
    }
}

/// Fill a shape, or only what is inside one and outside the other.
pub fn fill(
    shape: &Shape,
    without: Option<&Shape>,
    color: Color,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    seen: Pixels,
) {
    if shape.is_empty() || color.a <= 0.0 {
        return;
    }

    let without = without.filter(|s| !s.is_empty());
    let b = shape.bounds;
    let seen = Pixels {
        left: seen.left.max(b.x.floor() as i32),
        top: seen.top.max(b.y.floor() as i32),
        right: seen.right.min((b.x + b.width).ceil() as i32),
        bottom: seen.bottom.min((b.y + b.height).ceil() as i32),
    }
    .within(pixels.width(), pixels.height());

    if seen.is_empty() {
        return;
    }

    let stride = pixels.width() as usize * 4;
    let a = color.a;
    let color = [color.b * a, color.g * a, color.r * a, a].map(|c| c * 255.0);

    for y in seen.top..seen.bottom {
        let row = shape.row(y);
        let hole = without.map(|s| s.row(y));
        let start = y as usize * stride;
        let line = &mut pixels.data_mut()[start..start + stride];
        let mut span = |from: i32, to: i32, cover: f32| {
            let (from, to) = (from.max(seen.left), to.min(seen.right));

            if from < to && cover > 0.0 {
                blend(&mut line[from as usize * 4..to as usize * 4], color, cover);
            }
        };
        let cover = |x: i32| {
            row.at(x) - hole.as_ref().map_or(0.0, |h| h.at(x))
        };
        // The border has an even part of its own above and below the hole.
        let (mut from, mut to) = row.even();

        if let Some(h) = &hole {
            let (l, r) = h.even();
            from = from.max(l);
            to = to.min(r);
        }

        if from >= to {
            (seen.left..seen.right).for_each(|x| span(x, x + 1, cover(x)));
            continue;
        }

        (seen.left..from.min(seen.right)).for_each(|x| span(x, x + 1, cover(x)));
        span(from, to, cover(from));
        (to.max(seen.left)..seen.right).for_each(|x| span(x, x + 1, cover(x)));
    }
}

/// Lay a colour over a row of pixels.
fn blend(line: &mut [u8], color: Premultiplied, cover: f32) {
    let over = color.map(|c| (c * cover + 0.5) as u8);

    if over[3] == 255 {
        line.as_chunks_mut::<4>().0.fill(over);
        return;
    }

    // Four pixels at a time, which the compiler makes one instruction of.
    let through = u16::from(255 - over[3]);
    let four: [u8; 16] = std::array::from_fn(|i| over[i % 4]);
    let lay = |under: &mut u8, over: u8| {
        let v = u16::from(*under) * through + 128;
        *under = over.saturating_add(((v + (v >> 8)) >> 8) as u8);
    };
    let (blocks, rest) = line.as_chunks_mut::<16>();

    for block in blocks {
        for i in 0..16 {
            lay(&mut block[i], four[i]);
        }
    }

    for (under, over) in rest.iter_mut().zip(four) {
        lay(under, over);
    }
}

/// Make pixels this colour, whatever was there.
pub fn clear(color: Color, pixels: &mut tiny_skia::PixmapMut<'_>, seen: Pixels) {
    let seen = seen.within(pixels.width(), pixels.height());
    let a = color.a;
    let color = [color.b * a, color.g * a, color.r * a, a].map(|c| (c * 255.0 + 0.5) as u8);
    let stride = pixels.width() as usize * 4;

    if seen.is_empty() {
        return;
    }

    for row in pixels.data_mut().chunks_exact_mut(stride).take(seen.bottom as usize).skip(seen.top as usize) {
        row[seen.left as usize * 4..seen.right as usize * 4].as_chunks_mut::<4>().0.fill(color);
    }
}
