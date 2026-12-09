//! Posting [`Posted`] events through Core Graphics, and reading what posting needs: where
//! the pointer is and where the displays are.
//!
//! Events come from a private event source, so the modifier flags each carries are the
//! peer's alone, not mixed with keys held on this Mac's own keyboard, and are posted at the
//! HID tap, where they pass through every event tap as a real device's would.

#![expect(
    unsafe_code,
    reason = "one Core Graphics call fills a caller's buffer (CGGetActiveDisplayList), and \
              the event source moves to the input thread (Send for Poster)"
)]

use jc_core::platform::PlatformError;
use objc2_core_foundation::{CFRetained, CGPoint};
use objc2_core_graphics::{
    CGDirectDisplayID, CGDisplayBounds, CGDisplayMirrorsDisplay, CGDisplayPixelsHigh,
    CGDisplayPixelsWide, CGDisplayRotation, CGError, CGEvent, CGEventField, CGEventFlags,
    CGEventSource, CGEventSourceStateID, CGEventTapLocation, CGEventType, CGGetActiveDisplayList,
    CGMainDisplayID, CGMouseButton, CGPreflightPostEventAccess, CGScrollEventUnit,
    kCGNullDirectDisplay,
};

use super::events::{Point, Posted};
use super::position::Screen;
use crate::geometry::{DisplayInfo, desktop_scale};

/// The most displays read: far above what a Mac can drive.
const MAX_DISPLAYS: u32 = 32;

/// What [`PlatformError::Denied`] says when the user hasn't let JControl control the Mac.
const NO_ACCESSIBILITY: &str = "JControl isn't allowed to control this Mac: turn it on in \
    System Settings › Privacy & Security › Accessibility";

/// Posts events from a private event source.
#[derive(Debug)]
pub(super) struct Poster {
    source: CFRetained<CGEventSource>,
}

// SAFETY: a `CGEventSource` is a Core Foundation object with no thread of its own (it is
// not a run loop source), and Core Foundation retains and releases atomically. `Poster` owns
// its one reference and only uses it through `&self` from whichever thread owns the
// `MacInject`; it is never shared (`Poster` is not `Sync`), only moved.
unsafe impl Send for Poster {}

impl Poster {
    /// A poster with its own event source.
    pub(super) fn new() -> Result<Self, PlatformError> {
        let source =
            CGEventSource::new(CGEventSourceStateID::Private).ok_or_else(|| PlatformError::Os {
                op: "CGEventSourceCreate",
                message: "no event source".into(),
            })?;
        Ok(Self { source })
    }

    /// How many pixels a line of scrolling is: Core Graphics' own measure, 10 unless set.
    pub(super) fn pixels_per_line(&self) -> f64 {
        CGEventSource::pixels_per_line(Some(&self.source))
    }

    /// Posts `posted` at the HID tap.
    ///
    /// Core Graphics drops a posted event without a word when the app isn't allowed
    /// Accessibility, so that is checked first and reported as [`PlatformError::Denied`].
    pub(super) fn post(&self, posted: &Posted) -> Result<(), PlatformError> {
        if !CGPreflightPostEventAccess() {
            return Err(PlatformError::Denied(NO_ACCESSIBILITY));
        }
        let source = Some(&*self.source);
        let event = match *posted {
            Posted::Mouse {
                kind,
                at,
                button,
                clicks,
                delta,
                flags,
            } => {
                let event = CGEvent::new_mouse_event(
                    source,
                    CGEventType(kind),
                    cg_point(at),
                    CGMouseButton(button),
                )
                .ok_or_else(|| failed("CGEventCreateMouseEvent"))?;
                let field = |f, v| CGEvent::set_integer_value_field(Some(&event), f, v);
                field(CGEventField::MouseEventButtonNumber, i64::from(button));
                field(CGEventField::MouseEventClickState, clicks);
                field(CGEventField::MouseEventDeltaX, delta.0);
                field(CGEventField::MouseEventDeltaY, delta.1);
                CGEvent::set_flags(Some(&event), CGEventFlags(flags));
                event
            }
            Posted::Key {
                code,
                down,
                modifier,
                repeat,
                flags,
            } => {
                let event = CGEvent::new_keyboard_event(source, code, down)
                    .ok_or_else(|| failed("CGEventCreateKeyboardEvent"))?;
                if modifier {
                    CGEvent::set_type(Some(&event), CGEventType::FlagsChanged);
                }
                CGEvent::set_integer_value_field(
                    Some(&event),
                    CGEventField::KeyboardEventAutorepeat,
                    i64::from(repeat),
                );
                CGEvent::set_flags(Some(&event), CGEventFlags(flags));
                event
            }
            Posted::Scroll {
                unit,
                vertical,
                horizontal,
                flags,
            } => {
                let event = CGEvent::new_scroll_wheel_event2(
                    source,
                    CGScrollEventUnit(unit as u32),
                    2,
                    vertical,
                    horizontal,
                    0,
                )
                .ok_or_else(|| failed("CGEventCreateScrollWheelEvent2"))?;
                CGEvent::set_flags(Some(&event), CGEventFlags(flags));
                event
            }
        };
        CGEvent::post(CGEventTapLocation::HIDEventTap, Some(&event));
        Ok(())
    }
}

