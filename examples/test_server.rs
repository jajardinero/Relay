//! A local RDP server for exercising Relay without a Windows machine.
//!
//! It requires NLA (CredSSP) with user `test` / password `test`, presents a fresh self-signed
//! certificate each run (so the trust prompt appears), animates a scene so you can judge
//! smoothness, draws the pointer and clicks it receives, flashes a bar for every key, and
//! follows client-requested resolution changes. It sends its own mouse pointer (a white arrow
//! with a magenta outline), so the client's pointer support shows.
//!
//! With `--gfx`, the picture is H.264-encoded (OpenH264, from the system library) and streamed
//! over the graphics pipeline, as Windows does, instead of RemoteFX updates. `--gfx444` streams
//! H.264 4:4:4 (AVC444 v1: a main and an auxiliary view per frame) to clients that accept it, as
//! Windows does with its AVC 444 policy enabled, and H.264 4:2:0 to the others.
//!
//! H.264 goes out length-prefixed, as IronRDP frames it; `--annex-b` sends it with start codes
//! instead, as Windows does.
//!
//!     cargo run --example test_server -- [--port 3390] [--user test] [--pass test] [--gfx | --gfx444] [--annex-b]

use std::num::{NonZeroU16, NonZeroUsize};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use ironrdp_egfx::pdu::{Avc420Region, CapabilitiesAdvertisePdu, CapabilitySet};
use ironrdp_egfx::server::{GraphicsPipelineHandler, GraphicsPipelineServer};
use ironrdp_server::{
    BitmapUpdate, Credentials, DesktopSize, DisplayUpdate, EgfxServerMessage, GfxDvcBridge,
    GfxServerFactory, GfxServerHandle, KeyboardEvent, MouseEvent, PixelFormat, RdpServer,
    RdpServerDisplay, RdpServerDisplayUpdates, RdpServerInputHandler, ServerEvent,
    ServerEventSender, TlsIdentityCtx,
};
use openh264::encoder::{BitRate, Encoder, EncoderConfig, FrameRate, UsageType, VuiConfig};
use openh264::formats::{BgraSliceU8, YUVBuffer};
use parking_lot::Mutex;
use tokio::sync::Notify;
use tokio::sync::mpsc::UnboundedSender;

const FRAME: Duration = Duration::from_millis(16);
const BOX: u16 = 96;

struct Scene {
    width: u16,
    height: u16,
    pixels: Vec<u8>,
    started: Instant,
    box_pos: (u16, u16),
    pointer: (u16, u16),
    key_flash: Option<(Instant, [u8; 3])>,
    pending_resize: Option<DesktopSize>,
    dirty: Vec<(u16, u16, u16, u16)>,
}

impl Scene {
    fn new(width: u16, height: u16) -> Self {
        let mut scene = Self {
            width,
            height,
            pixels: Vec::new(),
            started: Instant::now(),
            box_pos: (0, 0),
            pointer: (0, 0),
            key_flash: None,
            pending_resize: None,
            dirty: Vec::new(),
        };
        scene.resize(width, height);
        scene
    }

    fn resize(&mut self, width: u16, height: u16) {
        self.width = width;
        self.height = height;
        self.pixels = vec![0; usize::from(width) * usize::from(height) * 4];
        for y in 0..height {
            for x in 0..width {
                let c = background(x, y, width, height);
                self.put(x, y, c);
            }
        }
        self.dirty.clear();
        self.dirty.push((0, 0, width, height));
    }

    fn put(&mut self, x: u16, y: u16, [r, g, b]: [u8; 3]) {
        if x >= self.width || y >= self.height {
            return;
        }
        let i = (usize::from(y) * usize::from(self.width) + usize::from(x)) * 4;
        self.pixels[i..i + 4].copy_from_slice(&[b, g, r, 0xFF]);
    }

