//! [`Displays`]: the monitor list from this PC's display settings.

use jc_proto::msg::Monitors;

use super::{PlatformError, Sink};

/// This PC's monitors changed: added, removed, moved, resized or turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DisplaysChanged;

/// Reads this PC's monitors, as its display settings arrange them, and reports changes.
pub trait Displays: Send {
    /// Every monitor, in the order the display settings list them.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the display settings could not be read.
    fn monitors(&mut self) -> Result<Monitors, PlatformError>;

    /// From now on, hands a [`DisplaysChanged`] to `sink` each time the monitors change.
    /// Watching again replaces the sink.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when changes can't be watched.
    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError>;
}
