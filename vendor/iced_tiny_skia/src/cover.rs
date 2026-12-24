//! What is not seen, since something that is drawn later covers it.
//! (Not in iced: see README.md.)
//!
//! A window is a background with a page on it with cards on that, and when a
//! page is scrolled all of it is drawn anew. Then nearly every pixel would be
//! painted three times over. Here the largest rectangle that covers all that
//! is under it is looked for first, and what comes before it is drawn only
//! around it.
use crate::Layer;
use crate::clip::Pixels;
use crate::core::renderer::Quad;
use crate::core::{Background, Rectangle};

/// A place in the order of drawing: a layer, and a rectangle in it. The
/// rectangles of a layer come first in it.
pub type Place = (usize, usize);

/// In fewer pixels than this there is nothing to gain.
const SMALL: i64 = 20_000;

/// The rectangle that covers most of a region, if that is half of it or more,
/// and what it covers.
pub fn find(
    layers: &[Layer],
    until: Place,
    scale: f32,
    region: Pixels,
) -> Option<(Place, Pixels)> {
    let mut most = (area(region) / 2).max(SMALL);
    let mut best = None;

    for (i, layer) in layers.iter().enumerate().take(until.0 + 1) {
        let end = if i == until.0 { until.1 } else { layer.quads.len() };
        let seen = overlap(region, within(layer.bounds * scale));

        if end == 0 || area(seen) < most {
            continue;
        }

        for (j, (quad, background)) in layer.quads[..end].iter().enumerate() {
            if !matches!(background, Background::Color(c) if c.a >= 1.0) {
                continue;
            }

            for solid in solid(quad, scale) {
                let covered = overlap(seen, solid);

                if area(covered) >= most {
                    most = area(covered);
                    best = Some(((i, j), covered));
                }
            }
        }
    }

    best
}

/// The parts of a region that are around a part of it.
pub fn around(region: Pixels, hole: Pixels) -> impl Iterator<Item = Pixels> {
    let (r, h) = (region, hole);

    [
        Pixels { bottom: h.top, ..r },
        Pixels { top: h.bottom, ..r },
        Pixels { top: h.top, bottom: h.bottom, right: h.left, ..r },
        Pixels { top: h.top, bottom: h.bottom, left: h.right, ..r },
    ]
    .into_iter()
    .filter(|p| !p.is_empty())
}

/// Where a rectangle is its own colour and nothing else: between its round
/// corners, from side to side and from top to bottom.
fn solid(quad: &Quad, scale: f32) -> [Pixels; 2] {
    let b = quad.bounds * scale;
    let border = (quad.border.width * scale).max(0.0);
    let round = <[f32; 4]>::from(quad.border.radius)
        .into_iter()
        .fold(0.0, f32::max)
        .min(quad.bounds.width.min(quad.bounds.height) / 2.0)
        * scale;
    let inset = |x: f32, y: f32| {
        within(Rectangle {
            x: b.x + x,
            y: b.y + y,
            width: b.width - 2.0 * x,
            height: b.height - 2.0 * y,
        })
    };
    let corner = border.max(round);

    [inset(corner, border), inset(border, corner)]
}

/// The pixels that are inside, all of each.
fn within(r: Rectangle) -> Pixels {
    Pixels {
        left: r.x.ceil() as i32,
        top: r.y.ceil() as i32,
        right: (r.x + r.width).floor() as i32,
        bottom: (r.y + r.height).floor() as i32,
    }
}

fn overlap(a: Pixels, b: Pixels) -> Pixels {
    Pixels {
        left: a.left.max(b.left),
        top: a.top.max(b.top),
        right: a.right.min(b.right),
        bottom: a.bottom.min(b.bottom),
    }
}

fn area(p: Pixels) -> i64 {
    if p.is_empty() {
        0
    } else {
        i64::from(p.right - p.left) * i64::from(p.bottom - p.top)
    }
}