    fn fill(&mut self, x: u16, y: u16, w: u16, h: u16, color: Option<[u8; 3]>) {
        let x1 = x.saturating_add(w).min(self.width);
        let y1 = y.saturating_add(h).min(self.height);
        for yy in y..y1 {
            for xx in x..x1 {
                let c = color.unwrap_or_else(|| background(xx, yy, self.width, self.height));
                self.put(xx, yy, c);
            }
        }
        if x < x1 && y < y1 {
            self.dirty.push((x, y, x1 - x, y1 - y));
        }
    }

    /// Advances the animation: a box bouncing along a Lissajous path.
    fn tick(&mut self) {
        let t = self.started.elapsed().as_secs_f32();
        let (old_x, old_y) = self.box_pos;
        self.fill(old_x, old_y, BOX, BOX, None);

        let span_x = f32::from(self.width.saturating_sub(BOX));
        let span_y = f32::from(self.height.saturating_sub(BOX + 40));
        let x = ((t * 0.9).sin() * 0.5 + 0.5) * span_x;
        let y = ((t * 1.3).cos() * 0.5 + 0.5) * span_y;
        self.box_pos = (x as u16, y as u16);
        let hue = (t * 40.0) % 360.0;
        self.fill(self.box_pos.0, self.box_pos.1, BOX, BOX, Some(hsv(hue)));

        // Key flash bar along the bottom.
        let bar_y = self.height.saturating_sub(24);
        match self.key_flash {
            Some((at, color)) if at.elapsed() < Duration::from_millis(250) => {
                self.fill(0, bar_y, self.width, 24, Some(color));
            }
            Some(_) => {
                self.key_flash = None;
                self.fill(0, bar_y, self.width, 24, None);
            }
            None => {}
        }
    }

    fn take_dirty(&mut self) -> Option<(u16, u16, u16, u16)> {
        let first = *self.dirty.first()?;
        let bounds = self
            .dirty
            .drain(..)
            .fold(first, |(x, y, w, h), (x2, y2, w2, h2)| {
                let left = x.min(x2);
                let top = y.min(y2);
                let right = (x + w).max(x2 + w2);
                let bottom = (y + h).max(y2 + h2);
                (left, top, right - left, bottom - top)
            });
        Some(bounds)
    }

    fn region(&self, (x, y, w, h): (u16, u16, u16, u16)) -> BitmapUpdate {
        let stride = usize::from(w) * 4;
        let mut data = Vec::with_capacity(stride * usize::from(h));
        for row in y..y + h {
            let start = (usize::from(row) * usize::from(self.width) + usize::from(x)) * 4;
            data.extend_from_slice(&self.pixels[start..start + stride]);
        }
        BitmapUpdate {
            x,
            y,
            width: NonZeroU16::new(w).expect("non-empty"),
            height: NonZeroU16::new(h).expect("non-empty"),
            format: PixelFormat::BgrA32,
            data: data.into(),
            stride: NonZeroUsize::new(stride).expect("non-empty"),
        }
    }
}

fn background(x: u16, y: u16, width: u16, height: u16) -> [u8; 3] {
    // A calm diagonal gradient with a 64 px grid, so scaling artefacts are easy to spot.
    let fx = f32::from(x) / f32::from(width.max(1));
    let fy = f32::from(y) / f32::from(height.max(1));
    let base = [
        (20.0 + 30.0 * fx) as u8,
        (28.0 + 20.0 * fy) as u8,
        (48.0 + 40.0 * (1.0 - fx)) as u8,
    ];
    if x.is_multiple_of(64) || y.is_multiple_of(64) {
        [base[0] + 18, base[1] + 18, base[2] + 18]
    } else {
        base
    }
}

fn hsv(h: f32) -> [u8; 3] {
    let c = 0.85;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let (r, g, b) = match h as u32 / 60 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [
        ((r + 0.1) * 255.0) as u8,
        ((g + 0.1) * 255.0) as u8,
        ((b + 0.1) * 255.0) as u8,
    ]
}

