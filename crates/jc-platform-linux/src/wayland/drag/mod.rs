//! [`WaylandDragDrop`]: the [`DragDrop`] on GNOME Wayland, which can't see a drag's files.
//!
//! A Wayland drag offers its files (`text/uri-list`) only to the surface under the pointer,
//! and no portal carries drag data: InputCapture, RemoteDesktop and Clipboard have no drag
//! API. The Windows way, a small drop window put under the pointer, doesn't work either:
//! GNOME doesn't let a client place a window, and stacks a window that isn't granted focus
//! just below the focused one, so it would sit under the app the drag comes from.
//!
//! So this answers [`PlatformError::Unsupported`], and `jc-core`'s `FileDrag` lets the
//! pointer cross as a plain pointer, carrying nothing. Files dropped here from another PC
//! need nothing from this platform: they land in JControl's folder under Downloads.

#[cfg(test)]
mod tests;

use std::path::PathBuf;

use jc_core::platform::{DragDrop, PlatformError};

/// Why a drag's files can't be read on GNOME Wayland, as [`PlatformError::Unsupported`]
/// gives it.
pub const WHY: &str = "reading the files of a drag on GNOME Wayland";

/// File drags on GNOME Wayland, implementing [`DragDrop`]: it never sees one. See the
/// [module docs](self).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct WaylandDragDrop;

impl WaylandDragDrop {
    /// The drag reader for GNOME Wayland.
    #[must_use]
    pub const fn new() -> Self {
        Self
    }
}

impl DragDrop for WaylandDragDrop {
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        Err(PlatformError::Unsupported(WHY))
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        // `dragged_files` never finds a drag, so there is none of ours to end.
        Ok(())
    }
}
