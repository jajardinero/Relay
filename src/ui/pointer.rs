//! The server's mouse pointer, shown as the local cursor over the remote desktop. GPUI shows
//! images through `CursorStyle::Custom`, which Relay adds in its patched copy of GPUI
//! (`vendor/gpui-pre/RELAY-PATCH.md`).

use std::sync::Arc;

use gpui_kit::{CursorStyle, CustomCursor, CustomCursorImage};
use ironrdp_graphics::pointer::DecodedPointer;

use crate::session::PointerUpdate;

/// How many pointer images stay registered. Windows switches between a handful (arrow, I-beam,
/// hand, resize, busy), and window resizes add each at a new scale.
const KEEP: usize = 32;

/// The cursors made from the server's pointers, most recently used last.
#[derive(Default)]
pub struct PointerCursors {
    made: Vec<Made>,
    hidden: Option<CustomCursor>,
}

struct Made {
    pointer: Arc<DecodedPointer>,
    /// Image pixels per logical pixel, rounded (see [`PointerCursors::style`]).
    scale: u32,
    cursor: CustomCursor,
}

impl PointerCursors {
    /// The cursor for `pointer`, drawn at `scale` remote pixels per logical pixel.
    pub fn style(&mut self, pointer: &PointerUpdate, scale: f32) -> CursorStyle {
        match pointer {
            PointerUpdate::Default => CursorStyle::Arrow,
            PointerUpdate::Hidden => CursorStyle::Custom(*self.hidden.get_or_insert_with(|| {
                CustomCursor::new(CustomCursorImage {
                    width: 1,
                    height: 1,
                    rgba: vec![0; 4],
                    hotspot_x: 0,
                    hotspot_y: 0,
                    scale: 1.0,
                })
            })),
            PointerUpdate::Bitmap(pointer) => self.bitmap(pointer, scale),
        }
    }

    fn bitmap(&mut self, pointer: &Arc<DecodedPointer>, scale: f32) -> CursorStyle {
        let (width, height) = (u32::from(pointer.width), u32::from(pointer.height));
        if width == 0 || height == 0 || pointer.bitmap_data.len() != (width * height * 4) as usize {
            return CursorStyle::Arrow;
        }
        // Hundredths, so a window resize that barely changes the scale reuses the cursor.
        let scale = (scale.clamp(0.1, 16.0) * 100.0).round() as u32;
        let found = self.made.iter().position(|made| {
            made.scale == scale
                && (Arc::ptr_eq(&made.pointer, pointer) || same_image(&made.pointer, pointer))
        });
        if let Some(index) = found {
            let made = self.made.remove(index);
            let cursor = made.cursor;
            self.made.push(made);
            return CursorStyle::Custom(cursor);
        }

        let cursor = CustomCursor::new(CustomCursorImage {
            width,
            height,
            // `PointerBitmapTarget::Accelerated` (Relay doesn't ask IronRDP to draw the pointer
            // itself): RGBA with straight alpha.
            rgba: pointer.bitmap_data.clone(),
            hotspot_x: u32::from(pointer.hotspot_x).min(width - 1),
            hotspot_y: u32::from(pointer.hotspot_y).min(height - 1),
            scale: scale as f32 / 100.0,
        });
        self.made.push(Made {
            pointer: pointer.clone(),
            scale,
            cursor,
        });
        if self.made.len() > KEEP {
            self.made.remove(0).cursor.release();
        }
        CursorStyle::Custom(cursor)
    }
}

/// Whether the server sent the same pointer again (not from its pointer cache).
fn same_image(a: &DecodedPointer, b: &DecodedPointer) -> bool {
    (a.width, a.height, a.hotspot_x, a.hotspot_y) == (b.width, b.height, b.hotspot_x, b.hotspot_y)
        && a.bitmap_data == b.bitmap_data
}

impl Drop for PointerCursors {
    fn drop(&mut self) {
        for made in self.made.drain(..) {
            made.cursor.release();
        }
        if let Some(hidden) = self.hidden.take() {
            hidden.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pointer(color: u8) -> Arc<DecodedPointer> {
        Arc::new(DecodedPointer {
            width: 2,
            height: 2,
            hotspot_x: 1,
            hotspot_y: 5,
            bitmap_data: vec![color; 16],
        })
    }

    fn image(style: CursorStyle) -> Arc<CustomCursorImage> {
        match style {
            CursorStyle::Custom(cursor) => cursor.image().expect("registered"),
            other => panic!("not an image cursor: {other:?}"),
        }
    }

    #[test]
    fn default_is_the_arrow_and_hidden_is_transparent() {
        let mut cursors = PointerCursors::default();
        assert_eq!(
            cursors.style(&PointerUpdate::Default, 1.0),
            CursorStyle::Arrow
        );
        let hidden = cursors.style(&PointerUpdate::Hidden, 1.0);
        assert!(image(hidden).is_invisible());
        assert_eq!(cursors.style(&PointerUpdate::Hidden, 2.0), hidden);
    }

    #[test]
    fn pointers_become_images_at_the_view_scale() {
        let mut cursors = PointerCursors::default();
        let arrow = pointer(0xff);
        let style = cursors.style(&PointerUpdate::Bitmap(arrow.clone()), 2.0);
        let shown = image(style);
        assert_eq!((shown.width, shown.height, shown.scale), (2, 2, 2.0));
        assert_eq!(
            (shown.hotspot_x, shown.hotspot_y),
            (1, 1),
            "hotspot kept inside"
        );

        // The same pointer again, from the cache or resent, reuses the cursor.
        assert_eq!(cursors.style(&PointerUpdate::Bitmap(arrow), 2.0), style);
        assert_eq!(
            cursors.style(&PointerUpdate::Bitmap(pointer(0xff)), 2.0),
            style
        );
        // A new scale or a new image makes another.
        assert_ne!(
            cursors.style(&PointerUpdate::Bitmap(pointer(0xff)), 1.0),
            style
        );
        assert_ne!(
            cursors.style(&PointerUpdate::Bitmap(pointer(0x80)), 2.0),
            style
        );
    }

    #[test]
    fn old_cursors_are_released() {
        let mut cursors = PointerCursors::default();
        let first = cursors.style(&PointerUpdate::Bitmap(pointer(0)), 1.0);
        for color in 1..=KEEP as u8 {
            cursors.style(&PointerUpdate::Bitmap(pointer(color)), 1.0);
        }
        let CursorStyle::Custom(first) = first else {
            unreachable!()
        };
        assert!(first.image().is_none(), "the least recently used one goes");

        let kept = cursors.style(&PointerUpdate::Bitmap(pointer(5)), 1.0);
        drop(cursors);
        let CursorStyle::Custom(kept) = kept else {
            unreachable!()
        };
        assert!(kept.image().is_none(), "dropping the tab releases the rest");
    }

    #[test]
    fn malformed_pointers_show_the_arrow() {
        let mut cursors = PointerCursors::default();
        let short = Arc::new(DecodedPointer {
            width: 4,
            height: 4,
            hotspot_x: 0,
            hotspot_y: 0,
            bitmap_data: vec![0; 3],
        });
        assert_eq!(
            cursors.style(&PointerUpdate::Bitmap(short), 1.0),
            CursorStyle::Arrow
        );
    }
}