#[derive(Clone)]
struct Handler {
    scene: Arc<Mutex<Scene>>,
    wake: Arc<Notify>,
    /// While the graphics pipeline streams the picture, legacy updates pause.
    gfx_streaming: Arc<AtomicBool>,
}

impl RdpServerInputHandler for Handler {
    fn keyboard(&mut self, event: KeyboardEvent) {
        println!("key   {event:?}");
        if let KeyboardEvent::Pressed { code, .. } = event {
            let color = hsv(f32::from(code) * 37.0 % 360.0);
            self.scene.lock().key_flash = Some((Instant::now(), color));
        }
    }

    fn mouse(&mut self, event: MouseEvent) {
        let mut scene = self.scene.lock();
        match event {
            MouseEvent::Move { x, y } => scene.pointer = (x, y),
            MouseEvent::LeftPressed | MouseEvent::RightPressed | MouseEvent::MiddlePressed => {
                let (x, y) = scene.pointer;
                let color = if matches!(event, MouseEvent::LeftPressed) {
                    [240, 240, 240]
                } else {
                    [255, 120, 80]
                };
                scene.fill(x.saturating_sub(4), y.saturating_sub(4), 9, 9, Some(color));
                println!("mouse {event:?} at {x},{y}");
            }
            other => println!("mouse {other:?}"),
        }
    }
}

struct Updates {
    handler: Handler,
    pointer_sent: bool,
}

/// Width and height of the test pointer, and its hotspot (the arrow's tip).
const POINTER_SIZE: u16 = 32;
const POINTER_HOTSPOT: u16 = 1;

/// A white arrow with a magenta outline, in the 32-bit format RDP sends pointers in: BGRA rows,
/// bottom row first.
fn test_pointer() -> ironrdp_server::RGBAPointer {
    let size = usize::from(POINTER_SIZE);
    let tip = usize::from(POINTER_HOTSPOT);
    let inside = |x: usize, y: usize| {
        let (x, y) = (x as f32 - tip as f32, y as f32 - tip as f32);
        x >= 0.0 && (0.0..22.0).contains(&y) && x <= y * 0.62
    };
    let mut data = Vec::with_capacity(size * size * 4);
    for y in (0..size).rev() {
        for x in 0..size {
            let bgra = if !inside(x, y) {
                [0, 0, 0, 0]
            } else if x > 0
                && y > 0
                && inside(x - 1, y)
                && inside(x + 1, y)
                && inside(x, y - 1)
                && inside(x, y + 1)
            {
                [0xff, 0xff, 0xff, 0xff]
            } else {
                [0xcc, 0x00, 0xff, 0xff]
            };
            data.extend_from_slice(&bgra);
        }
    }
    ironrdp_server::RGBAPointer {
        cache_index: 0,
        width: POINTER_SIZE,
        height: POINTER_SIZE,
        hot_x: POINTER_HOTSPOT,
        hot_y: POINTER_HOTSPOT,
        data,
    }
}

#[async_trait::async_trait]
impl RdpServerDisplayUpdates for Updates {
    async fn next_update(&mut self) -> anyhow::Result<Option<DisplayUpdate>> {
        if !self.pointer_sent {
            self.pointer_sent = true;
            return Ok(Some(DisplayUpdate::RGBAPointer(test_pointer())));
        }
        loop {
            // The lock guard must not live across an await, so decide first, then wait.
            let update = {
                let mut scene = self.handler.scene.lock();
                if let Some(size) = scene.pending_resize.take() {
                    println!("resize to {}x{}", size.width, size.height);
                    scene.resize(size.width, size.height);
                    Some(DisplayUpdate::Resize(size))
                } else if self.handler.gfx_streaming.load(Ordering::Acquire) {
                    None
                } else {
                    scene.tick();
                    scene
                        .take_dirty()
                        .map(|region| DisplayUpdate::Bitmap(scene.region(region)))
                }
            };
            if update.is_some() {
                return Ok(update);
            }
            tokio::select! {
                () = tokio::time::sleep(FRAME) => {}
                () = self.handler.wake.notified() => {}
            }
        }
    }
}

