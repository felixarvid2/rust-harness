use crate::clip::Pixels as PixelBounds;
use crate::core::alignment;
use crate::core::text::{Alignment, Shaping};
use crate::core::{Color, Font, Pixels, Point, Rectangle, Transformation};
use crate::graphics::text::cache::{self, Cache};
use crate::graphics::text::editor;
use crate::graphics::text::font_system;
use crate::graphics::text::paragraph;

use rustc_hash::FxHashMap;
use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::hash_map;

#[derive(Debug)]
pub struct Pipeline {
    glyph_cache: GlyphCache,
    cache: RefCell<Cache>,
}

impl Pipeline {
    pub fn new() -> Self {
        Pipeline {
            glyph_cache: GlyphCache::new(),
            cache: RefCell::new(Cache::new()),
        }
    }

    // TODO: Shared engine
    #[allow(dead_code)]
    pub fn load_font(&mut self, bytes: Cow<'static, [u8]>) {
        font_system()
            .write()
            .expect("Write font system")
            .load_font(bytes);

        self.cache = RefCell::new(Cache::new());
    }

    pub fn draw_paragraph(
        &mut self,
        paragraph: &paragraph::Weak,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let Some(paragraph) = paragraph.upgrade() else {
            return;
        };

        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            paragraph.buffer(),
            position,
            color,
            pixels,
            clip_bounds,
            transformation,
        );
    }

    pub fn draw_editor(
        &mut self,
        editor: &editor::Weak,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let Some(editor) = editor.upgrade() else {
            return;
        };

        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            editor.buffer(),
            position,
            color,
            pixels,
            clip_bounds,
            transformation,
        );
    }

    pub fn draw_cached(
        &mut self,
        content: &str,
        bounds: Rectangle,
        color: Color,
        size: Pixels,
        line_height: Pixels,
        font: Font,
        align_x: Alignment,
        align_y: alignment::Vertical,
        shaping: Shaping,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let line_height = f32::from(line_height);

        let mut font_system = font_system().write().expect("Write font system");
        let font_system = font_system.raw();

        let key = cache::Key {
            bounds: bounds.size(),
            content,
            font,
            size: size.into(),
            line_height,
            shaping,
            align_x,
        };

        let (_, entry) = self.cache.get_mut().allocate(font_system, key);

        let width = entry.min_bounds.width;
        let height = entry.min_bounds.height;

        let x = match align_x {
            Alignment::Default | Alignment::Left | Alignment::Justified => {
                bounds.x
            }
            Alignment::Center => bounds.x - width / 2.0,
            Alignment::Right => bounds.x - width,
        };

        let y = match align_y {
            alignment::Vertical::Top => bounds.y,
            alignment::Vertical::Center => bounds.y - height / 2.0,
            alignment::Vertical::Bottom => bounds.y - height,
        };

        draw(
            font_system,
            &mut self.glyph_cache,
            &entry.buffer,
            Point::new(x, y),
            color,
            pixels,
            clip_bounds,
            transformation,
        );
    }

    pub fn draw_raw(
        &mut self,
        buffer: &cosmic_text::Buffer,
        position: Point,
        color: Color,
        pixels: &mut tiny_skia::PixmapMut<'_>,
        clip_bounds: Rectangle,
        transformation: Transformation,
    ) {
        let mut font_system = font_system().write().expect("Write font system");

        draw(
            font_system.raw(),
            &mut self.glyph_cache,
            buffer,
            position,
            color,
            pixels,
            clip_bounds,
            transformation,
        );
    }

    pub fn trim_cache(&mut self) {
        self.cache.get_mut().trim();
        self.glyph_cache.trim();
    }
}

fn draw(
    font_system: &mut cosmic_text::FontSystem,
    glyph_cache: &mut GlyphCache,
    buffer: &cosmic_text::Buffer,
    position: Point,
    color: Color,
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip_bounds: Rectangle,
    transformation: Transformation,
) {
    let position = position * transformation;
    let scale = transformation.scale_factor();
    let clip = PixelBounds::of(clip_bounds).within(pixels.width(), pixels.height());

    if clip.is_empty() {
        return;
    }

    for run in buffer.layout_runs() {
        // A letter can reach outside its line, but not by a whole line.
        let top = position.y + (run.line_top - run.line_height) * scale;
        let bottom = position.y + (run.line_top + 2.0 * run.line_height) * scale;

        if bottom < clip.top as f32 {
            continue;
        }

        if top > clip.bottom as f32 {
            break;
        }

        for glyph in run.glyphs {
            let physical_glyph =
                glyph.physical((position.x, position.y), scale);

            if let Some((buffer, placement)) = glyph_cache.allocate(
                physical_glyph.cache_key,
                glyph.color_opt.map(from_color).unwrap_or(color),
                font_system,
            ) {
                let opacity = color.a
                    * glyph
                        .color_opt
                        .map(|c| c.a() as f32 / 255.0)
                        .unwrap_or(1.0);

                stamp(
                    pixels,
                    clip,
                    physical_glyph.x + placement.left,
                    physical_glyph.y - placement.top
                        + (run.line_y * scale).round() as i32,
                    buffer,
                    placement.width as usize,
                    (opacity * 255.0).round().clamp(0.0, 255.0) as u32,
                );
            }
        }
    }
}

