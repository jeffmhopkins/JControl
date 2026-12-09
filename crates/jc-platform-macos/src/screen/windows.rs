//! `list_windows` on macOS (ADR-0022): the on-screen windows `CGWindowListCopyWindowInfo`
//! gives, front to back, read each time an agent asks. [`super::layout`] keeps the ones an
//! agent sees and places them in pixels; nothing is kept between calls.
//!
//! macOS gives a window's title only to a program with Screen Recording, so without it every
//! title is empty and the list would be. The caller checks the permission first and refuses
//! instead.

#![expect(
    unsafe_code,
    reason = "Core Graphics' window-info keys are extern statics, and a CFArray from \
              CGWindowListCopyWindowInfo is typed by a cast"
)]

use jc_core::platform::{DesktopWindow, PlatformError};
use objc2_core_foundation::{
    CFArray, CFDictionary, CFNumber, CFRetained, CFString, CFType, CGRect,
};
use objc2_core_graphics::{
    CGRectMakeWithDictionaryRepresentation, CGWindowListCopyWindowInfo, CGWindowListOption,
    kCGNullWindowID, kCGWindowAlpha, kCGWindowBounds, kCGWindowLayer, kCGWindowName,
    kCGWindowNumber, kCGWindowOwnerName, kCGWindowOwnerPID,
};

use super::active;
use super::layout::{PointRect, WindowEntry, desktop_windows};

/// The most windows read; a desktop with more is cut.
const MAX_WINDOWS: usize = 4096;

/// A window-info dictionary: `CFString` keys, values of several types.
type Info = CFDictionary<CFString, CFType>;

/// The windows on screen now, topmost first, leaving out this process's own.
///
/// # Errors
/// [`PlatformError::Os`] when the window list or the display list can't be read.
pub(super) fn list() -> Result<Vec<DesktopWindow>, PlatformError> {
    let entries = entries()?;
    let displays: Vec<_> = active::displays()?
        .into_iter()
        .map(|(_, info)| info)
        .collect();
    let own = i32::try_from(std::process::id()).unwrap_or(-1);
    Ok(desktop_windows(&entries, &displays, own))
}

/// Every on-screen window, front to back, leaving out the desktop's own elements.
fn entries() -> Result<Vec<WindowEntry>, PlatformError> {
    let options =
        CGWindowListOption::OptionOnScreenOnly | CGWindowListOption::ExcludeDesktopElements;
    let array =
        CGWindowListCopyWindowInfo(options, kCGNullWindowID).ok_or_else(|| PlatformError::Os {
            op: "CGWindowListCopyWindowInfo",
            message: String::from("no window list"),
        })?;
    // SAFETY: Core Graphics documents the result as an array of dictionaries whose keys are
    // the `kCGWindow*` strings; each value is read below by a checked downcast.
    let array = unsafe { CFRetained::cast_unchecked::<CFArray<Info>>(array) };
    Ok(array
        .iter()
        .take(MAX_WINDOWS)
        .filter_map(|info| entry(&info))
        .collect())
}

/// One window-info dictionary as a [`WindowEntry`], or `None` without bounds or an owner.
fn entry(info: &Info) -> Option<WindowEntry> {
    // SAFETY: the `kCGWindow*` keys are constant strings Core Graphics defines for the
    // program's lifetime, read only.
    let keys = unsafe {
        [
            kCGWindowLayer,
            kCGWindowAlpha,
            kCGWindowOwnerPID,
            kCGWindowOwnerName,
            kCGWindowName,
            kCGWindowBounds,
            kCGWindowNumber,
        ]
    };
    let [layer, alpha, pid, owner, name, bounds, id] = keys;
    Some(WindowEntry {
        layer: number(info, layer)?.as_i64()?,
        alpha: number(info, alpha).and_then(|n| n.as_f64()).unwrap_or(1.0),
        pid: number(info, pid)?.as_i32()?,
        owner: text(info, owner),
        title: text(info, name),
        bounds: rect(info, bounds)?,
        number: u32::try_from(number(info, id)?.as_i64()?).ok()?,
    })
}

/// The number under `key`, if it is one.
fn number(info: &Info, key: &CFString) -> Option<CFRetained<CFNumber>> {
    info.get(key)?.downcast::<CFNumber>().ok()
}

/// The string under `key`, or empty when there is none.
fn text(info: &Info, key: &CFString) -> String {
    info.get(key)
        .and_then(|value| value.downcast::<CFString>().ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

/// The rectangle under `key`, a dictionary of `X`, `Y`, `Width` and `Height` in points.
fn rect(info: &Info, key: &CFString) -> Option<PointRect> {
    let dict = info.get(key)?.downcast::<CFDictionary>().ok()?;
    let mut rect = CGRect::default();
    // SAFETY: `dict` is a live dictionary and `rect` a valid place for the CGRect the call
    // writes.
    let ok = unsafe { CGRectMakeWithDictionaryRepresentation(Some(&dict), &raw mut rect) };
    ok.then_some(PointRect {
        x: rect.origin.x,
        y: rect.origin.y,
        width: rect.size.width,
        height: rect.size.height,
    })
}
