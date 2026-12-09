//! [`MacDragDrop`]: the [`DragDrop`] on macOS, through the drag pasteboard.

#![expect(
    unsafe_code,
    reason = "reading AppKit's NSPasteboardNameDrag, an extern static"
)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use jc_core::platform::{DragDrop, PlatformError};
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSPasteboard, NSPasteboardNameDrag};
use objc2_core_graphics::{
    CGEvent, CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGMouseButton,
    CGPreflightPostEventAccess,
};
use objc2_foundation::{NSString, NSURL};

use super::Press;
use crate::clipboard::convert;

/// How often the watcher looks at the left button.
const LOOK_EVERY: Duration = Duration::from_millis(50);

/// `kVK_Escape`.
const ESCAPE: u16 = 0x35;

/// `public.file-url`.
const FILE_URL: &str = "public.file-url";

/// What [`PlatformError::Denied`] says when Escape can't be posted.
const NO_ACCESSIBILITY: &str = "JControl isn't allowed to control this Mac: turn it on in \
    System Settings › Privacy & Security › Accessibility";

/// The drag pasteboard.
fn drag_pasteboard() -> Retained<NSPasteboard> {
    // SAFETY: an AppKit constant, valid for the life of the process.
    let name = unsafe { NSPasteboardNameDrag };
    NSPasteboard::pasteboardWithName(name)
}

/// The drag pasteboard's change count now.
fn drag_count() -> isize {
    autoreleasepool(|_| drag_pasteboard().changeCount())
}

/// Whether the left button is held, on any device.
fn left_held() -> bool {
    CGEventSource::button_state(
        CGEventSourceStateID::CombinedSessionState,
        CGMouseButton::Left,
    )
}

/// The path a `public.file-url` names, resolving a file reference URL through Foundation.
fn path_of(url: &str) -> Option<PathBuf> {
    if !convert::is_file_reference_url(url) {
        return convert::path_of_file_url(url);
    }
    let path = NSURL::URLWithString(&NSString::from_str(url))?
        .filePathURL()?
        .path()?;
    Some(PathBuf::from(path.to_string()))
}

/// The files on the drag pasteboard: the `public.file-url` of each item that has one.
fn dragged_paths() -> Vec<PathBuf> {
    autoreleasepool(|_| {
        let Some(items) = drag_pasteboard().pasteboardItems() else {
            return Vec::new();
        };
        let kind = NSString::from_str(FILE_URL);
        items
            .iter()
            .filter_map(|item| item.stringForType(&kind))
            .filter_map(|url| path_of(&url.to_string()))
            .collect()
    })
}

/// The watcher thread, and how to stop it.
#[derive(Debug)]
struct Watcher {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// [`DragDrop`] on macOS: reads a drag's files from the drag pasteboard, and cancels the
/// drag with Escape.
///
/// A `jc-mac-drag` thread looks at the left button every 50 ms and notes the drag
/// pasteboard's change count as it goes down; it is stopped and joined on drop.
#[derive(Debug)]
pub struct MacDragDrop {
    press: Arc<Mutex<Press>>,
    _watcher: Watcher,
}

impl MacDragDrop {
    /// Starts the watcher.
    ///
    /// # Errors
    /// [`PlatformError::Os`] if the thread can't start.
    pub fn new() -> Result<Self, PlatformError> {
        let press = Arc::new(Mutex::new(Press::default()));
        let stop = Arc::new(AtomicBool::new(false));
        let (theirs, stopping) = (Arc::clone(&press), Arc::clone(&stop));
        let thread = std::thread::Builder::new()
            .name("jc-mac-drag".into())
            .spawn(move || {
                while !stopping.load(Ordering::Acquire) {
                    let held = left_held();
                    theirs
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .sample(held, drag_count);
                    std::thread::sleep(LOOK_EVERY);
                }
            })
            .map_err(|e| PlatformError::Os {
                op: "spawn",
                message: e.to_string(),
            })?;
        Ok(Self {
            press,
            _watcher: Watcher {
                stop,
                thread: Some(thread),
            },
        })
    }
}

impl DragDrop for MacDragDrop {
    /// The files on the drag pasteboard, when a drag started during the press now held.
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        let dragging = self
            .press
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .dragging(left_held(), drag_count());
        if !dragging {
            return Ok(None);
        }
        let paths = dragged_paths();
        Ok((!paths.is_empty()).then_some(paths))
    }

    /// Taps Escape from a private event source, which cancels the drag under way.
    ///
    /// # Errors
    /// [`PlatformError::Denied`] without Accessibility, which posting needs.
    fn end_drag(&mut self) -> Result<(), PlatformError> {
        if !CGPreflightPostEventAccess() {
            return Err(PlatformError::Denied(NO_ACCESSIBILITY));
        }
        let source = CGEventSource::new(CGEventSourceStateID::Private);
        for down in [true, false] {
            let event =
                CGEvent::new_keyboard_event(source.as_deref(), ESCAPE, down).ok_or_else(|| {
                    PlatformError::Os {
                        op: "CGEventCreateKeyboardEvent",
                        message: "no Escape event".into(),
                    }
                })?;
            CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        }
        Ok(())
    }
}
