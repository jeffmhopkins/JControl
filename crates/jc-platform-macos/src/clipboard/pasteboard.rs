//! [`MacClipboard`]: the [`Clipboard`] on macOS, through the general `NSPasteboard`.
//!
//! Every call goes to `NSPasteboard.generalPasteboard`, which AppKit lets any thread use,
//! inside an autorelease pool of its own, since none of this crate's threads has one.

use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::JoinHandle;
use std::time::Duration;

use jc_core::platform::{Clipboard, ClipboardChanged, ClipboardContent, PlatformError, Sink};
use objc2::rc::{Retained, autoreleasepool};
use objc2::runtime::ProtocolObject;
use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardWriting};
use objc2_foundation::{NSArray, NSData, NSString, NSURL};

use super::change::ChangeFilter;
use super::convert;

/// How often the watcher reads the pasteboard's `changeCount`: often enough that a copy
/// followed at once by a move to another PC is already on its way, and cheap, since reading
/// the count reads no content.
const POLL: Duration = Duration::from_millis(250);

/// `NSPasteboardTypeString`: UTF-8 text.
const TEXT: &str = "public.utf8-plain-text";
/// `NSPasteboardTypePNG`.
const PNG: &str = "public.png";
/// `NSPasteboardTypeTIFF`, the type AppKit apps have always offered images in.
const TIFF: &str = "public.tiff";
/// `NSPasteboardTypeFileURL`: one file's URL, on each pasteboard item.
const FILE_URL: &str = "public.file-url";

/// The Mac's general pasteboard, text, images and files, implementing [`Clipboard`].
///
/// Dropping it stops its watcher thread.
#[derive(Debug)]
pub struct MacClipboard {
    /// Shared with the watcher, and held across each write, so the watcher never reads the
    /// count half way through one.
    filter: Arc<Mutex<ChangeFilter>>,
    watcher: Option<Watcher>,
}

impl MacClipboard {
    /// The general pasteboard. It needs no setup and no permission.
    #[must_use]
    pub fn new() -> Self {
        Self {
            filter: Arc::new(Mutex::new(ChangeFilter::new(change_count()))),
            watcher: None,
        }
    }

    /// Clears the pasteboard and has `place` write to it, with the watcher held off, then
    /// records the count the write left so it is never reported as a copy.
    fn write_with(
        &self,
        place: impl FnOnce(&NSPasteboard) -> bool,
        op: &'static str,
    ) -> Result<(), PlatformError> {
        let mut filter = lock(&self.filter);
        let placed = autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            pasteboard.clearContents();
            let placed = place(&pasteboard);
            // Even a write that failed part way changed the pasteboard, and that change is
            // this app's, never the user's.
            filter.wrote(pasteboard.changeCount());
            placed
        });
        if placed {
            Ok(())
        } else {
            Err(PlatformError::Os {
                op,
                message: String::from("the pasteboard refused the data"),
            })
        }
    }
}

impl Default for MacClipboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Clipboard for MacClipboard {
    /// Text first, since an app that copies text often adds a picture of it; then a PNG;
    /// then a TIFF, converted to PNG.
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        Ok(autoreleasepool(|_| {
            let pasteboard = NSPasteboard::generalPasteboard();
            if let Some(text) = pasteboard.stringForType(&uti(TEXT)) {
                return Some(ClipboardContent::Text(text.to_string()));
            }
            if let Some(png) = pasteboard.dataForType(&uti(PNG)).map(|data| data.to_vec())
                && convert::is_png(&png)
            {
                return Some(ClipboardContent::Png(png));
            }
            pasteboard
                .dataForType(&uti(TIFF))
                .and_then(|tiff| convert::tiff_to_png(&tiff.to_vec()))
                .map(ClipboardContent::Png)
        }))
    }

    /// Text as `public.utf8-plain-text`; an image as `public.png` only, which every current
    /// app reads.
    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        match content {
            ClipboardContent::Text(text) => self.write_with(
                |pasteboard| pasteboard.setString_forType(&NSString::from_str(text), &uti(TEXT)),
                "writing text to the pasteboard",
            ),
            ClipboardContent::Png(png) => {
                // Checked before clearing, so content that can't be written leaves the
                // pasteboard as it was.
                if !convert::is_png(png) {
                    return Err(PlatformError::Os {
                        op: "writing an image to the pasteboard",
                        message: String::from("it isn't a PNG"),
                    });
                }
                self.write_with(
                    |pasteboard| {
                        pasteboard.setData_forType(Some(&NSData::with_bytes(png)), &uti(PNG))
                    },
                    "writing an image to the pasteboard",
                )
            }
        }
    }

    /// The `public.file-url` of each pasteboard item that has one, as Finder puts copied
    /// files. A file reference URL is resolved by Foundation.
    fn read_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        Ok(autoreleasepool(|_| {
            let items = NSPasteboard::generalPasteboard().pasteboardItems()?;
            let paths: Vec<PathBuf> = items
                .iter()
                .filter_map(|item| item.stringForType(&uti(FILE_URL)))
                .filter_map(|url| path_of(&url.to_string()))
                .collect();
            (!paths.is_empty()).then_some(paths)
        }))
    }

    /// One pasteboard item per file, each holding its `public.file-url`, as Finder copies
    /// files. A paste in Finder copies them; macOS has no cut of files to confuse it with.
    fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        // Every path is checked before clearing, so a list that can't be written leaves the
        // pasteboard as it was.
        let urls = paths
            .iter()
            .map(|path| convert::file_url_of(path))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| PlatformError::Os {
                op: "writing files to the pasteboard",
                message: String::from("a path is relative or isn't UTF-8"),
            })?;
        self.write_with(
            |pasteboard| {
                let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = urls
                    .iter()
                    .map(|url| {
                        let item = NSPasteboardItem::new();
                        item.setString_forType(&NSString::from_str(url), &uti(FILE_URL));
                        ProtocolObject::from_retained(item)
                    })
                    .collect();
                pasteboard.writeObjects(&NSArray::from_retained_slice(&items))
            },
            "writing files to the pasteboard",
        )
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        self.watcher = None;
        lock(&self.filter).restart(change_count());
        let filter = Arc::clone(&self.filter);
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name(String::from("jc-mac-clipboard"))
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(POLL) {
                    let mut filter = lock(&filter);
                    if filter.observe(change_count()) {
                        sink.push(ClipboardChanged);
                    }
                }
            })
            .map_err(|error| PlatformError::Os {
                op: "spawning the clipboard watcher",
                message: error.to_string(),
            })?;
        self.watcher = Some(Watcher {
            stop: Some(stop),
            thread: Some(thread),
        });
        Ok(())
    }
}

/// The watcher thread, stopped and joined on drop.
#[derive(Debug)]
struct Watcher {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Watcher {
    fn drop(&mut self) {
        // Dropping the sender ends the thread's wait at once.
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The filter, even if a thread panicked holding it: it holds two counts, never half
/// written.
fn lock(filter: &Mutex<ChangeFilter>) -> MutexGuard<'_, ChangeFilter> {
    filter.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The general pasteboard's `changeCount` now.
fn change_count() -> isize {
    autoreleasepool(|_| NSPasteboard::generalPasteboard().changeCount())
}

/// A pasteboard type by its uniform type identifier.
fn uti(identifier: &str) -> Retained<NSString> {
    NSString::from_str(identifier)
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
