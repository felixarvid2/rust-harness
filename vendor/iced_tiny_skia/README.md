# iced_tiny_skia, made faster

The part of [libcosmic](https://github.com/pop-os/libcosmic) that draws the window
with the processor, from `iced/tiny_skia` at `be7937d5`. MIT, see `LICENSE`.
The workspace's `Cargo.toml` puts it in the place of the original.

Loriner draws without the graphics card, so that it works everywhere and starts at
once. While an answer was being written most of its time was spent in here, and most
of that on things that were not needed.

## What is different

- **`src/clip.rs` (new)**: the mask of what may be drawn on. The original paints a
  mask as large as the window for each layer and each part of it that has changed.
  Here a rectangle on whole pixels, which is nearly always what it is, is only
  remembered as four numbers, and the mask is painted when something needs it.
- **`src/shape.rs` (new)**: rectangles with round corners, borders and one colour.
  How much of a pixel is covered is worked out from its distance to the edge, and
  only for the pixels at the edges; the original makes a path of each and rasterizes
  it. `src/engine.rs` uses it for all that is not a gradient.
- **`src/cover.rs` (new)**: what a later rectangle covers is not drawn at all. The
  original paints the background, the page and the card on top of each other.
- **`src/damage.rs` (new)**: finds what has changed since the last picture. When
  something new comes in a list, what is after it is known again; and the parts that
  are drawn never overlap.
- **`src/window/compositor.rs`**: tells the desktop which part of the window has
  changed, under Wayland. The original says all of it each time, and then the desktop
  puts all of it on the screen again, which cost more than what the program itself did.
- **`src/text.rs`**: lines outside what is to be drawn are skipped, letters are put
  on the picture directly instead of as pictures of their own, and a letter that has
  been drawn is found again with one look instead of four.
- **`src/raster.rs`**: a setting that was not used is gone.

What is drawn is the same but for the rounding of a few edges, and text that the
original let out of its layer is now cut. `crates/app/tests/drawing.rs` checks that
drawing piece by piece gives the same as drawing all at once.

## When libcosmic is updated

Copy the new `iced/tiny_skia` here, make the changes above again (`git log` on this
folder has them) and set the same revision in `crates/app/Cargo.toml`. Or take the
`[patch]` out of the workspace's `Cargo.toml` and delete this folder: all works
without it, only slower.
