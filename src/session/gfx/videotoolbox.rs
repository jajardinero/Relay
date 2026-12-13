//! Hardware H.264 decoding on macOS through VideoToolbox.
//!
//! The decoder takes the same Annex B access units as the VA-API bridge and gives back one
//! NV12 picture (a `CVPixelBuffer`) per RDP frame, which [`crate::gpu`] uploads and converts
//! to RGB on the GPU. Decoding is synchronous: RDP applies every picture to the PDU that
//! carried it, so a frame may never be delayed or reordered.
//!
//! Colour metadata is read from the SPS exactly as FFmpeg reports it on Linux (matrix
//! coefficients, video full range flag, chroma sample location), so both platforms convert
//! identically. An unspecified range means full range, as RDP's defaults are full-range BT.709.

use std::ffi::c_void;
use std::ptr::{self, NonNull};

use anyhow::{Context, bail, ensure};
use parking_lot::Mutex;

/// How logs and the session bar's details name this decoder.
pub const NAME: &str = hardware_decoder!();

/// What the GPU needs to know about a decoded picture.
#[derive(Debug, Default, Clone, Copy)]
pub struct Description {
    /// The visible picture.
    pub width: u32,
    pub height: u32,
    /// AVColorSpace (the H.264 `matrix_coefficients` code; 2 when unspecified).
    pub colorspace: i32,
    /// 1 unless the stream says it uses video (limited) range.
    pub full_range: i32,
    /// AVChromaLocation (`chroma_sample_loc_type_top_field + 1`).
    pub chroma_location: i32,
}

/// One decoded picture, kept alive until the GPU has finished reading it.
pub struct HardwareFrame {
    buffer: NonNull<c_void>,
    pub desc: Description,
}
// SAFETY: a retained CVPixelBuffer, never written after decoding. CoreVideo's retain counts are
// atomic, so the frame can be released from any thread.
unsafe impl Send for HardwareFrame {}
// SAFETY: as above; shared owners only lock it read-only.
unsafe impl Sync for HardwareFrame {}

impl HardwareFrame {
    /// Borrows the bi-planar 4:2:0 planes (luma, then interleaved chroma) for reading.
    pub fn planes(&self) -> anyhow::Result<LockedPlanes<'_>> {
        let buffer = self.buffer.as_ptr();
        // SAFETY: a valid pixel buffer; read-only locks may nest and are undone in Drop.
        let status = unsafe { CVPixelBufferLockBaseAddress(buffer, LOCK_READ_ONLY) };
        ensure!(status == 0, "CVPixelBuffer lock failed ({status})");
        let locked = LockedPlanes { frame: self };
        // SAFETY: a locked pixel buffer.
        let count = unsafe { CVPixelBufferGetPlaneCount(buffer) };
        ensure!(count == 2, "VideoToolbox picture has {count} planes, not 2");
        Ok(locked)
    }
}

impl Drop for HardwareFrame {
    fn drop(&mut self) {
        // SAFETY: retained once in the output callback, released exactly once here.
        unsafe { CFRelease(self.buffer.as_ptr()) };
    }
}

/// A pixel buffer's planes while it is locked for reading.
pub struct LockedPlanes<'a> {
    frame: &'a HardwareFrame,
}

/// One plane of a locked picture.
pub struct Plane<'a> {
    pub data: &'a [u8],
    pub width: u32,
    pub height: u32,
    pub bytes_per_row: u32,
}

