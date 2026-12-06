//! [`WindowsClipboard`]: the [`Clipboard`] on Windows.
//!
//! One thread, `jc-clipboard`, owns a hidden message-only window and does every clipboard
//! call, so what this module writes always has an owner window, as `SetClipboardData`
//! requires. [`Clipboard`] calls reach it through a channel and wait for its answer.
//!
//! - **Changes** come from the clipboard format listener (`AddClipboardFormatListener`),
//!   which posts `WM_CLIPBOARDUPDATE` to the window.
//! - **Text** is `CF_UNICODETEXT`.
//! - **Images** are read from the registered `PNG` format when an app offers it, else from
//!   `CF_DIBV5` or `CF_DIB`, converted to PNG. They are written as both `PNG` and `CF_DIBV5`,
//!   so apps that read either get them; Windows makes `CF_DIB` and `CF_BITMAP` from the latter.
//! - **Files** are `CF_HDROP`, a list of full paths. They are written with `Preferred
//!   DropEffect` set to copy, so Explorer pastes a copy, never moves them (ADR-0020).
//! - **No echo:** after a write, the thread keeps the clipboard's sequence number, and drops
//!   the change notice for that same number, so a peer's copy is never reported back.

mod convert;
mod win32;

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::JoinHandle;

use jc_core::platform::{Clipboard, ClipboardChanged, ClipboardContent, PlatformError, Sink};
use windows_sys::Win32::System::Ole::{
    CF_DIB, CF_DIBV5, CF_HDROP, CF_UNICODETEXT, DROPEFFECT_COPY,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{WM_APP, WM_CLIPBOARDUPDATE, WM_QUIT};

use win32::Window;

/// The thread message that tells the clipboard thread a request is waiting.
const WM_REQUEST: u32 = WM_APP;

/// The name apps register for PNG images on the clipboard.
const PNG_FORMAT: &str = "PNG";

/// The name of the format that tells a file manager whether pasted files are copied or moved.
const DROP_EFFECT_FORMAT: &str = "Preferred DropEffect";

/// The thread's answer to one request.
type Reply<T> = Sender<Result<T, PlatformError>>;

/// What a [`WindowsClipboard`] asks its thread to do.
enum Request {
    Read(Reply<Option<ClipboardContent>>),
    Write(ClipboardContent, Reply<()>),
    ReadFiles(Reply<Option<Vec<PathBuf>>>),
    WriteFiles(Vec<PathBuf>, Reply<()>),
    Watch(Sink<ClipboardChanged>, Reply<()>),
}

/// The Windows clipboard, text, images and files, implementing [`Clipboard`].
///
/// Dropping it stops its thread and removes its listener.
#[derive(Debug)]
pub struct WindowsClipboard {
    requests: Sender<Request>,
    thread_id: u32,
    thread: Option<JoinHandle<()>>,
}

impl WindowsClipboard {
    /// Starts the clipboard thread and its window.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the thread or its window could not be created.
    pub fn new() -> Result<Self, PlatformError> {
        let (requests, inbox) = mpsc::channel();
        let (started, start) = mpsc::channel();
        let thread = std::thread::Builder::new()
            .name(String::from("jc-clipboard"))
            .spawn(move || run(&inbox, &started))
            .map_err(|error| PlatformError::Os {
                op: "spawning the clipboard thread",
                message: error.to_string(),
            })?;
        let thread_id = start.recv().unwrap_or_else(|_| Err(stopped()))?;
        Ok(Self {
            requests,
            thread_id,
            thread: Some(thread),
        })
    }

    /// Hands `request` to the thread and waits for its answer on `answer`.
    fn ask<T>(
        &self,
        request: Request,
        answer: &Receiver<Result<T, PlatformError>>,
    ) -> Result<T, PlatformError> {
        self.requests.send(request).map_err(|_| stopped())?;
        win32::post_thread_message(self.thread_id, WM_REQUEST)?;
        answer.recv().unwrap_or_else(|_| Err(stopped()))
    }
}

impl Clipboard for WindowsClipboard {
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.ask(Request::Read(reply), &answer)
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.ask(Request::Write(content.clone(), reply), &answer)
    }

    fn read_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.ask(Request::ReadFiles(reply), &answer)
    }

    fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.ask(Request::WriteFiles(paths.to_vec(), reply), &answer)
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        let (reply, answer) = mpsc::channel();
        self.ask(Request::Watch(sink, reply), &answer)
    }
}

