# Relay patch: image cursors

`CursorStyle::Custom` (added in `vendor/gpui-pre`) becomes an `NSCursor` made from the
image (`src/custom_cursor.rs`), sized in points from the image's scale, with the hotspot
from its top left. Cursors are cached per registration on the main thread and dropped once
their image is released. `reset_cursor_rects` in `src/window.rs` uses it.

The upstream Cargo.lock, Cargo.toml.orig and .cargo-ok are left out of this copy.