impl LockedPlanes<'_> {
    pub fn plane(&self, index: usize) -> anyhow::Result<Plane<'_>> {
        let buffer = self.frame.buffer.as_ptr();
        // SAFETY: the buffer is locked and has two planes (checked in `planes`).
        let (base, width, height, stride) = unsafe {
            (
                CVPixelBufferGetBaseAddressOfPlane(buffer, index),
                CVPixelBufferGetWidthOfPlane(buffer, index),
                CVPixelBufferGetHeightOfPlane(buffer, index),
                CVPixelBufferGetBytesPerRowOfPlane(buffer, index),
            )
        };
        ensure!(!base.is_null(), "VideoToolbox plane {index} has no memory");
        let bytes_per_pixel = if index == 0 { 1 } else { 2 };
        ensure!(
            width > 0 && height > 0 && width <= 8192 && height <= 8192,
            "invalid VideoToolbox plane size {width}x{height}"
        );
        ensure!(
            stride >= width * bytes_per_pixel,
            "invalid VideoToolbox plane stride"
        );
        // SAFETY: CoreVideo guarantees `height` rows of `stride` bytes at `base` while locked,
        // and the slice can't outlive the lock (it borrows `self`).
        let data = unsafe { std::slice::from_raw_parts(base.cast::<u8>(), stride * height) };
        Ok(Plane {
            data,
            width: width as u32,
            height: height as u32,
            bytes_per_row: u32::try_from(stride)?,
        })
    }
}

impl Drop for LockedPlanes<'_> {
    fn drop(&mut self) {
        // SAFETY: balances the lock taken in `HardwareFrame::planes`.
        unsafe { CVPixelBufferUnlockBaseAddress(self.frame.buffer.as_ptr(), LOCK_READ_ONLY) };
    }
}

/// Whether this Mac decodes H.264 in hardware (every Apple Silicon Mac does).
pub fn hardware_supported() -> bool {
    // SAFETY: a pure query.
    unsafe { VTIsHardwareDecodeSupported(CODEC_H264) != 0 }
}

/// Where the output callback leaves the picture for the decode call that's waiting for it.
#[derive(Default)]
struct Slot {
    status: i32,
    image: Option<NonNull<c_void>>,
    pictures: u32,
}

/// One VideoToolbox session, recreated whenever the stream's parameter sets change.
pub struct Decoder {
    session: *mut c_void,
    format: *const c_void,
    sps: Vec<u8>,
    pps: Vec<u8>,
    color: Color,
    /// Boxed so the callback's pointer to it stays valid when the decoder moves.
    slot: Box<Mutex<Slot>>,
    sample: Vec<u8>,
}
// SAFETY: the session and format are owned exclusively and only used through `&mut self`;
// the callback runs before `decode` returns and only touches the mutex-guarded slot.
unsafe impl Send for Decoder {}

impl Decoder {
    pub fn new() -> anyhow::Result<Self> {
        ensure!(
            hardware_supported(),
            "this Mac has no VideoToolbox hardware H.264 decoder"
        );
        Ok(Self {
            session: ptr::null_mut(),
            format: ptr::null(),
            sps: Vec::new(),
            pps: Vec::new(),
            color: Color::default(),
            slot: Box::default(),
            sample: Vec::new(),
        })
    }

    /// Decodes one Annex B access unit. `None` when it held only parameter sets.
    pub fn decode(&mut self, annex_b: &[u8]) -> anyhow::Result<Option<HardwareFrame>> {
        let mut sps = None;
        let mut pps = None;
        self.sample.clear();
        for nal in nal_units(annex_b) {
            match nal[0] & 0x1f {
                7 => sps = Some(nal),
                8 => pps = Some(nal),
                // Access unit delimiters, end of sequence/stream and filler data carry nothing
                // a decoder of one access unit needs.
                9..=12 => {}
                _ => {
                    let len = u32::try_from(nal.len()).context("H.264 NAL too large")?;
                    self.sample.extend_from_slice(&len.to_be_bytes());
                    self.sample.extend_from_slice(nal);
                }
            }
        }
        if sps.is_some() || pps.is_some() {
            let sps = sps.unwrap_or(&self.sps).to_vec();
            let pps = pps.unwrap_or(&self.pps).to_vec();
            if !sps.is_empty() && !pps.is_empty() && (sps != self.sps || pps != self.pps) {
                self.reconfigure(sps, pps)?;
            }
        }
        if self.sample.is_empty() {
            return Ok(None);
        }
        ensure!(
            !self.session.is_null(),
            "H.264 picture before its parameter sets"
        );
        let frame = self.decode_sample()?;
        Ok(frame)
    }

