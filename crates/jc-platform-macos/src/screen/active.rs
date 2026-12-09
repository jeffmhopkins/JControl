//! The active displays as Core Graphics describes them, read each time a screenshot or the
//! window list needs them, for [`super::layout`] to place things in pixels.

#![expect(
    unsafe_code,
    reason = "one Core Graphics call fills a caller's buffer: CGGetActiveDisplayList"
)]

use jc_core::platform::PlatformError;
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayMirrorsDisplay, CGDisplayPixelsHigh,
    CGDisplayPixelsWide, CGDisplayRotation, CGError, CGGetActiveDisplayList, CGMainDisplayID,
    kCGNullDirectDisplay,
};

use crate::geometry::DisplayInfo;

/// The most displays read: far above what a Mac can drive.
const MAX_DISPLAYS: u32 = 32;

/// Each active display that shows its own picture, with its id. A display mirroring another
/// is left out: the one it mirrors stands for both.
pub(super) fn displays() -> Result<Vec<(CGDirectDisplayID, DisplayInfo)>, PlatformError> {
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
    let main = CGMainDisplayID();
    Ok(ids
        .into_iter()
        .filter(|&id| CGDisplayMirrorsDisplay(id) == kCGNullDirectDisplay)
        .map(|id| {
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
            (id, info)
        })
        .collect())
}

/// A pixel count from Core Graphics, which is far below `u32::MAX`.
fn pixels(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}
