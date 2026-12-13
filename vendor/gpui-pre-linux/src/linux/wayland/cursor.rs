use crate::linux::Globals;
use crate::linux::{DEFAULT_CURSOR_ICON_NAME, log_cursor_icon_warning};
use super::client::WaylandClientStatePtr;
use anyhow::{Context as _, anyhow};
use gpui::{CustomCursor, CustomCursorImage};
use gpui_util::ResultExt;

use std::io::Write as _;
use std::os::fd::{AsFd as _, FromRawFd as _};

use wayland_client::protocol::wl_buffer::WlBuffer;
use wayland_client::protocol::wl_surface::WlSurface;
use wayland_client::protocol::{wl_pointer::WlPointer, wl_shm, wl_shm::WlShm};
use wayland_client::{Connection, QueueHandle};
use wayland_cursor::{CursorImageBuffer, CursorTheme};

pub(crate) struct Cursor {
    loaded_theme: Option<LoadedTheme>,
    size: u32,
    scaled_size: u32,
    surface: WlSurface,
    shm: WlShm,
    connection: Connection,
    qh: QueueHandle<WaylandClientStatePtr>,
    /// The last image cursor shown (a Relay patch), kept so showing it again reuses the buffer.
    custom: Option<CustomBuffer>,
}

/// A `CursorStyle::Custom` image in a shared-memory buffer, at one output scale.
struct CustomBuffer {
    cursor: CustomCursor,
    scale: i32,
    buffer: WlBuffer,
    width: i32,
    height: i32,
    hotspot_x: i32,
    hotspot_y: i32,
}

pub(crate) struct LoadedTheme {
    theme: CursorTheme,
    name: Option<String>,
    scaled_size: u32,
}

impl Drop for Cursor {
    fn drop(&mut self) {
        self.loaded_theme.take();
        if let Some(custom) = self.custom.take() {
            custom.buffer.destroy();
        }
        self.surface.destroy();
    }
}

impl Cursor {
    pub fn new(connection: &Connection, globals: &Globals, size: u32) -> Self {
        let mut this = Self {
            loaded_theme: None,
            size,
            scaled_size: size,
            surface: globals.compositor.create_surface(&globals.qh, ()),
            shm: globals.shm.clone(),
            connection: connection.clone(),
            qh: globals.qh.clone(),
            custom: None,
        };
        this.set_theme_internal(None);
        this
    }

    fn set_theme_internal(&mut self, theme_name: Option<String>) {
        if let Some(loaded_theme) = self.loaded_theme.as_ref()
            && loaded_theme.name == theme_name
            && loaded_theme.scaled_size == self.scaled_size
        {
            return;
        }
        let result = if let Some(theme_name) = theme_name.as_ref() {
            CursorTheme::load_from_name(
                &self.connection,
                self.shm.clone(),
                theme_name,
                self.scaled_size,
            )
        } else {
            CursorTheme::load(&self.connection, self.shm.clone(), self.scaled_size)
        };
        if let Some(theme) = result
            .context("Wayland: Failed to load cursor theme")
            .log_err()
        {
            self.loaded_theme = Some(LoadedTheme {
                theme,
                name: theme_name,
                scaled_size: self.scaled_size,
            });
        }
    }

    pub fn set_theme(&mut self, theme_name: String) {
        self.set_theme_internal(Some(theme_name));
    }

    fn set_scaled_size(&mut self, scaled_size: u32) {
        self.scaled_size = scaled_size;
        let theme_name = self
            .loaded_theme
            .as_ref()
            .and_then(|loaded_theme| loaded_theme.name.clone());
        self.set_theme_internal(theme_name);
    }

    pub fn set_size(&mut self, size: u32) {
        self.size = size;
        self.set_scaled_size(size);
    }

    pub fn set_icon(
        &mut self,
        wl_pointer: &WlPointer,
        serial_id: u32,
        cursor_icon_names: &[&str],
        scale: i32,
    ) {
        self.set_scaled_size(self.size * scale as u32);

        let Some(loaded_theme) = &mut self.loaded_theme else {
            log::warn!("Wayland: Unable to load cursor themes");
            return;
        };
        let theme = &mut loaded_theme.theme;

        let buffer: &CursorImageBuffer;
        'outer: {
            for cursor_icon_name in cursor_icon_names {
                if let Some(cursor) = theme.get_cursor(cursor_icon_name) {
                    buffer = &cursor[0];
                    break 'outer;
                }
            }

            if let Some(cursor) = theme.get_cursor(DEFAULT_CURSOR_ICON_NAME) {
                buffer = &cursor[0];
                log_cursor_icon_warning(anyhow!(
                    "wayland: Unable to get cursor icon {:?}. \
                    Using default cursor icon: '{}'",
                    cursor_icon_names,
                    DEFAULT_CURSOR_ICON_NAME
                ));
            } else {
                log_cursor_icon_warning(anyhow!(
                    "wayland: Unable to fallback on default cursor icon '{}' for theme '{}'",
                    DEFAULT_CURSOR_ICON_NAME,
                    loaded_theme.name.as_deref().unwrap_or("default")
                ));
                return;
            }
        }

