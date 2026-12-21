//! VideoToolbox, the Mac's hardware video engine: decoding frames and
//! scaling them to BGRA without the CPU touching the pixels until the
//! small, final picture is copied out.

use std::ffi::c_void;
use std::ptr;

use crate::{MediaError, Result, ffmpeg};
use ffmpeg::ffi;

type CFTypeRef = *const c_void;

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;
    fn CFDictionaryCreate(allocator: CFTypeRef, keys: *const CFTypeRef, values: *const CFTypeRef, count: isize, key_callbacks: *const c_void, value_callbacks: *const c_void) -> CFTypeRef;
    fn CFRelease(object: CFTypeRef);
}

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    static kCVPixelBufferIOSurfacePropertiesKey: CFTypeRef;
    static kCVImageBufferYCbCrMatrixKey: CFTypeRef;
    static kCVImageBufferYCbCrMatrix_ITU_R_601_4: CFTypeRef;
    static kCVImageBufferColorPrimariesKey: CFTypeRef;
    static kCVImageBufferTransferFunctionKey: CFTypeRef;
    fn CVPixelBufferCreate(allocator: CFTypeRef, width: usize, height: usize, format: u32, attributes: CFTypeRef, out: *mut CFTypeRef) -> i32;
    fn CVPixelBufferLockBaseAddress(buffer: CFTypeRef, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(buffer: CFTypeRef, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(buffer: CFTypeRef) -> *const u8;
    fn CVPixelBufferGetBytesPerRow(buffer: CFTypeRef) -> usize;
    fn CVBufferSetAttachment(buffer: CFTypeRef, key: CFTypeRef, value: CFTypeRef, mode: u32);
    fn CVBufferRemoveAttachment(buffer: CFTypeRef, key: CFTypeRef);
}

#[link(name = "VideoToolbox", kind = "framework")]
unsafe extern "C" {
    fn VTPixelTransferSessionCreate(allocator: CFTypeRef, out: *mut CFTypeRef) -> i32;
    fn VTPixelTransferSessionInvalidate(session: CFTypeRef);
    fn VTPixelTransferSessionTransferImage(session: CFTypeRef, source: CFTypeRef, destination: CFTypeRef) -> i32;
}

const BGRA: u32 = u32::from_be_bytes(*b"BGRA");
const READ_ONLY: u64 = 1;
const SHOULD_PROPAGATE: u32 = 1;

/// Asks `context` to decode in hardware. FFmpeg's default format choice
/// then picks VideoToolbox when it supports the stream.
pub(crate) fn attach(context: &mut ffmpeg::codec::context::Context) -> Result<()> {
    let mut device = ptr::null_mut();
    let status = unsafe { ffi::av_hwdevice_ctx_create(&mut device, ffi::AVHWDeviceType::AV_HWDEVICE_TYPE_VIDEOTOOLBOX, ptr::null(), ptr::null_mut(), 0) };
    if status < 0 {
        return Err(ffmpeg::Error::from(status).into());
    }
    // The context owns the reference from here on.
    unsafe { (*context.as_mut_ptr()).hw_device_ctx = device };
    Ok(())
}

/// Scales decoded hardware frames to BGRA of one size.
pub(crate) struct Converter {
    session: CFTypeRef,
    /// Reused for every frame; read back before the next conversion.
    output: CFTypeRef,
    width: usize,
    height: usize,
}

// Both objects are only used through `&mut self`.
unsafe impl Send for Converter {}

impl Converter {
    pub(crate) fn new(width: u32, height: u32) -> Result<Self> {
        let mut converter = Self { session: ptr::null(), output: ptr::null(), width: width as usize, height: height as usize };
        unsafe {
            check("create a pixel transfer session", VTPixelTransferSessionCreate(ptr::null(), &mut converter.session))?;
            // IOSurface-backed, so the hardware can write to it.
            let (keys, values) = (&raw const kCFTypeDictionaryKeyCallBacks, &raw const kCFTypeDictionaryValueCallBacks);
            let surface = CFDictionaryCreate(ptr::null(), ptr::null(), ptr::null(), 0, keys, values);
            let attributes = CFDictionaryCreate(ptr::null(), &kCVPixelBufferIOSurfacePropertiesKey, &surface, 1, keys, values);
            let status = CVPixelBufferCreate(ptr::null(), converter.width, converter.height, BGRA, attributes, &mut converter.output);
            CFRelease(attributes);
            CFRelease(surface);
            check("create a pixel buffer", status)?;
        }
        Ok(converter)
    }

    /// The picture in `frame` (format VIDEOTOOLBOX) as packed BGRA.
    pub(crate) fn convert(&mut self, frame: &ffmpeg::frame::Video) -> Result<Vec<u8>> {
        let row = self.width * 4;
        unsafe {
            // FFmpeg keeps the CVPixelBuffer in the fourth data pointer.
            let source = (*frame.as_ptr()).data[3] as CFTypeRef;
            if source.is_null() {
                return Err(MediaError::Decode("hardware frame has no pixel buffer".into()));
            }
            // Convert exactly as swscale does by default, and as the encoder
            // converts back: BT.601, with no gamut or transfer mapping.
            CVBufferSetAttachment(source, kCVImageBufferYCbCrMatrixKey, kCVImageBufferYCbCrMatrix_ITU_R_601_4, SHOULD_PROPAGATE);
            CVBufferRemoveAttachment(source, kCVImageBufferColorPrimariesKey);
            CVBufferRemoveAttachment(source, kCVImageBufferTransferFunctionKey);
            check("scale a frame", VTPixelTransferSessionTransferImage(self.session, source, self.output))?;
            check("read a frame", CVPixelBufferLockBaseAddress(self.output, READ_ONLY))?;
            let (base, stride) = (CVPixelBufferGetBaseAddress(self.output), CVPixelBufferGetBytesPerRow(self.output));
            let mut bgra = Vec::with_capacity(row * self.height);
            for y in 0..self.height {
                bgra.extend_from_slice(std::slice::from_raw_parts(base.add(y * stride), row));
            }
            CVPixelBufferUnlockBaseAddress(self.output, READ_ONLY);
            Ok(bgra)
        }
    }
}

impl Drop for Converter {
    fn drop(&mut self) {
        unsafe {
            if !self.session.is_null() {
                VTPixelTransferSessionInvalidate(self.session);
                CFRelease(self.session);
            }
            if !self.output.is_null() {
                CFRelease(self.output);
            }
        }
    }
}

fn check(what: &str, status: i32) -> Result<()> {
    if status == 0 { Ok(()) } else { Err(MediaError::Decode(format!("VideoToolbox couldn't {what} ({status})"))) }
}