/// Put a letter on the picture. The colours in both are multiplied with their
/// alpha already.
fn stamp(
    pixels: &mut tiny_skia::PixmapMut<'_>,
    clip: PixelBounds,
    x: i32,
    y: i32,
    letter: &[u32],
    width: usize,
    opacity: u32,
) {
    if width == 0 || opacity == 0 {
        return;
    }

    let from = (clip.left - x).max(0) as usize;
    let to = (clip.right - x).clamp(0, width as i32) as usize;

    if from >= to {
        return;
    }

    let stride = pixels.width() as usize;
    let picture: &mut [[u8; 4]] = bytemuck::cast_slice_mut(pixels.data_mut());

    for (row, line) in letter.chunks_exact(width).enumerate() {
        let y = y + row as i32;

        if y < clip.top || y >= clip.bottom {
            continue;
        }

        let start = y as usize * stride + (x + from as i32) as usize;

        for (under, over) in
            picture[start..start + to - from].iter_mut().zip(&line[from..to])
        {
            if *over == 0 {
                continue;
            }

            let over = if opacity == 255 {
                *over
            } else {
                part_of(*over, opacity)
            };
            let through = 255 - u32::from(bytemuck::cast::<u32, [u8; 4]>(over)[3]);

            *under = bytemuck::cast(if through == 0 {
                over
            } else {
                over + part_of(bytemuck::cast(*under), through)
            });
        }
    }
}

/// So many 255ths of all four numbers in a pixel, two at a time.
fn part_of(pixel: u32, n: u32) -> u32 {
    const TWO: u32 = 0x00ff_00ff;

    let part = |two: u32| {
        let v = two * n + 0x0080_0080;
        ((v + ((v >> 8) & TWO)) >> 8) & TWO
    };

    part(pixel & TWO) | (part((pixel >> 8) & TWO) << 8)
}

fn from_color(color: cosmic_text::Color) -> Color {
    let [r, g, b, a] = color.as_rgba();

    Color::from_rgba8(r, g, b, a as f32 / 255.0)
}

#[derive(Debug)]
struct Glyph {
    pixels: Vec<u32>,
    placement: cosmic_text::Placement,
    /// When it was drawn last.
    used: u32,
}

#[derive(Debug)]
struct GlyphCache {
    /// Kept, since it remembers what it has worked out about each font.
    swash: cosmic_text::SwashCache,
    entries: FxHashMap<
        (cosmic_text::CacheKey, [u8; 3]),
        Glyph,
    >,
    trim_count: usize,
    /// Goes up with every trim.
    now: u32,
}

impl GlyphCache {
    const TRIM_INTERVAL: usize = 300;
    const CAPACITY_LIMIT: usize = 16 * 1024;

    fn new() -> Self {
        GlyphCache {
            swash: cosmic_text::SwashCache::new(),
            entries: FxHashMap::default(),
            trim_count: 0,
            now: 0,
        }
    }

    fn allocate(
        &mut self,
        cache_key: cosmic_text::CacheKey,
        color: Color,
        font_system: &mut cosmic_text::FontSystem,
    ) -> Option<(&[u32], cosmic_text::Placement)> {
        let [r, g, b, _a] = color.into_rgba8();
        let key = (cache_key, [r, g, b]);

        let entry = match self.entries.entry(key) {
            hash_map::Entry::Occupied(entry) => {
                let glyph = entry.into_mut();
                glyph.used = self.now;

                return Some((&glyph.pixels, glyph.placement));
            }
            hash_map::Entry::Vacant(entry) => entry,
        };

        {
            // TODO: Outline support
            let image = self
                .swash
                .get_image_uncached(font_system, cache_key)?;

            let glyph_size = image.placement.width as usize
                * image.placement.height as usize;

            let mut buffer = vec![0u32; glyph_size];

            match image.content {
                cosmic_text::SwashContent::Mask => {
                    let mut i = 0;

                    // TODO: Blend alpha

                    for _y in 0..image.placement.height {
                        for _x in 0..image.placement.width {
                            buffer[i] = bytemuck::cast(
                                tiny_skia::ColorU8::from_rgba(
                                    b,
                                    g,
                                    r,
                                    image.data[i],
                                )
                                .premultiply(),
                            );

                            i += 1;
                        }
                    }
                }
                cosmic_text::SwashContent::Color => {
                    let mut i = 0;

                    for _y in 0..image.placement.height {
                        for _x in 0..image.placement.width {
                            // TODO: Blend alpha
                            buffer[i >> 2] = bytemuck::cast(
                                tiny_skia::ColorU8::from_rgba(
                                    image.data[i + 2],
                                    image.data[i + 1],
                                    image.data[i],
                                    image.data[i + 3],
                                )
                                .premultiply(),
                            );

                            i += 4;
                        }
                    }
                }
                cosmic_text::SwashContent::SubpixelMask => {
                    // TODO
                }
            }

            let glyph = entry.insert(Glyph {
                pixels: buffer,
                placement: image.placement,
                used: self.now,
            });

            Some((&glyph.pixels, glyph.placement))
        }
    }

    pub fn trim(&mut self) {
        if self.trim_count > Self::TRIM_INTERVAL
            || self.entries.len() >= Self::CAPACITY_LIMIT
        {
            let now = self.now;
            self.entries.retain(|_, glyph| glyph.used == now);
            self.entries.shrink_to(Self::CAPACITY_LIMIT);

            self.now = now.wrapping_add(1);
            self.trim_count = 0;
        } else {
            self.trim_count += 1;
        }
    }
}
