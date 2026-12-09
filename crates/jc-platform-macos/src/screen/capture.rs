//! One screenshot of one display through ScreenCaptureKit (macOS 14 and later): its
//! shareable content names the display, `SCScreenshotManager` takes one image of it at the
//! display's size in pixels, and the image is drawn into an sRGB buffer of known layout for
//! [`super::image`] to encode. Never a stream; nothing is kept between calls.
//!
//! ScreenCaptureKit answers through completion handlers on its own queue. The calling
//! thread waits for the answer on a channel, at most [`WAIT`].

#![expect(
    unsafe_code,
    reason = "ScreenCaptureKit's methods and their completion handlers, and a Core Graphics \
              bitmap context drawing into a caller's buffer"
)]

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

use block2::RcBlock;
use jc_core::platform::PlatformError;
use objc2::AllocAnyThread as _;
use objc2_core_foundation::{CGPoint, CGRect, CGSize};
use objc2_core_graphics::{
    CGBitmapContextCreate, CGColorSpace, CGContext, CGDirectDisplayID, CGImage, CGImageAlphaInfo,
    CGImageByteOrderInfo, kCGColorSpaceSRGB,
};
use objc2_foundation::{NSArray, NSError};
use objc2_screen_capture_kit::{
    SCContentFilter, SCScreenshotManager, SCShareableContent, SCStreamConfiguration,
};

use super::layout::capture_error;

/// The longest the calling thread waits for ScreenCaptureKit.
const WAIT: Duration = Duration::from_secs(10);

/// The outcome a completion handler sends back: the image's RGBX pixels.
type Answer = Result<Vec<u8>, PlatformError>;

/// The display `id` as `width` by `height` pixels, red, green, blue and an unused byte each,
/// top row first.
///
/// # Errors
/// - [`PlatformError::Denied`] when macOS refuses the capture.
/// - [`PlatformError::Os`] when the display is gone, ScreenCaptureKit fails or doesn't
///   answer in time, or the pixels can't be drawn.
pub(super) fn grab(
    id: CGDirectDisplayID,
    width: usize,
    height: usize,
    len: usize,
) -> Result<Vec<u8>, PlatformError> {
    let (send, answer) = mpsc::channel::<Answer>();
    let on_content = RcBlock::new(
        move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: ScreenCaptureKit passes a live content object or null, and a live
            // error or null, for the duration of the call.
            let (content, error) = unsafe { (content.as_ref(), error.as_ref()) };
            match content {
                Some(content) => shoot(content, id, width, height, len, &send),
                None => {
                    let _ = send.send(Err(failure(error)));
                }
            }
        },
    );
    // SAFETY: the handler matches the method's block type, and the block is retained by
    // ScreenCaptureKit until it has been called.
    unsafe { SCShareableContent::getShareableContentWithCompletionHandler(&on_content) };
    match answer.recv_timeout(WAIT) {
        Ok(answer) => answer,
        Err(RecvTimeoutError::Timeout) => Err(PlatformError::Os {
            op: "ScreenCaptureKit",
            message: String::from("no screenshot within 10 seconds"),
        }),
        Err(RecvTimeoutError::Disconnected) => Err(PlatformError::Os {
            op: "ScreenCaptureKit",
            message: String::from("the capture ended without an answer"),
        }),
    }
}

/// From the shareable `content`, takes the screenshot of display `id` and sends its pixels,
/// or the failure, on `send`.
fn shoot(
    content: &SCShareableContent,
    id: CGDirectDisplayID,
    width: usize,
    height: usize,
    len: usize,
    send: &Sender<Answer>,
) {
    // SAFETY: `displays` and `displayID` are plain getters on live objects.
    let display = unsafe { content.displays() }
        .iter()
        .find(|d| unsafe { d.displayID() } == id);
    let Some(display) = display else {
        let _ = send.send(Err(PlatformError::Os {
            op: "ScreenCaptureKit",
            message: String::from("no display covers that monitor any more"),
        }));
        return;
    };
    // SAFETY: an empty array of windows to leave out, and a live display.
    let filter = unsafe {
        SCContentFilter::initWithDisplay_excludingWindows(
            SCContentFilter::alloc(),
            &display,
            &NSArray::new(),
        )
    };
    // SAFETY: a new configuration, set before it is used; the sizes are checked, far below
    // what ScreenCaptureKit takes.
    let config = unsafe {
        let config = SCStreamConfiguration::new();
        config.setWidth(width);
        config.setHeight(height);
        config.setShowsCursor(false);
        config
    };
    let send = send.clone();
    let on_image = RcBlock::new(move |image: *mut CGImage, error: *mut NSError| {
        // SAFETY: ScreenCaptureKit passes a live image or null, and a live error or null,
        // for the duration of the call.
        let (image, error) = unsafe { (image.as_ref(), error.as_ref()) };
        let answer = match image {
            Some(image) => draw(image, width, height, len),
            None => Err(failure(error)),
        };
        let _ = send.send(answer);
    });
    // SAFETY: live filter and configuration, which the call retains, and a handler of the
    // method's block type, retained until called.
    unsafe {
        SCScreenshotManager::captureImageWithFilter_configuration_completionHandler(
            &filter,
            &config,
            Some(&on_image),
        );
    }
}

/// `image` drawn into a new `width` by `height` sRGB buffer of `len` bytes, 8 bits per
/// channel, red first and an unused fourth byte.
fn draw(image: &CGImage, width: usize, height: usize, len: usize) -> Answer {
    let failed = |what: &str| PlatformError::Os {
        op: "drawing the screenshot",
        message: String::from(what),
    };
    let mut rgbx = vec![0_u8; len];
    // SAFETY: `kCGColorSpaceSRGB` is a constant string Core Graphics defines, read only.
    let space = CGColorSpace::with_name(Some(unsafe { kCGColorSpaceSRGB }))
        .ok_or_else(|| failed("no sRGB colour space"))?;
    let info = CGImageAlphaInfo::NoneSkipLast.0 | CGImageByteOrderInfo::Order32Big.0;
    // SAFETY: `rgbx` holds `len` = width × height × 4 bytes, the rows of `width * 4` bytes the
    // context is told; it outlives the context, which is dropped below before `rgbx` is read.
    let context = unsafe {
        CGBitmapContextCreate(
            rgbx.as_mut_ptr().cast(),
            width,
            height,
            8,
            width * 4,
            Some(&space),
            info,
        )
    }
    .ok_or_else(|| failed("no bitmap context"))?;
    let rect = CGRect::new(
        CGPoint::new(0.0, 0.0),
        CGSize::new(width as f64, height as f64),
    );
    CGContext::draw_image(Some(&context), rect, Some(image));
    drop(context);
    Ok(rgbx)
}

/// The error for a completion handler that got no result, from the `NSError` it got.
fn failure(error: Option<&NSError>) -> PlatformError {
    match error {
        Some(error) => capture_error(error.code(), error.localizedDescription().to_string()),
        None => PlatformError::Os {
            op: "ScreenCaptureKit",
            message: String::from("no result and no error"),
        },
    }
}