#[async_trait::async_trait]
impl RdpServerDisplay for Handler {
    async fn size(&mut self) -> DesktopSize {
        let scene = self.scene.lock();
        DesktopSize {
            width: scene.width,
            height: scene.height,
        }
    }

    async fn request_initial_size(&mut self, client_size: DesktopSize) -> DesktopSize {
        println!(
            "client asked for {}x{}",
            client_size.width, client_size.height
        );
        let mut scene = self.scene.lock();
        scene.resize(client_size.width, client_size.height);
        client_size
    }

    async fn updates(&mut self) -> anyhow::Result<Box<dyn RdpServerDisplayUpdates>> {
        let mut scene = self.scene.lock();
        let (w, h) = (scene.width, scene.height);
        scene.dirty.push((0, 0, w, h));
        Ok(Box::new(Updates {
            handler: self.clone(),
            pointer_sent: false,
        }))
    }

    fn request_layout(&mut self, layout: ironrdp_displaycontrol::pdu::DisplayControlMonitorLayout) {
        if let Some(monitor) = layout.monitors().first() {
            let (width, height) = monitor.dimensions();
            let size = DesktopSize {
                width: u16::try_from(width).unwrap_or(1920),
                height: u16::try_from(height).unwrap_or(1080),
            };
            self.scene.lock().pending_resize = Some(size);
            self.wake.notify_one();
        }
    }
}

// ── Graphics pipeline (H.264) ─────────────────────────────────────────────────

struct GfxLog;

impl GraphicsPipelineHandler for GfxLog {
    fn capabilities_advertise(&mut self, pdu: &CapabilitiesAdvertisePdu) {
        println!("gfx: client offers {pdu:?}");
    }

    fn on_ready(&mut self, negotiated: &CapabilitySet) {
        println!("gfx: ready with {negotiated:?}");
    }
}

#[derive(Clone, Default)]
struct GfxFactory {
    handle: Arc<std::sync::Mutex<Option<GfxServerHandle>>>,
    sender: Arc<std::sync::Mutex<Option<UnboundedSender<ServerEvent>>>>,
}

impl ServerEventSender for GfxFactory {
    fn set_sender(&mut self, sender: UnboundedSender<ServerEvent>) {
        *self.sender.lock().unwrap() = Some(sender);
    }
}

impl GfxServerFactory for GfxFactory {
    fn build_gfx_handler(&self) -> Box<dyn GraphicsPipelineHandler> {
        Box::new(GfxLog)
    }

    fn build_server_with_handle(&self) -> Option<(GfxDvcBridge, GfxServerHandle)> {
        let server = Arc::new(std::sync::Mutex::new(GraphicsPipelineServer::new(
            Box::new(GfxLog),
        )));
        *self.handle.lock().unwrap() = Some(Arc::clone(&server));
        Some((GfxDvcBridge::new(Arc::clone(&server)), server))
    }
}

/// The system OpenH264 (soname 8): the distribution's on Linux, Homebrew's on macOS.
const OPENH264: &str = if cfg!(target_os = "macos") {
    "/opt/homebrew/lib/libopenh264.8.dylib"
} else {
    "/usr/lib/libopenh264.so.8"
};

fn make_encoder(full: bool) -> anyhow::Result<Encoder> {
    // SAFETY: the system library is OpenH264 2.x (soname 8), the ABI the bindings target.
    let api = unsafe { openh264::OpenH264API::from_blob_path_unchecked(OPENH264)? };
    let config = EncoderConfig::new()
        .usage_type(UsageType::ScreenContentRealTime)
        .max_frame_rate(FrameRate::from_hz(60.0));
    let config = if full {
        // Both views of a frame go through this one encoder, so it must never skip a picture.
        // AVC444 has no colour metadata; the protocol's default is full-range BT.709.
        config
            .vui(VuiConfig::bt709_full())
            .bitrate(BitRate::from_bps(24_000_000))
            .skip_frames(false)
    } else {
        config
            .vui(VuiConfig::bt601())
            .bitrate(BitRate::from_bps(12_000_000))
    };
    Ok(Encoder::with_api_config(api, config)?)
}