/// Where the pointer is now.
pub(crate) fn cursor() -> Result<Point, PlatformError> {
    let event = CGEvent::new(None).ok_or_else(|| failed("CGEventCreate"))?;
    let at = CGEvent::location(Some(&event));
    Ok(Point { x: at.x, y: at.y })
}

/// Every active display, in pixels and points, leaving out a display that mirrors another,
/// as [`crate::MacDisplays`] does.
pub(crate) fn screens() -> Result<Vec<Screen>, PlatformError> {
    let main = CGMainDisplayID();
    let infos: Vec<DisplayInfo> = active_displays()?
        .into_iter()
        .filter(|&id| CGDisplayMirrorsDisplay(id) == kCGNullDirectDisplay)
        .map(|id| {
            let bounds = CGDisplayBounds(id);
            DisplayInfo {
                origin_points: (bounds.origin.x, bounds.origin.y),
                size_points: (bounds.size.width, bounds.size.height),
                size_pixels: (
                    pixels(CGDisplayPixelsWide(id)),
                    pixels(CGDisplayPixelsHigh(id)),
                ),
                rotation: CGDisplayRotation(id),
                main: id == main,
            }
        })
        .collect();
    let desktop = desktop_scale(&infos);
    Ok(infos.iter().map(|info| Screen::of(info, desktop)).collect())
}

/// The ids of the active displays: those drawing, not asleep or mirrored away.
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

/// A pixel count from Core Graphics, which is far below `u32::MAX`.
fn pixels(count: usize) -> u32 {
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// `at` as Core Graphics' point.
const fn cg_point(at: Point) -> CGPoint {
    CGPoint { x: at.x, y: at.y }
}

/// A Core Graphics call that returned no event.
fn failed(op: &'static str) -> PlatformError {
    PlatformError::Os {
        op,
        message: "returned nothing".into(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::events::{ScrollUnit, flag, kind};
    use super::*;

    #[test]
    fn the_event_numbers_are_core_graphics_own() {
        let pairs = [
            (kind::LEFT_DOWN, CGEventType::LeftMouseDown),
            (kind::LEFT_UP, CGEventType::LeftMouseUp),
            (kind::RIGHT_DOWN, CGEventType::RightMouseDown),
            (kind::RIGHT_UP, CGEventType::RightMouseUp),
            (kind::MOVED, CGEventType::MouseMoved),
            (kind::LEFT_DRAGGED, CGEventType::LeftMouseDragged),
            (kind::RIGHT_DRAGGED, CGEventType::RightMouseDragged),
            (kind::OTHER_DOWN, CGEventType::OtherMouseDown),
            (kind::OTHER_UP, CGEventType::OtherMouseUp),
            (kind::OTHER_DRAGGED, CGEventType::OtherMouseDragged),
        ];
        for (ours, theirs) in pairs {
            assert_eq!(CGEventType(ours), theirs);
        }
        assert_eq!(
            CGScrollEventUnit(ScrollUnit::Pixel as u32),
            CGScrollEventUnit::Pixel
        );
        assert_eq!(
            CGScrollEventUnit(ScrollUnit::Line as u32),
            CGScrollEventUnit::Line
        );
    }

    #[test]
    fn the_flag_bits_are_core_graphics_own() {
        let pairs = [
            (flag::NON_COALESCED, CGEventFlags::MaskNonCoalesced),
            (flag::CAPS_LOCK, CGEventFlags::MaskAlphaShift),
            (flag::SHIFT, CGEventFlags::MaskShift),
            (flag::CONTROL, CGEventFlags::MaskControl),
            (flag::OPTION, CGEventFlags::MaskAlternate),
            (flag::COMMAND, CGEventFlags::MaskCommand),
            (flag::NUMERIC_PAD, CGEventFlags::MaskNumericPad),
            (flag::FUNCTION, CGEventFlags::MaskSecondaryFn),
        ];
        for (ours, theirs) in pairs {
            assert_eq!(CGEventFlags(ours), theirs);
        }
    }
}
