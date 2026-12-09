//! Playing a peer's input into this Mac with `CGEventPost`: keys by virtual key code with
//! their modifier flags, buttons with click counts so double and triple clicks work,
//! absolute and relative moves across displays, and line and pixel scrolling.
//!
//! [`events`] and [`position`] are plain functions, built and tested on every OS. The part
//! that posts compiles only on macOS. Posting needs the Accessibility permission; without
//! it every call fails with [`jc_core::platform::PlatformError::Denied`].

pub mod events;
pub mod position;

#[cfg(target_os = "macos")]
pub(crate) mod sys;

#[cfg(target_os = "macos")]
pub use mac::MacInject;

#[cfg(target_os = "macos")]
mod mac {
    use std::time::{Duration, Instant};

    use jc_core::msg::{ButtonEvent, KeyEvent, PointerMotion, Position, Wheel};
    use jc_core::platform::{InputInject, PlatformError};

    use super::events::{EventBuilder, Point};
    use super::position::{self, Screen};
    use super::sys::{self, Poster};

    /// How long the display list read for a move is used before it is read again, so a
    /// display plugged in or rearranged is followed within a moment without reading the
    /// list on every move.
    const SCREENS_FOR: Duration = Duration::from_secs(1);

    /// [`InputInject`] on macOS.
    ///
    /// Wrap it in [`jc_core::platform::HeldInput`] so keys and buttons are released when
    /// control leaves (R-INPUT-001); each release clears its modifier flag here too.
    #[derive(Debug)]
    pub struct MacInject {
        poster: Poster,
        events: EventBuilder,
        screens: Vec<Screen>,
        screens_read: Option<Instant>,
    }

    impl MacInject {
        /// An injector with its own event source and nothing held.
        ///
        /// # Errors
        /// [`PlatformError::Os`] if Core Graphics can't make an event source.
        pub fn new() -> Result<Self, PlatformError> {
            Ok(Self {
                poster: Poster::new()?,
                events: EventBuilder::new(),
                screens: Vec::new(),
                screens_read: None,
            })
        }

        /// The displays, read again once [`SCREENS_FOR`] has passed.
        fn screens(&mut self) -> Result<&[Screen], PlatformError> {
            let now = Instant::now();
            let fresh = self
                .screens_read
                .is_some_and(|read| now.saturating_duration_since(read) < SCREENS_FOR);
            if !fresh {
                self.screens = sys::screens()?;
                self.screens_read = Some(now);
            }
            Ok(&self.screens)
        }

        /// Moves the pointer from where it is to `to`.
        fn move_pointer(&self, from: Point, to: Point) -> Result<(), PlatformError> {
            self.poster.post(&self.events.pointer_moved(from, to))
        }
    }

    /// The error for a desktop with no display to put the pointer on.
    fn no_display() -> PlatformError {
        PlatformError::Os {
            op: "CGGetActiveDisplayList",
            message: "no active display".into(),
        }
    }

    impl InputInject for MacInject {
        fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
            let to = position::point_of(self.screens()?, at).ok_or_else(no_display)?;
            self.move_pointer(sys::cursor()?, to)
        }

        fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
            let from = sys::cursor()?;
            let to = position::moved_by(self.screens()?, from, by).ok_or_else(no_display)?;
            self.move_pointer(from, to)
        }

        fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
            let at = sys::cursor()?;
            let poster = &self.poster;
            self.events.post_with(
                |b| Ok(Some(b.button(event, at, Instant::now()))),
                |posted| poster.post(posted),
            )
        }

        fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
            let poster = &self.poster;
            let per_line = poster.pixels_per_line();
            self.events.post_with(
                |b| Ok(b.wheel(wheel, per_line)),
                |posted| poster.post(posted),
            )
        }

        fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
            let poster = &self.poster;
            self.events
                .post_with(|b| b.key(event), |posted| poster.post(posted))
        }

        /// macOS shows the pointer whether or not a mouse is plugged in, so there is
        /// nothing to keep shown.
        fn set_pointer_shown(&mut self, _shown: bool) -> Result<(), PlatformError> {
            Ok(())
        }
    }
}