    fn reconfigure(&mut self, sps: Vec<u8>, pps: Vec<u8>) -> anyhow::Result<()> {
        self.close();
        let color = sps_color(&sps).unwrap_or_else(|| {
            tracing::debug!("couldn't read the H.264 SPS colour description; using RDP defaults");
            Color::default()
        });

        let sets = [sps.as_ptr(), pps.as_ptr()];
        let sizes = [sps.len(), pps.len()];
        let mut format = ptr::null();
        // SAFETY: two valid parameter sets, outlived by this call.
        let status = unsafe {
            CMVideoFormatDescriptionCreateFromH264ParameterSets(
                ptr::null(),
                2,
                sets.as_ptr(),
                sizes.as_ptr(),
                4,
                &mut format,
            )
        };
        ensure!(
            status == 0 && !format.is_null(),
            "VideoToolbox rejected the H.264 parameter sets ({status})"
        );
        self.format = format;

        // SAFETY: CoreFoundation objects built from valid constants; each is released below,
        // after the session has copied what it needs.
        let status = unsafe {
            let hardware_keys =
                [kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder];
            let hardware_values = [kCFBooleanTrue];
            let specification = CFDictionaryCreate(
                ptr::null(),
                hardware_keys.as_ptr(),
                hardware_values.as_ptr(),
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            // Either 8-bit bi-planar 4:2:0 layout, whichever the decoder produces natively, so
            // VideoToolbox never converts the samples; the shader applies the stream's range.
            let formats = [PIXEL_FORMAT_420V, PIXEL_FORMAT_420F].map(|format: i32| {
                CFNumberCreate(
                    ptr::null(),
                    NUMBER_SINT32,
                    (&raw const format).cast::<c_void>(),
                )
            });
            let format_array = CFArrayCreate(
                ptr::null(),
                formats.as_ptr(),
                formats.len() as isize,
                &raw const kCFTypeArrayCallBacks,
            );
            let attribute_keys = [kCVPixelBufferPixelFormatTypeKey];
            let attribute_values = [format_array];
            let attributes = CFDictionaryCreate(
                ptr::null(),
                attribute_keys.as_ptr(),
                attribute_values.as_ptr(),
                1,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            let callback = OutputCallback {
                callback: output_callback,
                refcon: ptr::from_ref::<Mutex<Slot>>(&self.slot).cast_mut().cast(),
            };
            let mut session = ptr::null_mut();
            let status = VTDecompressionSessionCreate(
                ptr::null(),
                self.format,
                specification,
                attributes,
                &callback,
                &mut session,
            );
            for object in formats {
                CFRelease(object);
            }
            CFRelease(format_array);
            CFRelease(attributes);
            CFRelease(specification);
            self.session = session;
            status
        };
        ensure!(
            status == 0 && !self.session.is_null(),
            "VideoToolbox couldn't open a hardware H.264 session ({status})"
        );
        tracing::debug!(?color, "VideoToolbox H.264 session ready");
        self.sps = sps;
        self.pps = pps;
        self.color = color;
        Ok(())
    }

    fn decode_sample(&mut self) -> anyhow::Result<Option<HardwareFrame>> {
        *self.slot.lock() = Slot::default();
        let len = self.sample.len();
        // SAFETY: CoreMedia copies the sample into a block it allocates; every object made
        // here is released before returning. The decode is synchronous (no asynchronous flag)
        // and waited for, so the callback has run before the slot is read.
        let status = unsafe {
            let mut block = ptr::null_mut();
            let status = CMBlockBufferCreateWithMemoryBlock(
                ptr::null(),
                ptr::null_mut(),
                len,
                ptr::null(),
                ptr::null(),
                0,
                len,
                BLOCK_BUFFER_ASSURE_MEMORY_NOW,
                &mut block,
            );
            ensure!(status == 0, "CMBlockBuffer allocation failed ({status})");
            let status = CMBlockBufferReplaceDataBytes(self.sample.as_ptr().cast(), block, 0, len);
            if status != 0 {
                CFRelease(block);
                bail!("CMBlockBuffer copy failed ({status})");
            }
            let mut sample = ptr::null_mut();
            let sizes = [len];
            let status = CMSampleBufferCreateReady(
                ptr::null(),
                block,
                self.format,
                1,
                0,
                ptr::null(),
                1,
                sizes.as_ptr(),
                &mut sample,
            );
            CFRelease(block);
            ensure!(status == 0, "CMSampleBuffer creation failed ({status})");
            let mut flags = 0;
            let status = VTDecompressionSessionDecodeFrame(
                self.session,
                sample,
                0,
                ptr::null_mut(),
                &mut flags,
            );
            VTDecompressionSessionWaitForAsynchronousFrames(self.session);
            CFRelease(sample);
            status
        };
        let slot = std::mem::take(&mut *self.slot.lock());
        let image = slot.image.map(|buffer| HardwareFrame {
            buffer,
            desc: Description::default(),
        });
        ensure!(
            status == 0,
            "VideoToolbox couldn't decode the H.264 picture ({status})"
        );
        ensure!(
            slot.status == 0,
            "VideoToolbox couldn't decode the H.264 picture ({})",
            slot.status
        );
        ensure!(slot.pictures <= 1, "VideoToolbox returned several pictures");
        let Some(mut frame) = image else {
            return Ok(None);
        };
        let buffer = frame.buffer.as_ptr();
        // SAFETY: a valid pixel buffer retained by `frame`.
        let (format, width, height) = unsafe {
            (
                CVPixelBufferGetPixelFormatType(buffer),
                CVPixelBufferGetWidth(buffer),
                CVPixelBufferGetHeight(buffer),
            )
        };
        ensure!(
            format == PIXEL_FORMAT_420V as u32 || format == PIXEL_FORMAT_420F as u32,
            "VideoToolbox returned pixel format {format:#x}, not NV12"
        );
        ensure!(
            width > 0 && width <= 8192 && height > 0 && height <= 8192,
            "invalid hardware picture dimensions"
        );
        frame.desc = Description {
            width: width as u32,
            height: height as u32,
            colorspace: self.color.colorspace,
            full_range: i32::from(self.color.full_range),
            chroma_location: self.color.chroma_location,
        };
        Ok(Some(frame))
    }

    fn close(&mut self) {
        // SAFETY: owned objects, released once; the session is idle between decode calls.
        unsafe {
            if !self.session.is_null() {
                VTDecompressionSessionInvalidate(self.session);
                CFRelease(self.session);
                self.session = ptr::null_mut();
            }
            if !self.format.is_null() {
                CFRelease(self.format);
                self.format = ptr::null();
            }
        }
        self.sps.clear();
        self.pps.clear();
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        self.close();
    }
}

extern "C" fn output_callback(
    refcon: *mut c_void,
    _frame: *mut c_void,
    status: i32,
    _flags: u32,
    image: *mut c_void,
    _pts: CMTime,
    _duration: CMTime,
) {
    // SAFETY: `refcon` is the decoder's boxed slot, alive for as long as its session.
    let slot = unsafe { &*refcon.cast::<Mutex<Slot>>() };
    let mut slot = slot.lock();
    if status != 0 {
        slot.status = status;
    }
    if let Some(image) = NonNull::new(image) {
        slot.pictures += 1;
        // SAFETY: VideoToolbox only lends the buffer for the callback; keep our own reference.
        unsafe { CFRetain(image.as_ptr()) };
        if let Some(previous) = slot.image.replace(image) {
            // SAFETY: retained above on an earlier call.
            unsafe { CFRelease(previous.as_ptr()) };
        }
    }
}

/// The NAL units of an Annex B stream, without start codes or trailing zero bytes.
fn nal_units(stream: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut starts = Vec::new();
    let mut i = 0;
    while i + 3 <= stream.len() {
        if stream[i] == 0 && stream[i + 1] == 0 && stream[i + 2] == 1 {
            starts.push(i + 3);
            i += 3;
        } else {
            i += 1;
        }
    }
    let ends: Vec<usize> = starts
        .iter()
        .skip(1)
        .map(|&next| next - 3)
        .chain(std::iter::once(stream.len()))
        .collect();
    starts
        .into_iter()
        .zip(ends)
        .filter_map(move |(start, end)| {
            let mut nal = &stream[start..end.max(start)];
            while let [rest @ .., 0] = nal {
                nal = rest;
            }
            (!nal.is_empty()).then_some(nal)
        })
}

/// The colour description of a sequence, as FFmpeg reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Color {
    colorspace: i32,
    full_range: bool,
    chroma_location: i32,
}

impl Default for Color {
    /// No VUI: unspecified matrix, full range (RDP's default) and left chroma siting (H.264's).
    fn default() -> Self {
        Self {
            colorspace: 2,
            full_range: true,
            chroma_location: 1,
        }
    }
}

/// Reads the colour description from an SPS NAL unit (header byte included).
fn sps_color(nal: &[u8]) -> Option<Color> {
    let rbsp = unescape(nal.get(1..)?);
    let mut bits = Bits::new(&rbsp);
    let profile = bits.read(8)?;
    bits.read(16)?; // constraint flags, level_idc
    bits.ue()?; // seq_parameter_set_id
    if matches!(
        profile,
        100 | 110 | 122 | 244 | 44 | 83 | 86 | 118 | 128 | 138 | 139 | 134 | 135
    ) {
        let chroma_format = bits.ue()?;
        if chroma_format == 3 {
            bits.read(1)?; // separate_colour_plane_flag
        }
        bits.ue()?; // bit_depth_luma_minus8
        bits.ue()?; // bit_depth_chroma_minus8
        bits.read(1)?; // qpprime_y_zero_transform_bypass_flag
        if bits.read(1)? == 1 {
            let lists = if chroma_format == 3 { 12 } else { 8 };
            for list in 0..lists {
                if bits.read(1)? == 1 {
                    let size = if list < 6 { 16 } else { 64 };
                    let (mut last, mut next) = (8i64, 8i64);
                    for _ in 0..size {
                        if next != 0 {
                            next = (last + bits.se()? + 256).rem_euclid(256);
                        }
                        if next != 0 {
                            last = next;
                        }
                    }
                }
            }
        }
    }
    bits.ue()?; // log2_max_frame_num_minus4
    match bits.ue()? {
        0 => {
            bits.ue()?; // log2_max_pic_order_cnt_lsb_minus4
        }
        1 => {
            bits.read(1)?;
            bits.se()?;
            bits.se()?;
            for _ in 0..bits.ue()?.min(255) {
                bits.se()?;
            }
        }
        _ => {}
    }
    bits.ue()?; // max_num_ref_frames
    bits.read(1)?; // gaps_in_frame_num_value_allowed_flag
    bits.ue()?; // pic_width_in_mbs_minus1
    bits.ue()?; // pic_height_in_map_units_minus1
    if bits.read(1)? == 0 {
        bits.read(1)?; // mb_adaptive_frame_field_flag
    }
    bits.read(1)?; // direct_8x8_inference_flag
    if bits.read(1)? == 1 {
        for _ in 0..4 {
            bits.ue()?; // frame_crop_*_offset
        }
    }
    let mut color = Color::default();
    if bits.read(1)? == 0 {
        return Some(color);
    }
    if bits.read(1)? == 1 && bits.read(8)? == 255 {
        bits.read(32)?; // sar_width, sar_height
    }
    if bits.read(1)? == 1 {
        bits.read(1)?; // overscan_appropriate_flag
    }
    if bits.read(1)? == 1 {
        bits.read(3)?; // video_format
        color.full_range = bits.read(1)? == 1;
        if bits.read(1)? == 1 {
            bits.read(16)?; // colour_primaries, transfer_characteristics
            color.colorspace = bits.read(8)? as i32;
        }
    }
    if bits.read(1)? == 1 {
        let top = bits.ue()?;
        bits.ue()?;
        color.chroma_location = if top <= 5 { top as i32 + 1 } else { 0 };
    }
    Some(color)
}

/// Removes emulation prevention bytes (`00 00 03` → `00 00`).
fn unescape(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut zeros = 0;
    for &byte in data {
        if zeros >= 2 && byte == 3 {
            zeros = 0;
            continue;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        out.push(byte);
    }
    out
}

struct Bits<'a> {
    data: &'a [u8],
    position: usize,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, position: 0 }
    }

    fn read(&mut self, count: u32) -> Option<u32> {
        let mut value = 0u32;
        for _ in 0..count {
            let byte = *self.data.get(self.position / 8)?;
            let bit = (byte >> (7 - self.position % 8)) & 1;
            value = (value << 1) | u32::from(bit);
            self.position += 1;
        }
        Some(value)
    }

    /// Unsigned Exp-Golomb.
    fn ue(&mut self) -> Option<u32> {
        let mut zeros = 0;
        while self.read(1)? == 0 {
            zeros += 1;
            if zeros > 31 {
                return None;
            }
        }
        Some(((1u64 << zeros) - 1 + u64::from(self.read(zeros)?)) as u32)
    }

    /// Signed Exp-Golomb.
    fn se(&mut self) -> Option<i64> {
        let code = i64::from(self.ue()?);
        Some(if code % 2 == 1 {
            (code + 1) / 2
        } else {
            -(code / 2)
        })
    }
}