/// The two 4:2:0 pictures of AVC444 v1 (MS-RDPEGFX 3.3.8.3.2), each `width`×`height` (multiples
/// of 16), from `w`×`h` BGRA pixels with `stride` bytes per row.
struct Avc444Views {
    main: YUVBuffer,
    auxiliary: YUVBuffer,
}

fn avc444_views(
    bgra: &[u8],
    stride: usize,
    (w, h): (usize, usize),
    (width, height): (usize, usize),
) -> Avc444Views {
    // Full-range BT.709, the inverse of the client's conversion.
    let mut yuv = [vec![0u8; w * h], vec![128u8; w * h], vec![128u8; w * h]];
    for y in 0..h {
        for x in 0..w {
            let p = &bgra[y * stride + x * 4..][..3];
            let (b, g, r) = (f32::from(p[0]), f32::from(p[1]), f32::from(p[2]));
            let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
            let i = y * w + x;
            yuv[0][i] = luma.round().clamp(0.0, 255.0) as u8;
            yuv[1][i] = ((b - luma) / 1.8556 + 128.0).round().clamp(0.0, 255.0) as u8;
            yuv[2][i] = ((r - luma) / 1.5748 + 128.0).round().clamp(0.0, 255.0) as u8;
        }
    }

    let (luma_size, chroma_size) = (width * height, width * height / 4);
    let mut main = vec![0u8; luma_size];
    main.resize(luma_size + 2 * chroma_size, 128);
    let mut auxiliary = main.clone();
    let half = width / 2;
    {
        let (main_y, main_uv) = main.split_at_mut(luma_size);
        let (main_u, main_v) = main_uv.split_at_mut(chroma_size);
        for y in 0..h {
            main_y[y * width..y * width + w].copy_from_slice(&yuv[0][y * w..(y + 1) * w]);
        }
        // The main view carries each 2×2 block's average chroma.
        for by in 0..h.div_ceil(2) {
            for bx in 0..w.div_ceil(2) {
                for (plane, out) in [(&yuv[1], &mut *main_u), (&yuv[2], &mut *main_v)] {
                    let (mut sum, mut n) = (0u32, 0u32);
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let (x, y) = (2 * bx + dx, 2 * by + dy);
                        if x < w && y < h {
                            sum += u32::from(plane[y * w + x]);
                            n += 1;
                        }
                    }
                    out[by * half + bx] = ((sum + n / 2) / n) as u8;
                }
            }
        }
    }
    {
        // The auxiliary view carries the rest: odd rows' chroma in alternating 8-row U and V
        // bands of its luma, and odd columns of even rows in its chroma planes.
        let (aux_y, aux_uv) = auxiliary.split_at_mut(luma_size);
        let (aux_u, aux_v) = aux_uv.split_at_mut(chroma_size);
        for y in 0..h {
            for x in 0..w {
                let (u, v) = (yuv[1][y * w + x], yuv[2][y * w + x]);
                if y % 2 == 1 {
                    let k = (y - 1) / 2;
                    let row = 16 * (k / 8) + k % 8;
                    aux_y[row * width + x] = u;
                    aux_y[(row + 8) * width + x] = v;
                } else if x % 2 == 1 {
                    aux_u[(y / 2) * half + x / 2] = u;
                    aux_v[(y / 2) * half + x / 2] = v;
                }
            }
        }
    }
    Avc444Views {
        main: YUVBuffer::from_vec(main, width, height),
        auxiliary: YUVBuffer::from_vec(auxiliary, width, height),
    }
}