impl Drop for WindowsClipboard {
    fn drop(&mut self) {
        // If the post fails the thread has already ended, so the join returns at once.
        let _ = win32::post_thread_message(self.thread_id, WM_QUIT);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// The error for a clipboard thread that has ended.
fn stopped() -> PlatformError {
    PlatformError::Os {
        op: "the clipboard thread",
        message: String::from("it has stopped"),
    }
}

/// The clipboard thread: creates the window, reports its thread id on `started`, then
/// serves requests and change notices until `WM_QUIT`.
fn run(inbox: &Receiver<Request>, started: &Sender<Result<u32, PlatformError>>) {
    let window = match Window::new() {
        Ok(window) => window,
        Err(error) => {
            let _ = started.send(Err(error));
            return;
        }
    };
    // The window gave this thread its message queue, so posts to it from now on arrive.
    if started.send(Ok(win32::current_thread_id())).is_err() {
        return;
    }
    let mut thread = Thread {
        window,
        png_format: win32::register_format(PNG_FORMAT),
        drop_effect_format: win32::register_format(DROP_EFFECT_FORMAT),
        sink: None,
        written: None,
        reported: None,
    };
    while let Some(message) = thread.window.next_message() {
        match message {
            WM_CLIPBOARDUPDATE => thread.changed(),
            WM_REQUEST => {
                while let Ok(request) = inbox.try_recv() {
                    thread.serve(request);
                }
            }
            _ => {}
        }
    }
}

/// What the clipboard thread keeps.
struct Thread {
    window: Window,
    /// The registered `PNG` format, when it could be registered.
    png_format: Option<u32>,
    /// The registered `Preferred DropEffect` format, when it could be registered.
    drop_effect_format: Option<u32>,
    sink: Option<Sink<ClipboardChanged>>,
    /// The sequence number right after this thread's last write.
    written: Option<u32>,
    /// The sequence number last reported to the sink, so one change is reported once.
    reported: Option<u32>,
}

impl Thread {
    fn serve(&mut self, request: Request) {
        // A caller that stopped waiting has nothing to hear, so a failed send is ignored.
        match request {
            Request::Read(reply) => {
                let _ = reply.send(self.read());
            }
            Request::Write(content, reply) => {
                let _ = reply.send(self.write(&content));
            }
            Request::ReadFiles(reply) => {
                let _ = reply.send(self.read_files());
            }
            Request::WriteFiles(paths, reply) => {
                let _ = reply.send(self.write_files(&paths));
            }
            Request::Watch(sink, reply) => {
                let listening = self.window.listen();
                if listening.is_ok() {
                    self.sink = Some(sink);
                }
                let _ = reply.send(listening);
            }
        }
    }

    /// `WM_CLIPBOARDUPDATE`: reports the change unless it is this thread's own write or was
    /// already reported. Without a sequence number every notice is reported.
    fn changed(&mut self) {
        let Some(sink) = &self.sink else {
            return;
        };
        let now = win32::sequence_number();
        if now.is_some() && (now == self.written || now == self.reported) {
            return;
        }
        self.reported = now;
        sink.push(ClipboardChanged);
    }

    /// Text first, since an app that copies text often adds a picture of it; then a PNG;
    /// then a bitmap, converted to PNG.
    fn read(&self) -> Result<Option<ClipboardContent>, PlatformError> {
        let clipboard = self.window.open()?;
        let text = u32::from(CF_UNICODETEXT);
        if clipboard.has(text)
            && let Some(bytes) = clipboard.get(text)
        {
            return Ok(Some(ClipboardContent::Text(convert::text_from_utf16(
                &bytes,
            ))));
        }
        if let Some(png) = self.png_format
            && clipboard.has(png)
            && let Some(bytes) = clipboard.get(png)
            && convert::is_png(&bytes)
        {
            return Ok(Some(ClipboardContent::Png(bytes)));
        }
        for bitmap in [CF_DIBV5, CF_DIB].map(u32::from) {
            if clipboard.has(bitmap)
                && let Some(png) = clipboard
                    .get(bitmap)
                    .as_deref()
                    .and_then(convert::dib_to_png)
            {
                return Ok(Some(ClipboardContent::Png(png)));
            }
        }
        Ok(None)
    }

    /// The paths in `CF_HDROP`, or `None` without one.
    fn read_files(&self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        let clipboard = self.window.open()?;
        let hdrop = u32::from(CF_HDROP);
        if !clipboard.has(hdrop) {
            return Ok(None);
        }
        Ok(clipboard
            .get(hdrop)
            .as_deref()
            .and_then(convert::paths_from_hdrop))
    }

    /// Puts `paths` on the clipboard as `CF_HDROP`, marked to be copied.
    fn write_files(&mut self, paths: &[PathBuf]) -> Result<(), PlatformError> {
        let mut formats = vec![(u32::from(CF_HDROP), convert::hdrop_from_paths(paths))];
        if let Some(format) = self.drop_effect_format {
            formats.push((format, DROPEFFECT_COPY.to_le_bytes().to_vec()));
        }
        self.place(&formats)
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        // Convert before opening, so content that can't be written leaves the clipboard as
        // it was.
        let formats = match content {
            ClipboardContent::Text(text) => {
                vec![(u32::from(CF_UNICODETEXT), convert::text_to_utf16(text))]
            }
            ClipboardContent::Png(png) => {
                let dib = convert::png_to_dib(png).map_err(|message| PlatformError::Os {
                    op: "decoding the PNG",
                    message,
                })?;
                let mut formats = vec![(u32::from(CF_DIBV5), dib)];
                if let Some(format) = self.png_format {
                    formats.push((format, png.clone()));
                }
                formats
            }
        };
        self.place(&formats)
    }

    /// Empties the clipboard and puts `formats` on it, each a format and its bytes.
    fn place(&mut self, formats: &[(u32, Vec<u8>)]) -> Result<(), PlatformError> {
        let clipboard = self.window.open()?;
        clipboard.empty()?;
        let placed = formats
            .iter()
            .try_for_each(|(format, bytes)| clipboard.set(*format, bytes));
        // Closing posts the change notice. Even a write that failed part way changed the
        // clipboard, and that change is this thread's, never the user's.
        drop(clipboard);
        self.written = win32::sequence_number();
        placed
    }
}

#[cfg(test)]
mod tests;