// --- VideoToolbox, CoreMedia, CoreVideo and CoreFoundation ---

const CODEC_H264: u32 = u32::from_be_bytes(*b"avc1");
const PIXEL_FORMAT_420V: i32 = i32::from_be_bytes(*b"420v");
const PIXEL_FORMAT_420F: i32 = i32::from_be_bytes(*b"420f");
const NUMBER_SINT32: isize = 3;
const BLOCK_BUFFER_ASSURE_MEMORY_NOW: u32 = 1;
const LOCK_READ_ONLY: u64 = 1;

#[repr(C)]
#[derive(Clone, Copy)]
struct CMTime {
    value: i64,
    timescale: i32,
    flags: u32,
    epoch: i64,
}

#[repr(C)]
struct OutputCallback {
    callback: extern "C" fn(*mut c_void, *mut c_void, i32, u32, *mut c_void, CMTime, CMTime),
    refcon: *mut c_void,
}

/// CoreFoundation's callback tables, only ever passed by address.
#[repr(C)]
struct CallBacks {
    _private: [u8; 0],
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: CallBacks;
    static kCFTypeDictionaryValueCallBacks: CallBacks;
    static kCFTypeArrayCallBacks: CallBacks;
    static kCFBooleanTrue: *const c_void;

    fn CFRetain(object: *const c_void) -> *const c_void;
    fn CFRelease(object: *const c_void);
    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const *const c_void,
        values: *const *const c_void,
        count: isize,
        key_callbacks: *const CallBacks,
        value_callbacks: *const CallBacks,
    ) -> *const c_void;
    fn CFArrayCreate(
        allocator: *const c_void,
        values: *const *const c_void,
        count: isize,
        callbacks: *const CallBacks,
    ) -> *const c_void;
    fn CFNumberCreate(allocator: *const c_void, kind: isize, value: *const c_void)
    -> *const c_void;
}