/// The encoder's Annex B output, as Windows sends it, or length-prefixed as IronRDP frames it.
fn framed(annex_b: Vec<u8>, keep_annex_b: bool) -> Vec<u8> {
    if keep_annex_b {
        annex_b
    } else {
        annex_b_to_avc(&annex_b)
    }
}

/// Annex B (start codes) to AVC (4-byte big-endian lengths), the framing IronRDP uses.
fn annex_b_to_avc(annex_b: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(annex_b.len() + 16);
    for nal in openh264::nal_units(annex_b) {
        let start = nal
            .iter()
            .position(|&b| b != 0)
            .map_or(nal.len(), |i| i + 1);
        let body = &nal[start.min(nal.len())..];
        out.extend_from_slice(&(body.len() as u32).to_be_bytes());
        out.extend_from_slice(body);
    }
    out
}

async fn stream_gfx(
    factory: GfxFactory,
    handler: Handler,
    full: bool,
    annex_b: bool,
) -> anyhow::Result<()> {
    let mut encoder: Option<(Encoder, u16, u16, bool)> = None;
    let mut surface: Option<(u16, u16, u16)> = None;
    let mut previous_server: Option<GfxServerHandle> = None;
    let started = Instant::now();
    loop {
        tokio::time::sleep(FRAME).await;
        let handle = factory.handle.lock().unwrap().clone();
        let sender = factory.sender.lock().unwrap().clone();
        let (Some(handle), Some(sender)) = (handle, sender) else {
            continue;
        };

        // A reconnect creates a new protocol instance even when the desktop
        // size is unchanged. Its surfaces and video reference frames are fresh.
        if previous_server
            .as_ref()
            .is_none_or(|previous| !Arc::ptr_eq(previous, &handle))
        {
            surface = None;
            encoder = None;
            previous_server = Some(Arc::clone(&handle));
        }
        let mut scene = handler.scene.lock();
        let mut server = handle.lock().unwrap();
        if !server.is_ready() || !server.supports_avc420() {
            handler.gfx_streaming.store(false, Ordering::Release);
            surface = None;
            continue;
        }
        let (w, h) = (scene.width & !1, scene.height & !1);
        let full = full && server.supports_avc444();

        if surface.is_none_or(|(_, sw, sh)| (sw, sh) != (w, h)) {
            if let Some((id, _, _)) = surface.take() {
                server.delete_surface(id);
            }
            server.resize(w, h);
            let Some(id) = server.create_surface(w, h) else {
                continue;
            };
            server.map_surface_to_output(id, 0, 0);
            surface = Some((id, w, h));
            // A new surface (new client or new size) must start with a keyframe carrying the
            // parameter sets, so start a fresh encoder.
            encoder = None;
            let format = if full { "H.264 4:4:4" } else { "H.264" };
            println!("gfx: streaming {w}x{h} as {format}");
            handler.gfx_streaming.store(true, Ordering::Release);
        }
        if encoder
            .as_ref()
            .is_none_or(|(_, ew, eh, ef)| (*ew, *eh, *ef) != (w, h, full))
        {
            encoder = Some((make_encoder(full)?, w, h, full));
        }

        // Never encode a frame that can't be sent: dropping an encoded frame breaks the
        // reference chain for every frame after it.
        if server.should_backpressure() {
            continue;
        }
        scene.tick();
        scene.dirty.clear();
        let (enc, _, _, _) = encoder.as_mut().expect("just created");
        let region = Avc420Region {
            left: 0,
            top: 0,
            right: w - 1,
            bottom: h - 1,
            quantization_parameter: 22,
            quality: 100,
        };
        let (id, _, _) = surface.expect("surface ready");
        let ts = started.elapsed().as_millis() as u32;
        let regions = [region];
        let sent = if full {
            let (uw, uh) = (usize::from(w), usize::from(h));
            let padded = (uw.div_ceil(16) * 16, uh.div_ceil(16) * 16);
            let stride = usize::from(scene.width) * 4;
            let views = avc444_views(&scene.pixels, stride, (uw, uh), padded);
            let main = framed(enc.encode(&views.main)?.to_vec(), annex_b);
            let auxiliary = framed(enc.encode(&views.auxiliary)?.to_vec(), annex_b);
            server.send_avc444_frame(id, &main, &regions, Some(&auxiliary), Some(&regions), ts)
        } else {
            let yuv = YUVBuffer::from_rgb8_source(BgraSliceU8::new(
                &scene.pixels[..usize::from(w) * usize::from(h) * 4],
                (usize::from(w), usize::from(h)),
            ));
            let avc = framed(enc.encode(&yuv)?.to_vec(), annex_b);
            server.send_avc420_frame(id, &avc, &regions, ts)
        };
        if sent.is_none() {
            enc.force_intra_frame();
            continue;
        }
        let Some(channel_id) = server.channel_id() else {
            continue;
        };
        let messages = ironrdp_dvc::encode_dvc_messages(
            channel_id,
            server.drain_output(),
            ironrdp_svc::ChannelFlags::empty(),
        )?;
        let _ = sender.send(ServerEvent::Egfx(EgfxServerMessage::SendMessages {
            messages,
        }));
    }
}

