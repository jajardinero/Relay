# Relay patch: image cursors

On Wayland, `CursorStyle::Custom` (added in `vendor/gpui-pre`) is drawn on GPUI's cursor
surface from a shared-memory buffer, even where cursor-shape-v1 is available
(`Cursor::set_custom` in `src/linux/wayland/cursor.rs`). The image is scaled to the output
scale (nearest neighbour) and padded to a multiple of it, and a fully transparent image
hides the cursor. `WaylandClientState::show_custom_cursor` in `src/linux/wayland/client.rs`
applies it when the style is set, when the pointer enters a window, and after the cursor
is unhidden. X11 shows the arrow (`cursor_style_to_icon_names`); Relay runs on Wayland only.

The upstream Cargo.lock, Cargo.toml.orig and .cargo-ok are left out of this copy.