        let (width, height) = buffer.dimensions();
        let (hot_x, hot_y) = buffer.hotspot();

        self.surface.set_buffer_scale(scale);

        wl_pointer.set_cursor(
            serial_id,
            Some(&self.surface),
            hot_x as i32 / scale,
            hot_y as i32 / scale,
        );

        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage(0, 0, width as i32, height as i32);
        self.surface.commit();
    }

    /// Shows a `CursorStyle::Custom` image (a Relay patch), drawn at `scale` device pixels per
    /// logical pixel. A fully transparent image hides the cursor.
    pub fn set_custom(
        &mut self,
        wl_pointer: &WlPointer,
        serial_id: u32,
        cursor: CustomCursor,
        image: &CustomCursorImage,
        scale: i32,
    ) {
        if image.is_invisible() {
            wl_pointer.set_cursor(serial_id, None, 0, 0);
            return;
        }
        let scale = scale.max(1);
        let reuse = self
            .custom
            .as_ref()
            .is_some_and(|custom| custom.cursor == cursor && custom.scale == scale);
        let mut replaced = None;
        if !reuse {
            let Some(made) = self.make_custom(cursor, image, scale).log_err() else {
                return;
            };
            replaced = self.custom.replace(made);
        }
        let Some(custom) = &self.custom else {
            return;
        };
        self.surface.set_buffer_scale(scale);
        wl_pointer.set_cursor(
            serial_id,
            Some(&self.surface),
            custom.hotspot_x / scale,
            custom.hotspot_y / scale,
        );
        self.surface.attach(Some(&custom.buffer), 0, 0);
        self.surface.damage(0, 0, custom.width, custom.height);
        self.surface.commit();
        // Only now that the surface holds the new buffer.
        if let Some(old) = replaced {
            old.buffer.destroy();
        }
    }

    /// Scales `image` to `scale` device pixels per logical pixel (nearest neighbour, padded to a
    /// multiple of `scale` as `wl_surface.set_buffer_scale` requires) and puts it in a buffer.
    fn make_custom(
        &self,
        cursor: CustomCursor,
        image: &CustomCursorImage,
        scale: i32,
    ) -> anyhow::Result<CustomBuffer> {
        let pixels_per_logical = if image.scale > 0.0 { image.scale } else { 1.0 };
        let to_device = scale as f32 / pixels_per_logical;
        let drawn = |size: u32| ((size as f32 * to_device).round() as i32).max(1);
        let (drawn_w, drawn_h) = (drawn(image.width), drawn(image.height));
        let pad = |size: i32| size.div_ceil(scale) * scale;
        let (width, height) = (pad(drawn_w), pad(drawn_h));
        let stride = width * 4;

        // ARGB8888 is premultiplied B, G, R, A in memory.
        let mut bytes = vec![0u8; (stride * height) as usize];
        for y in 0..drawn_h {
            let src_y = ((y as f32 / to_device) as u32).min(image.height - 1);
            for x in 0..drawn_w {
                let src_x = ((x as f32 / to_device) as u32).min(image.width - 1);
                let src = ((src_y * image.width + src_x) * 4) as usize;
                let [r, g, b, a] = [
                    image.rgba[src],
                    image.rgba[src + 1],
                    image.rgba[src + 2],
                    image.rgba[src + 3],
                ];
                let premultiply = |c: u8| ((c as u16 * a as u16 + 127) / 255) as u8;
                let dst = (y * stride + x * 4) as usize;
                bytes[dst..dst + 4].copy_from_slice(&[premultiply(b), premultiply(g), premultiply(r), a]);
            }
        }

        // SAFETY: memfd_create with a valid C string; the result is checked before use and
        // owned by the File from then on.
        let fd = unsafe { libc::memfd_create(c"gpui-cursor".as_ptr(), libc::MFD_CLOEXEC) };
        if fd < 0 {
            return Err(std::io::Error::last_os_error()).context("Wayland: cursor buffer");
        }
        // SAFETY: `fd` is a fresh descriptor nothing else owns.
        let mut file = unsafe { std::fs::File::from_raw_fd(fd) };
        file.write_all(&bytes).context("Wayland: cursor buffer")?;
        let pool = self
            .shm
            .create_pool(file.as_fd(), bytes.len() as i32, &self.qh, ());
        let buffer = pool.create_buffer(
            0,
            width,
            height,
            stride,
            wl_shm::Format::Argb8888,
            &self.qh,
            (),
        );
        pool.destroy();
        Ok(CustomBuffer {
            cursor,
            scale,
            buffer,
            width,
            height,
            hotspot_x: (image.hotspot_x as f32 * to_device).round() as i32,
            hotspot_y: (image.hotspot_y as f32 * to_device).round() as i32,
        })
    }
}
