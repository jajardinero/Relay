# Relay patch: image cursors

`CursorStyle::Custom(CustomCursor)` shows an image as the cursor, so Relay can show the
remote computer's mouse pointer. `CustomCursor::new` registers a `CustomCursorImage`
(straight-alpha RGBA, a hotspot, and image pixels per logical pixel) in a process-wide
registry and returns a small `Copy` handle; `CustomCursor::release` forgets it. A fully
transparent image hides the cursor. Backends show released or unsupported images as the
arrow.

The patch is the new variant and the registry in `src/platform.rs`. The backends that draw
the images are patched too: `vendor/gpui-pre-macos` and `vendor/gpui-pre-linux`.

The examples, benches, docs and integration test are left out of this copy, with their
`[[example]]` and `[[test]]` entries in `Cargo.toml`; so are the upstream Cargo.lock,
Cargo.toml.orig and CHANGELOG.md. Two unit tests that read files from those folders
(`svg_renderer`, `image_tests`) can't build here; Relay doesn't run this crate's tests.
