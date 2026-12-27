//! The camera behind the pairing screen; what `Scan.kt` is on Android.

use eframe::egui::{Color32, ColorImage};
use objc2::{class, define_class, encode::{Encoding, RefEncode}, msg_send, rc::Retained, runtime::{AnyObject, Bool, NSObject}, ClassType};
use objc2_foundation::NSString;
use std::{cell::RefCell, ffi::c_void, sync::atomic::{AtomicU32, Ordering::Relaxed}};

#[repr(C)]
struct PixelBuffer {
    opaque: [u8; 0],
}
unsafe impl RefEncode for PixelBuffer {
    const ENCODING_REF: Encoding = Encoding::Pointer(&Encoding::Struct("__CVBuffer", &[]));
}

#[link(name = "AVFoundation", kind = "framework")]
#[link(name = "CoreMedia", kind = "framework")]
#[link(name = "CoreVideo", kind = "framework")]
#[link(name = "CoreImage", kind = "framework")]
extern "C" {
    fn CMSampleBufferGetImageBuffer(sample: *const c_void) -> *const PixelBuffer;
    fn CVPixelBufferLockBaseAddress(b: *const PixelBuffer, flags: u64) -> i32;
    fn CVPixelBufferUnlockBaseAddress(b: *const PixelBuffer, flags: u64) -> i32;
    fn CVPixelBufferGetBaseAddress(b: *const PixelBuffer) -> *const u8;
    fn CVPixelBufferGetBytesPerRow(b: *const PixelBuffer) -> usize;
    fn CVPixelBufferGetWidth(b: *const PixelBuffer) -> usize;
    fn CVPixelBufferGetHeight(b: *const PixelBuffer) -> usize;
    fn dispatch_queue_create(label: *const u8, attr: *const c_void) -> *mut AnyObject;
    fn dispatch_async(queue: *mut AnyObject, block: &block2::Block<dyn Fn()>);
}

type Obj = Retained<AnyObject>;

define_class!(
    #[unsafe(super(NSObject))]
    #[name = "SerafinScanner"]
    struct Reader;

    impl Reader {
        #[unsafe(method(captureOutput:didOutputSampleBuffer:fromConnection:))]
        fn frame(&self, _output: &AnyObject, sample: *const c_void, _connection: &AnyObject) {
            unsafe { show(sample) }
        }
    }
);

/// The middle square of a BGRA picture goes on screen, and every fifth is searched for a code.
unsafe fn show(sample: *const c_void) {
    static SEEN: AtomicU32 = AtomicU32::new(0);
    thread_local! {
        static DETECTOR: Option<Obj> = unsafe {
            msg_send![class!(CIDetector), detectorOfType: &*NSString::from_str("CIDetectorTypeQRCode"), context: None::<&AnyObject>, options: None::<&AnyObject>]
        };
    }
    let buffer = CMSampleBufferGetImageBuffer(sample);
    // 1 locks for reading only.
    if buffer.is_null() || CVPixelBufferLockBaseAddress(buffer, 1) != 0 {
        return;
    }
    let base = CVPixelBufferGetBaseAddress(buffer);
    let (w, h, stride) = (CVPixelBufferGetWidth(buffer), CVPixelBufferGetHeight(buffer), CVPixelBufferGetBytesPerRow(buffer));
    if !base.is_null() {
        let n = w.min(h);
        let (x, y) = ((w - n) / 2, (h - n) / 2);
        let mut px = Vec::with_capacity(n * n);
        for row in y..y + n {
            let line = std::slice::from_raw_parts(base.add(row * stride + x * 4), n * 4);
            px.extend(line.chunks_exact(4).map(|p| Color32::from_rgb(p[2], p[1], p[0])));
        }
        crate::phone::scan::picture(ColorImage::new([n, n], px));
    }
    CVPixelBufferUnlockBaseAddress(buffer, 1);
    if SEEN.fetch_add(1, Relaxed) % 5 == 0 {
        DETECTOR.with(|d| {
            let Some(d) = d else { return };
            let image: Option<Obj> = msg_send![class!(CIImage), imageWithCVPixelBuffer: buffer];
            let Some(image) = image else { return };
            let found: Obj = msg_send![&**d, featuresInImage: &*image];
            let count: usize = msg_send![&*found, count];
            for i in 0..count {
                let code: Obj = msg_send![&*found, objectAtIndex: i];
                let text: Option<Retained<NSString>> = msg_send![&*code, messageString];
                if let Some(text) = text {
                    crate::phone::scan::read(&text.to_string());
                }
            }
        });
    }
}

