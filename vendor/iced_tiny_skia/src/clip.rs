//! What may be drawn on. (Not in iced: see README.md.)
//!
//! Drawing through a mask is slow, since everything is worked out for the whole
//! shape and then thrown away outside the mask. A shape is therefore cut to
//! the size of the hole before it is drawn, and the mask is made only for what
//! cannot be cut.
use crate::core::Rectangle;

pub struct Clip {
    mask: tiny_skia::Mask,
    /// What the mask lets through now.
    made: Option<Pixels>,
}

/// The pixels from here up to there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pixels {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

impl Pixels {
    /// Those whose middle is inside, as when a shape is drawn without
    /// smoothing.
    pub fn of(r: Rectangle) -> Self {
        let edge = |v: f32| (v + 0.5).floor() as i32;

        Self {
            left: edge(r.x),
            top: edge(r.y),
            right: edge(r.x + r.width),
            bottom: edge(r.y + r.height),
        }
    }

    pub fn within(self, width: u32, height: u32) -> Self {
        Self {
            left: self.left.clamp(0, width as i32),
            top: self.top.clamp(0, height as i32),
            right: self.right.clamp(0, width as i32),
            bottom: self.bottom.clamp(0, height as i32),
        }
    }

    pub fn is_empty(self) -> bool {
        self.left >= self.right || self.top >= self.bottom
    }

    pub fn rectangle(self) -> Rectangle {
        Rectangle {
            x: self.left as f32,
            y: self.top as f32,
            width: (self.right - self.left).max(0) as f32,
            height: (self.bottom - self.top).max(0) as f32,
        }
    }
}

impl Clip {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            mask: tiny_skia::Mask::new(width.max(1), height.max(1))
                .expect("Create clip mask"),
            made: None,
        }
    }

    /// A mask with a hole in it.
    pub fn mask(&mut self, bounds: Rectangle) -> &tiny_skia::Mask {
        let wanted =
            Pixels::of(bounds).within(self.mask.width(), self.mask.height());

        if self.made != Some(wanted) {
            if let Some(old) = self.made {
                self.fill(old, 0);
            }

            self.fill(wanted, 255);
            self.made = Some(wanted);
        }

        &self.mask
    }

    fn fill(&mut self, p: Pixels, value: u8) {
        if p.is_empty() {
            return;
        }

        let width = self.mask.width() as usize;

        for row in self
            .mask
            .data_mut()
            .chunks_exact_mut(width)
            .take(p.bottom as usize)
            .skip(p.top as usize)
        {
            row[p.left as usize..p.right as usize].fill(value);
        }
    }
}
