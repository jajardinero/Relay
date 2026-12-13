//! `NSCursor`s for [`CursorStyle::Custom`](gpui::CursorStyle::Custom) images (a Relay patch).

use std::cell::RefCell;
use std::collections::HashMap;
use std::ptr;

use gpui::{CustomCursor, CustomCursorImage};
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, Bool};
use objc2::{class, msg_send};
use objc2_foundation::{NSPoint, NSSize};

use crate::ns_string;

thread_local! {
    /// Cursors made so far, by registration. Entries whose image was released are dropped when
    /// the next cursor is made.
    static CURSORS: RefCell<HashMap<CustomCursor, Retained<AnyObject>>> =
        RefCell::new(HashMap::new());
}

/// `NSBitmapImageRep`'s `NSBitmapFormatAlphaNonpremultiplied`.
const ALPHA_NONPREMULTIPLIED: usize = 1 << 1;

/// The `NSCursor` for `cursor`, or `None` once its image is released.
///
/// # Safety
/// Call on the main thread (AppKit).
pub(crate) unsafe fn ns_cursor(cursor: CustomCursor) -> Option<*mut AnyObject> {
    if let Some(made) = CURSORS.with_borrow(|cursors| cursors.get(&cursor).cloned()) {
        return Some(Retained::as_ptr(&made).cast_mut());
    }
    let image = cursor.image()?;
    // SAFETY: the caller is on the main thread; `make` builds AppKit objects there.
    let made = unsafe { make(&image) }?;
    let pointer = Retained::as_ptr(&made).cast_mut();
    CURSORS.with_borrow_mut(|cursors| {
        cursors.retain(|cursor, _| cursor.image().is_some());
        cursors.insert(cursor, made);
    });
    Some(pointer)
}

/// # Safety
/// Call on the main thread.
unsafe fn make(image: &CustomCursorImage) -> Option<Retained<AnyObject>> {
    let (width, height) = (image.width as isize, image.height as isize);
    let scale = if image.scale > 0.0 { image.scale as f64 } else { 1.0 };
    // SAFETY: plain AppKit object construction with checked results; the bitmap's own buffer
    // (allocated by AppKit because the planes are null) is `width * height * 4` bytes.
    unsafe {
        let rep: *mut AnyObject = msg_send![class!(NSBitmapImageRep), alloc];
        let rep: *mut AnyObject = msg_send![
            rep,
            initWithBitmapDataPlanes: ptr::null_mut::<*mut u8>(),
            pixelsWide: width,
            pixelsHigh: height,
            bitsPerSample: 8isize,
            samplesPerPixel: 4isize,
            hasAlpha: Bool::YES,
            isPlanar: Bool::NO,
            colorSpaceName: ns_string("NSDeviceRGBColorSpace"),
            bitmapFormat: ALPHA_NONPREMULTIPLIED,
            bytesPerRow: width * 4,
            bitsPerPixel: 32isize,
        ];
        let rep = Retained::from_raw(rep)?;
        let data: *mut u8 = msg_send![&*rep, bitmapData];
        if data.is_null() {
            return None;
        }
        ptr::copy_nonoverlapping(image.rgba.as_ptr(), data, image.rgba.len());

        let size = NSSize::new(image.width as f64 / scale, image.height as f64 / scale);
        let ns_image: *mut AnyObject = msg_send![class!(NSImage), alloc];
        let ns_image: *mut AnyObject = msg_send![ns_image, initWithSize: size];
        let ns_image = Retained::from_raw(ns_image)?;
        let _: () = msg_send![&*ns_image, addRepresentation: &*rep];

        // The hot spot is measured in points from the image's top left.
        let hotspot = NSPoint::new(
            image.hotspot_x as f64 / scale,
            image.hotspot_y as f64 / scale,
        );
        let cursor: *mut AnyObject = msg_send![class!(NSCursor), alloc];
        let cursor: *mut AnyObject = msg_send![cursor, initWithImage: &*ns_image, hotSpot: hotspot];
        Retained::from_raw(cursor)
    }
}
