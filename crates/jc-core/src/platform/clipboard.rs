//! [`Clipboard`]: the local clipboard, text and images.

use super::{PlatformError, Sink};

/// What the clipboard holds, in the forms JControl shares.
///
/// New variants go at the end.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum ClipboardContent {
    /// Text.
    Text(String),
    /// An image, as PNG bytes. Each platform converts to and from its own image format.
    Png(Vec<u8>),
}

impl core::fmt::Debug for ClipboardContent {
    /// Shows the size, never the content, which may be private.
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Text(text) => write!(f, "Text({} bytes)", text.len()),
            Self::Png(png) => write!(f, "Png({} bytes)", png.len()),
        }
    }
}

/// The user copied something on this PC.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ClipboardChanged;

/// Reads and writes the local clipboard, and reports the user's copies.
pub trait Clipboard: Send {
    /// What the clipboard holds now, or `None` when it is empty or holds nothing JControl
    /// shares, such as files.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the clipboard could not be read.
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError>;

    /// Puts `content` on the clipboard. This is not reported as a [`ClipboardChanged`], so a
    /// copy from a peer is never sent back to it.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the clipboard could not be written.
    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError>;

    /// From now on, hands a [`ClipboardChanged`] to `sink` each time the clipboard changes
    /// other than by [`Clipboard::write`]. Watching again replaces the sink.
    ///
    /// # Errors
    /// [`PlatformError::Denied`] or [`PlatformError::Os`] when changes can't be watched.
    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError>;
}