fn arg(name: &str) -> Option<String> {
    let args: Vec<String> = std::env::args().collect();
    args.iter()
        .position(|a| a == name)
        .and_then(|i| args.get(i + 1).cloned())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> anyhow::Result<()> {
    let port: u16 = arg("--port")
        .map_or(Ok(3390), |p| p.parse())
        .context("--port")?;
    let user = arg("--user").unwrap_or_else(|| "test".to_owned());
    let _ = rustls::crypto::ring::default_provider().install_default();
    let pass = arg("--pass").unwrap_or_else(|| "test".to_owned());

    let dir = std::env::temp_dir().join(format!("relay-test-server-{}", std::process::id()));
    std::fs::create_dir_all(&dir)?;
    let certified =
        rcgen::generate_simple_self_signed(vec!["localhost".to_owned(), "127.0.0.1".to_owned()])?;
    let cert_path = dir.join("cert.pem");
    let key_path = dir.join("key.pem");
    std::fs::write(&cert_path, certified.cert.pem())?;
    std::fs::write(&key_path, certified.signing_key.serialize_pem())?;
    let identity = TlsIdentityCtx::init_from_paths(&cert_path, &key_path)?;
    let acceptor = identity.make_acceptor()?;

    let handler = Handler {
        scene: Arc::new(Mutex::new(Scene::new(1280, 800))),
        wake: Arc::new(Notify::new()),
        gfx_streaming: Arc::new(AtomicBool::new(false)),
    };

    let full = std::env::args().any(|a| a == "--gfx444");
    let annex_b = std::env::args().any(|a| a == "--annex-b");
    let gfx = (full || std::env::args().any(|a| a == "--gfx")).then(GfxFactory::default);
    if let Some(factory) = &gfx {
        let (factory, handler) = (factory.clone(), handler.clone());
        tokio::spawn(async move {
            if let Err(e) = stream_gfx(factory, handler, full, annex_b).await {
                eprintln!("gfx streaming stopped: {e:#}");
            }
        });
    }

    let mut server = RdpServer::builder()
        .with_addr(([127, 0, 0, 1], port))
        .with_hybrid(acceptor, identity.pub_key)
        .with_input_handler(handler.clone())
        .with_display_handler(handler)
        .with_honor_client_desktop_size(true)
        .with_gfx_factory(gfx.map(|f| Box::new(f) as Box<dyn GfxServerFactory>))
        .build();
    server.set_credentials(Some(Credentials {
        username: user.clone(),
        password: pass,
        domain: None,
    }));

    println!("test server on 127.0.0.1:{port} (user {user})");
    server.run().await
}
