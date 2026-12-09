//! [`MacDisplays`]: the monitor list from Core Graphics, and its changes.
//!
//! The active displays come from `CGGetActiveDisplayList`, each placed by
//! `CGDisplayBounds` and sized by `CGDisplayPixelsWide` and `CGDisplayPixelsHigh`
//! ([`crate::geometry`] turns those into pixels). A display's own name needs AppKit's
//! `NSScreen`, which runs on the main thread the menu bar app owns (M10-12), so a display is
//! named "Built-in Display" or "Display" with its place in the list until then.
//!
//! Changes are found by reading the list again every [`POLL`] on a thread of its own: a
//! display reconfiguration callback is delivered on a run loop, and this crate has none to
//! give it yet.

#![expect(
    unsafe_code,
    reason = "one Core Graphics call fills a caller's buffer: CGGetActiveDisplayList"
)]

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::JoinHandle;
use std::time::Duration;

use jc_core::msg::Monitors;
use jc_core::platform::{Displays, DisplaysChanged, PlatformError, Sink};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayIsBuiltin, CGDisplayMirrorsDisplay,
    CGDisplayPixelsHigh, CGDisplayPixelsWide, CGDisplayRotation, CGError, CGGetActiveDisplayList,
    CGMainDisplayID, kCGNullDirectDisplay,
};

use crate::geometry::{DisplayInfo, monitor_of, sort_monitors};

/// How often the watcher reads the display list again.
const POLL: Duration = Duration::from_secs(2);

/// The most displays read: far above what a Mac can drive.
const MAX_DISPLAYS: u32 = 32;

/// Reads this Mac's monitors from Core Graphics, and reports when they change.
#[derive(Debug, Default)]
pub struct MacDisplays {
    watcher: Option<Watcher>,
}

impl MacDisplays {
    /// A reader of this Mac's displays. Core Graphics needs no setup and no permission.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Displays for MacDisplays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        read_monitors()
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        self.watcher = None;
        let mut last = read_monitors()?;
        let (stop, stopped) = mpsc::channel::<()>();
        let thread = std::thread::Builder::new()
            .name("jc-mac-displays".into())
            .spawn(move || {
                while let Err(RecvTimeoutError::Timeout) = stopped.recv_timeout(POLL) {
                    // A failed read is skipped: the next one tells.
                    if let Ok(now) = read_monitors()
                        && now != last
                    {
                        last = now;
                        sink.push(DisplaysChanged);
                    }
                }
            })
            .map_err(|e| PlatformError::Os {
                op: "spawn the display watcher",
                message: e.to_string(),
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

/// The ids of the active displays: those drawing and not asleep. A display that mirrors
/// another in software is listed too, at the same place; [`read_monitors`] leaves it out.
fn active_displays() -> Result<Vec<CGDirectDisplayID>, PlatformError> {
    let mut ids = vec![0; MAX_DISPLAYS as usize];
    let mut count = 0_u32;
    // SAFETY: `ids` holds `MAX_DISPLAYS` elements, so Core Graphics writes at most that many
    // ids into it, and `count` is a valid place for the number it wrote.
    let err = unsafe { CGGetActiveDisplayList(MAX_DISPLAYS, ids.as_mut_ptr(), &raw mut count) };
    if err != CGError::Success {
        return Err(PlatformError::Os {
            op: "CGGetActiveDisplayList",
            message: format!("error {}", err.0),
        });
    }
    ids.truncate(count as usize);
    Ok(ids)
}

/// Every active display as a monitor, leaving out those that mirror another.
fn read_monitors() -> Result<Monitors, PlatformError> {
    let main = CGMainDisplayID();
    let mut monitors: Vec<_> = active_displays()?
        .into_iter()
        // A mirror shows another display's picture: the desktop has one monitor there.
        .filter(|&id| CGDisplayMirrorsDisplay(id) == kCGNullDirectDisplay)
        .enumerate()
        .map(|(n, id)| {
            let bounds = CGDisplayBounds(id);
            let info = DisplayInfo {
                origin_points: (bounds.origin.x, bounds.origin.y),
                size_points: (bounds.size.width, bounds.size.height),
                size_pixels: (
                    pixels(CGDisplayPixelsWide(id)),
                    pixels(CGDisplayPixelsHigh(id)),
                ),
                rotation: CGDisplayRotation(id),
                main: id == main,
            };
            let name = if CGDisplayIsBuiltin(id) {
                "Built-in Display".to_owned()
            } else {
                format!("Display {}", n + 1)
            };
            monitor_of(&info, name)
        })
        .collect();
    sort_monitors(&mut monitors);
    Ok(Monitors(monitors))
}

/// A pixel count from Core Graphics, which is far below `u32::MAX`.
fn pixels(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}
