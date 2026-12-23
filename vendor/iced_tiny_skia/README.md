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
- **`src/engine.rs`**: a rectangle of one colour is filled row by row, and of one
  with round corners only the corners are drawn the long way.
- **`src/text.rs`**: lines outside what is to be drawn are skipped, letters are put
  on the picture directly instead of as pictures of their own, and what is worked
  out about a font is kept from one letter to the next.
- **`src/raster.rs`**: a setting that was not used is gone.

What is drawn is the same but for the rounding of a few edges, and text that the
original let out of its layer is now cut. `crates/app/tests/drawing.rs` checks that
drawing piece by piece gives the same as drawing all at once.

## When libcosmic is updated

Copy the new `iced/tiny_skia` here, make the changes above again (`git log` on this
folder has them) and set the same revision in `crates/app/Cargo.toml`. Or take the
`[patch]` out of the workspace's `Cargo.toml` and delete this folder: all works
without it, only slower.
