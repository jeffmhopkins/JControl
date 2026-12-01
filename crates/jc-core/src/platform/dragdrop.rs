//! [`DragDrop`]: files the user drags off this PC's screen.

use std::path::PathBuf;

use super::PlatformError;

/// Tells which files the user is dragging, so a drag that crosses to another PC can send
/// them, and ends that drag here.
///
/// The receiving PC needs nothing from its platform: dropped files land in JControl's folder
/// under its Downloads.
pub trait DragDrop: Send {
    /// The files the user is dragging right now, or `None` when no drag of files is under
    /// way.
    ///
    /// # Errors
    /// [`PlatformError::Unsupported`] when this desktop gives no way to see a drag's files,
    /// or [`PlatformError::Os`].
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError>;

    /// Ends the drag under way on this PC without dropping anything here, once it has
    /// crossed to another PC. Does nothing when no drag is under way.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the drag could not be cancelled.
    fn end_drag(&mut self) -> Result<(), PlatformError>;
}
