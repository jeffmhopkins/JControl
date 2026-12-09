//! The clipboard on macOS: [`MacClipboard`] on the general `NSPasteboard` (M10-9).
//!
//! - **Changes:** macOS sends no notice, so a `jc-mac-clipboard` thread reads the
//!   pasteboard's `changeCount` every 250 ms and reports each new count
//!   ([`change::ChangeFilter`]).
//! - **Text** is `public.utf8-plain-text`.
//! - **Images** are read from `public.png` when an app offers it, else from `public.tiff`,
//!   converted to PNG ([`convert::tiff_to_png`]). They are written as `public.png`.
//! - **Files** are one pasteboard item per file, each with its `public.file-url`, as Finder
//!   copies them ([`convert::file_url_of`], [`convert::path_of_file_url`]). Moving their
//!   bytes, the landing folder and the size limit are `jc-core`'s, the same on every
//!   platform (ADR-0023).
//! - **No echo:** each write keeps the count it left, and the watcher drops that count, so a
//!   peer's copy is never reported back. The watcher is held off for the whole write.
//!
//! The conversions and the change filter are plain Rust, built and tested on every OS; the
//! pasteboard calls compile only on macOS.

pub mod change;
pub mod convert;

#[cfg(target_os = "macos")]
mod pasteboard;

#[cfg(target_os = "macos")]
pub use pasteboard::MacClipboard;