#[link(name = "CoreMedia", kind = "framework")]
unsafe extern "C" {
    fn CMVideoFormatDescriptionCreateFromH264ParameterSets(
        allocator: *const c_void,
        count: usize,
        pointers: *const *const u8,
        sizes: *const usize,
        nal_length_size: i32,
        format: *mut *const c_void,
    ) -> i32;
    fn CMBlockBufferCreateWithMemoryBlock(
        structure_allocator: *const c_void,
        memory: *mut c_void,
        block_length: usize,
        block_allocator: *const c_void,
        custom_source: *const c_void,
        offset: usize,
        data_length: usize,
        flags: u32,
        block: *mut *mut c_void,
    ) -> i32;
    fn CMBlockBufferReplaceDataBytes(
        source: *const c_void,
        block: *mut c_void,
        offset: usize,
        length: usize,
    ) -> i32;
    fn CMSampleBufferCreateReady(
        allocator: *const c_void,
        data: *mut c_void,
        format: *const c_void,
        samples: isize,
        timing_entries: isize,
        timing: *const c_void,
        size_entries: isize,
        sizes: *const usize,
        sample: *mut *mut c_void,
    ) -> i32;
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVPixelBufferPixelFormatTypeKey: *const c_void;

    fn CVPixelBufferGetPixelFormatType(buffer: *mut c_void) -> u32;
    fn CVPixelBufferGetWidth(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetHeight(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetPlaneCount(buffer: *mut c_void) -> usize;
    fn CVPixelBufferGetWidthOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferGetHeightOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferGetBytesPerRowOfPlane(buffer: *mut c_void, plane: usize) -> usize;
    fn CVPixelBufferGetBaseAddressOfPlane(buffer: *mut c_void, plane: usize) -> *mut c_void;
    fn CVPixelBufferLockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buffer: *mut c_void, flags: u64) -> i32;
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    static kVTVideoDecoderSpecification_RequireHardwareAcceleratedVideoDecoder: *const c_void;

    fn VTIsHardwareDecodeSupported(codec: u32) -> u8;
    fn VTDecompressionSessionCreate(
        allocator: *const c_void,
        format: *const c_void,
        decoder_specification: *const c_void,
        image_attributes: *const c_void,
        callback: *const OutputCallback,
        session: *mut *mut c_void,
    ) -> i32;
    fn VTDecompressionSessionDecodeFrame(
        session: *mut c_void,
        sample: *mut c_void,
        flags: u32,
        frame_refcon: *mut c_void,
        info: *mut u32,
    ) -> i32;
    fn VTDecompressionSessionWaitForAsynchronousFrames(session: *mut c_void) -> i32;
    fn VTDecompressionSessionInvalidate(session: *mut c_void);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_annex_b_into_nal_units() {
        let stream = [
            0, 0, 0, 1, 0x67, 1, 2, 0, 0, 1, 0x68, 3, 0, 0, 0, 0, 1, 0x65, 4,
        ];
        let nals: Vec<_> = nal_units(&stream).collect();
        assert_eq!(nals, [&[0x67, 1, 2][..], &[0x68, 3], &[0x65, 4]]);
    }

    #[test]
    fn removes_emulation_prevention() {
        assert_eq!(unescape(&[0, 0, 3, 1, 0, 0, 3, 0]), [0, 0, 1, 0, 0, 0]);
    }

    /// A Baseline SPS without VUI, and the same with BT.601 limited range and a colour
    /// description (as OpenH264 writes with `VuiConfig::bt601()`).
    #[test]
    fn reads_sps_colour_description() {
        // profile 66, level 30, sps_id 0, log2_max_frame_num 4, poc type 2, 1 ref frame,
        // 4x4 MBs, frame_mbs_only, direct_8x8, no cropping, no VUI.
        let mut bits = BitWriter::default();
        bits.put(66, 8);
        bits.put(0, 8);
        bits.put(30, 8);
        bits.ue(0);
        bits.ue(0);
        bits.ue(2);
        bits.ue(1);
        bits.put(0, 1);
        bits.ue(3);
        bits.ue(3);
        bits.put(1, 1);
        bits.put(1, 1);
        bits.put(0, 1);
        let mut plain = bits.clone();
        plain.put(0, 1);
        assert_eq!(sps_color(&plain.nal()), Some(Color::default()));

        bits.put(1, 1); // vui_parameters_present_flag
        bits.put(0, 1); // aspect_ratio_info_present_flag
        bits.put(0, 1); // overscan_info_present_flag
        bits.put(1, 1); // video_signal_type_present_flag
        bits.put(5, 3);
        bits.put(0, 1); // limited range
        bits.put(1, 1);
        bits.put(6, 8);
        bits.put(6, 8);
        bits.put(6, 8); // SMPTE 170M
        bits.put(1, 1); // chroma_loc_info_present_flag
        bits.ue(2);
        bits.ue(2);
        assert_eq!(
            sps_color(&bits.nal()),
            Some(Color {
                colorspace: 6,
                full_range: false,
                chroma_location: 3,
            })
        );
    }

    #[derive(Default, Clone)]
    struct BitWriter {
        bits: Vec<bool>,
    }

    impl BitWriter {
        fn put(&mut self, value: u32, count: u32) {
            for i in (0..count).rev() {
                self.bits.push((value >> i) & 1 == 1);
            }
        }
        fn ue(&mut self, value: u32) {
            let code = value + 1;
            let len = 32 - code.leading_zeros();
            self.put(0, len - 1);
            self.put(code, len);
        }
        fn nal(&self) -> Vec<u8> {
            let mut bits = self.bits.clone();
            bits.push(true); // rbsp_stop_one_bit
            while !bits.len().is_multiple_of(8) {
                bits.push(false);
            }
            let mut out = vec![0x67];
            out.extend(bits.chunks(8).map(|byte| {
                byte.iter()
                    .fold(0u8, |acc, &bit| (acc << 1) | u8::from(bit))
            }));
            out
        }
    }

    #[test]
    #[ignore = "requires a Mac with VideoToolbox and Homebrew's OpenH264"]
    fn decodes_openh264_stream() {
        use openh264::encoder::{Encoder, EncoderConfig};
        use openh264::formats::YUVBuffer;
        let library = crate::session::gfx::h264::locate().unwrap();
        // SAFETY: the OpenH264 2.x ABI the bindings were generated for (soname 8).
        let api = unsafe { openh264::OpenH264API::from_blob_path_unchecked(&library) }.unwrap();
        let mut encoder = Encoder::with_api_config(api, EncoderConfig::new()).unwrap();
        let mut decoder = Decoder::new().unwrap();
        let (width, height) = (128usize, 96usize);
        for index in 0..4u8 {
            let mut data = vec![128u8; width * height * 3 / 2];
            data[..width * height].fill(16 + index * 40);
            let packet = encoder
                .encode(&YUVBuffer::from_vec(data, width, height))
                .unwrap()
                .to_vec();
            let mut annex_b = Vec::new();
            crate::session::gfx::nal::annex_b(&packet, &mut annex_b).unwrap();
            let frame = decoder
                .decode(&annex_b)
                .unwrap()
                .expect("one picture per frame");
            assert_eq!((frame.desc.width, frame.desc.height), (128, 96));
            let planes = frame.planes().unwrap();
            let luma = planes.plane(0).unwrap();
            let sample = luma.data[luma.bytes_per_row as usize * 40 + 60];
            let expected = 16 + index * 40;
            assert!(sample.abs_diff(expected) <= 3, "{sample} vs {expected}");
        }
    }
}