struct Camera {
    session: Obj,
    queue: *mut AnyObject,
    /// The output holds its delegate weakly.
    _reader: Retained<Reader>,
}

thread_local! {
    static CAMERA: RefCell<Option<Camera>> = const { RefCell::new(None) };
}

fn video() -> Retained<NSString> {
    // AVMediaTypeVideo.
    NSString::from_str("vide")
}

/// The states of `phone/scan.rs`: 0 waiting, 1 live, 3 blocked, 4 no camera. UI thread.
pub fn poll_scan(ask: bool) -> i32 {
    unsafe {
        // 0 not asked, 1 restricted, 2 denied, 3 allowed.
        let status: isize = msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: &*video()];
        match status {
            0 => {
                if ask {
                    let done = block2::RcBlock::new(|_: Bool| super::wake_ui());
                    let _: () = msg_send![class!(AVCaptureDevice), requestAccessForMediaType: &*video(), completionHandler: &*done];
                }
                0
            }
            2 => 3,
            3 => CAMERA.with_borrow_mut(|c| {
                if c.is_none() {
                    *c = start();
                }
                if c.is_some() { 1 } else { 4 }
            }),
            _ => 4,
        }
    }
}

unsafe fn start() -> Option<Camera> {
    let device: Option<Obj> = msg_send![class!(AVCaptureDevice), defaultDeviceWithMediaType: &*video()];
    let no_error: *mut *mut AnyObject = std::ptr::null_mut();
    let input: Option<Obj> = msg_send![class!(AVCaptureDeviceInput), deviceInputWithDevice: &*device?, error: no_error];
    let session: Obj = msg_send![class!(AVCaptureSession), new];
    // The music has the audio session; the camera is to leave it alone.
    let _: () = msg_send![&*session, setAutomaticallyConfiguresApplicationAudioSession: Bool::NO];
    let _: () = msg_send![&*session, setSessionPreset: &*NSString::from_str("AVCaptureSessionPreset640x480")];
    let input = input?;
    let _: () = msg_send![&*session, addInput: &*input];

    let output: Obj = msg_send![class!(AVCaptureVideoDataOutput), new];
    // kCVPixelBufferPixelFormatTypeKey: 'BGRA'.
    let format: Obj = msg_send![class!(NSNumber), numberWithUnsignedInt: u32::from_be_bytes(*b"BGRA")];
    let settings: Obj = msg_send![class!(NSDictionary), dictionaryWithObject: &*format, forKey: &*NSString::from_str("PixelFormatType")];
    let _: () = msg_send![&*output, setVideoSettings: &*settings];
    let queue = dispatch_queue_create(b"serafin.camera\0".as_ptr(), std::ptr::null());
    let reader: Retained<Reader> = msg_send![Reader::class(), new];
    let _: () = msg_send![&*output, setSampleBufferDelegate: &*reader, queue: queue];
    let _: () = msg_send![&*session, addOutput: &*output];

    // Turned the way the screen is; the two count their orientations alike.
    let connection: Option<Obj> = msg_send![&*output, connectionWithMediaType: &*video()];
    if let Some(connection) = connection {
        let app: Obj = msg_send![class!(UIApplication), sharedApplication];
        let orientation: isize = msg_send![&*app, statusBarOrientation];
        let _: () = msg_send![&*connection, setVideoOrientation: orientation.max(1)];
    }

    // Starting takes long enough to stall a frame.
    let s = session.clone();
    dispatch_async(queue, &block2::RcBlock::new(move || {
        let _: () = msg_send![&*s, startRunning];
    }));
    Some(Camera { session, queue, _reader: reader })
}

pub fn stop_scan() {
    if let Some(c) = CAMERA.take() {
        let s = c.session.clone();
        let stop = block2::RcBlock::new(move || {
            let _: () = unsafe { msg_send![&*s, stopRunning] };
        });
        unsafe { dispatch_async(c.queue, &stop) };
        // The reader stays until the camera has stopped calling it.
        std::mem::forget(c);
    }
}

pub fn open_app_settings() {
    super::open_url("app-settings:");
}
