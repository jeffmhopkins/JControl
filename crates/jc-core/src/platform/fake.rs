//! In-memory fakes of every platform trait, for tests in this crate and the ones above it.
//!
//! Each fake is a cheap handle to shared state: clone it, hand one clone to the code under
//! test as the trait, and drive and inspect the fake through the other. They touch no OS
//! API, the disk or the network (R-TEST-002).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use jc_proto::msg::{ButtonEvent, KeyEvent, Monitors, PointerMotion, Position, Wheel};

pub use super::screen::FakeScreen;

use super::{
    CapturedEvent, Clipboard, ClipboardChanged, ClipboardContent, Displays, DisplaysChanged,
    DragDrop, InputCapture, InputInject, PlatformError, Sink,
};

/// Locks a fake's state. A test that panicked while holding it leaves the state usable.
fn lock<T>(state: &Mutex<T>) -> MutexGuard<'_, T> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

#[derive(Debug, Default)]
struct CaptureState {
    sink: Option<Sink<CapturedEvent>>,
    swallowing: bool,
    pointer_hidden: bool,
    hide_calls: Vec<bool>,
}

/// A fake [`InputCapture`]: [`FakeCapture::emit`] plays the user's input.
#[derive(Debug, Clone, Default)]
pub struct FakeCapture(Arc<Mutex<CaptureState>>);

impl FakeCapture {
    /// Hands `event` to the sink, as the user's own mouse or keyboard would. Returns `false`
    /// when capture isn't running or the sink dropped it.
    pub fn emit(&self, event: CapturedEvent) -> bool {
        lock(&self.0)
            .sink
            .as_ref()
            .is_some_and(|sink| sink.push(event))
    }

    /// Ends swallowing by itself and reports [`CapturedEvent::CaptureLost`], as when a
    /// Wayland compositor ends a kept capture. Returns `false` when capture isn't running or
    /// the sink dropped the report.
    pub fn lose(&self) -> bool {
        let mut state = lock(&self.0);
        state.swallowing = false;
        state
            .sink
            .as_ref()
            .is_some_and(|sink| sink.push(CapturedEvent::CaptureLost))
    }

    /// Whether capture is running.
    #[must_use]
    pub fn is_running(&self) -> bool {
        lock(&self.0).sink.is_some()
    }

    /// Whether local input is being swallowed.
    #[must_use]
    pub fn is_swallowing(&self) -> bool {
        lock(&self.0).swallowing
    }
    /// Whether the local pointer is hidden.
    #[must_use]
    pub fn is_pointer_hidden(&self) -> bool {
        lock(&self.0).pointer_hidden
    }

    /// Every [`InputCapture::set_pointer_hidden`] call since the last take, oldest first.
    pub fn take_hide_calls(&self) -> Vec<bool> {
        core::mem::take(&mut lock(&self.0).hide_calls)
    }
}

impl InputCapture for FakeCapture {
    fn start(&mut self, sink: Sink<CapturedEvent>) -> Result<(), PlatformError> {
        let mut state = lock(&self.0);
        state.sink = Some(sink);
        state.swallowing = false;
        Ok(())
    }

    fn set_swallow(&mut self, swallow: bool) -> Result<(), PlatformError> {
        let mut state = lock(&self.0);
        if state.sink.is_none() {
            return Err(PlatformError::NotRunning);
        }
        state.swallowing = swallow;
        Ok(())
    }

    fn set_pointer_hidden(&mut self, hidden: bool) -> Result<(), PlatformError> {
        let mut state = lock(&self.0);
        if state.sink.is_none() {
            return Err(PlatformError::NotRunning);
        }
        state.pointer_hidden = hidden;
        state.hide_calls.push(hidden);
        Ok(())
    }

    fn stop(&mut self) -> Result<(), PlatformError> {
        let mut state = lock(&self.0);
        state.sink = None;
        state.swallowing = false;
        state.pointer_hidden = false;
        Ok(())
    }
}

/// One call a [`FakeInject`] received.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Injected {
    /// [`InputInject::move_to`].
    MoveTo(Position),
    /// [`InputInject::motion`].
    Motion(PointerMotion),
    /// [`InputInject::button`].
    Button(ButtonEvent),
    /// [`InputInject::wheel`].
    Wheel(Wheel),
    /// [`InputInject::key`].
    Key(KeyEvent),
    /// [`InputInject::set_pointer_shown`].
    PointerShown(bool),
}

#[derive(Debug, Default)]
struct InjectState {
    injected: Vec<Injected>,
    failures: usize,
}

/// A fake [`InputInject`] that records each call, and can be made to fail.
#[derive(Debug, Clone, Default)]
pub struct FakeInject(Arc<Mutex<InjectState>>);

impl FakeInject {
    /// Every call recorded since the last take, oldest first; the record is then empty.
    pub fn take(&self) -> Vec<Injected> {
        core::mem::take(&mut lock(&self.0).injected)
    }

    /// Makes the next `calls` calls fail with [`PlatformError::Os`], unrecorded.
    pub fn fail_next(&self, calls: usize) {
        lock(&self.0).failures = calls;
    }

    fn record(&self, call: Injected) -> Result<(), PlatformError> {
        let mut state = lock(&self.0);
        if state.failures > 0 {
            state.failures -= 1;
            return Err(PlatformError::Os {
                op: "fake inject",
                message: String::from("failed on purpose"),
            });
        }
        state.injected.push(call);
        Ok(())
    }
}

impl InputInject for FakeInject {
    fn move_to(&mut self, at: Position) -> Result<(), PlatformError> {
        self.record(Injected::MoveTo(at))
    }

    fn motion(&mut self, by: PointerMotion) -> Result<(), PlatformError> {
        self.record(Injected::Motion(by))
    }

    fn button(&mut self, event: ButtonEvent) -> Result<(), PlatformError> {
        self.record(Injected::Button(event))
    }

    fn wheel(&mut self, wheel: Wheel) -> Result<(), PlatformError> {
        self.record(Injected::Wheel(wheel))
    }

    fn key(&mut self, event: KeyEvent) -> Result<(), PlatformError> {
        self.record(Injected::Key(event))
    }

    fn set_pointer_shown(&mut self, shown: bool) -> Result<(), PlatformError> {
        self.record(Injected::PointerShown(shown))
    }
}

#[derive(Debug, Default)]
struct ClipboardState {
    content: Option<ClipboardContent>,
    sink: Option<Sink<ClipboardChanged>>,
}

/// A fake [`Clipboard`]: [`FakeClipboard::user_copies`] plays the user's copy.
#[derive(Debug, Clone, Default)]
pub struct FakeClipboard(Arc<Mutex<ClipboardState>>);

impl FakeClipboard {
    /// The user copies `content` on this PC: it goes on the clipboard and the watcher is
    /// told.
    pub fn user_copies(&self, content: ClipboardContent) {
        let mut state = lock(&self.0);
        state.content = Some(content);
        if let Some(sink) = &state.sink {
            sink.push(ClipboardChanged);
        }
    }

    /// What the clipboard holds.
    #[must_use]
    pub fn content(&self) -> Option<ClipboardContent> {
        lock(&self.0).content.clone()
    }
}

impl Clipboard for FakeClipboard {
    fn read(&mut self) -> Result<Option<ClipboardContent>, PlatformError> {
        Ok(self.content())
    }

    fn write(&mut self, content: &ClipboardContent) -> Result<(), PlatformError> {
        lock(&self.0).content = Some(content.clone());
        Ok(())
    }

    fn watch(&mut self, sink: Sink<ClipboardChanged>) -> Result<(), PlatformError> {
        lock(&self.0).sink = Some(sink);
        Ok(())
    }
}

#[derive(Debug, Default)]
struct DragState {
    dragging: Option<Vec<PathBuf>>,
    ended: usize,
}

/// A fake [`DragDrop`]: [`FakeDragDrop::user_drags`] plays the user's drag.
#[derive(Debug, Clone, Default)]
pub struct FakeDragDrop(Arc<Mutex<DragState>>);

impl FakeDragDrop {
    /// The user starts dragging `files`, or stops dragging with `None`.
    pub fn user_drags(&self, files: Option<Vec<PathBuf>>) {
        lock(&self.0).dragging = files;
    }

    /// How many drags [`DragDrop::end_drag`] ended.
    #[must_use]
    pub fn ended(&self) -> usize {
        lock(&self.0).ended
    }
}

impl DragDrop for FakeDragDrop {
    fn dragged_files(&mut self) -> Result<Option<Vec<PathBuf>>, PlatformError> {
        Ok(lock(&self.0).dragging.clone())
    }

    fn end_drag(&mut self) -> Result<(), PlatformError> {
        let mut state = lock(&self.0);
        if state.dragging.take().is_some() {
            state.ended += 1;
        }
        Ok(())
    }
}

#[derive(Debug, Default)]
struct DisplaysState {
    monitors: Option<Monitors>,
    sink: Option<Sink<DisplaysChanged>>,
}

/// A fake [`Displays`]: [`FakeDisplays::set_monitors`] plays a change in the display
/// settings. It starts with no monitors.
#[derive(Debug, Clone, Default)]
pub struct FakeDisplays(Arc<Mutex<DisplaysState>>);

impl FakeDisplays {
    /// The display settings now list `monitors`; the watcher is told.
    pub fn set_monitors(&self, monitors: Monitors) {
        let mut state = lock(&self.0);
        state.monitors = Some(monitors);
        if let Some(sink) = &state.sink {
            sink.push(DisplaysChanged);
        }
    }
}

impl Displays for FakeDisplays {
    fn monitors(&mut self) -> Result<Monitors, PlatformError> {
        Ok(lock(&self.0)
            .monitors
            .clone()
            .unwrap_or_else(|| Monitors(Vec::new())))
    }

    fn watch(&mut self, sink: Sink<DisplaysChanged>) -> Result<(), PlatformError> {
        lock(&self.0).sink = Some(sink);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use jc_proto::msg::{Monitor, Orientation, Press, ScanCode};

    use super::*;
    use crate::platform::sink;

    #[test]
    fn capture_reaches_the_sink_only_while_running() {
        let fake = FakeCapture::default();
        let mut capture: Box<dyn InputCapture> = Box::new(fake.clone());
        let event = CapturedEvent::Key(KeyEvent {
            key: ScanCode(0x001E),
            press: Press::Down,
        });
        assert!(!fake.emit(event));
        assert_eq!(capture.set_swallow(true), Err(PlatformError::NotRunning));
        assert_eq!(
            capture.set_pointer_hidden(true),
            Err(PlatformError::NotRunning)
        );

        let (events, received) = sink(8);
        capture.start(events).expect("starts");
        assert!(fake.emit(event));
        capture.set_swallow(true).expect("swallows");
        assert!(fake.is_swallowing());
        assert!(fake.emit(CapturedEvent::Motion(PointerMotion { dx: 4, dy: 0 })));
        capture.set_pointer_hidden(true).expect("hides");
        assert!(fake.is_pointer_hidden());
        capture.stop().expect("stops");
        assert!(!fake.is_running());
        assert!(!fake.is_swallowing());
        assert!(
            !fake.is_pointer_hidden(),
            "stopping shows the pointer again"
        );
        assert_eq!(fake.take_hide_calls(), [true]);
        assert!(!fake.emit(event));

        assert_eq!(
            received.try_iter().collect::<Vec<_>>(),
            [event, CapturedEvent::Motion(PointerMotion { dx: 4, dy: 0 })]
        );
    }

    #[test]
    fn a_lost_capture_stops_swallowing_and_says_so() {
        let fake = FakeCapture::default();
        let mut capture: Box<dyn InputCapture> = Box::new(fake.clone());
        assert!(!fake.lose());
        let (events, received) = sink(8);
        capture.start(events).expect("starts");
        capture.set_swallow(true).expect("swallows");
        assert!(fake.lose());
        assert!(!fake.is_swallowing());
        assert_eq!(
            received.try_iter().collect::<Vec<_>>(),
            [CapturedEvent::CaptureLost]
        );
    }

    #[test]
    fn only_the_users_copies_are_reported() {
        let fake = FakeClipboard::default();
        let mut clipboard: Box<dyn Clipboard> = Box::new(fake.clone());
        let (changes, received) = sink(4);
        clipboard.watch(changes).expect("watches");
        assert_eq!(clipboard.read().expect("reads"), None);

        clipboard
            .write(&ClipboardContent::Text(String::from("from a peer")))
            .expect("writes");
        assert!(received.try_recv().is_err());

        fake.user_copies(ClipboardContent::Png(vec![0x89, b'P', b'N', b'G']));
        assert_eq!(received.try_recv(), Ok(ClipboardChanged));
        assert_eq!(
            clipboard.read().expect("reads"),
            Some(ClipboardContent::Png(vec![0x89, b'P', b'N', b'G']))
        );
    }

    #[test]
    fn clipboard_content_debugs_without_the_content() {
        let text = format!("{:?}", ClipboardContent::Text(String::from("hunter2")));
        assert_eq!(text, "Text(7 bytes)");
    }

    #[test]
    fn a_drag_is_seen_until_it_ends() {
        let fake = FakeDragDrop::default();
        let mut drag: Box<dyn DragDrop> = Box::new(fake.clone());
        assert_eq!(drag.dragged_files().expect("reads"), None);
        drag.end_drag().expect("nothing to end");
        assert_eq!(fake.ended(), 0);

        let files = vec![PathBuf::from("big.iso")];
        fake.user_drags(Some(files.clone()));
        assert_eq!(drag.dragged_files().expect("reads"), Some(files));
        drag.end_drag().expect("ends");
        assert_eq!(fake.ended(), 1);
        assert_eq!(drag.dragged_files().expect("reads"), None);
    }

    #[test]
    fn a_monitor_change_is_reported() {
        let fake = FakeDisplays::default();
        let mut displays: Box<dyn Displays> = Box::new(fake.clone());
        assert_eq!(displays.monitors().expect("reads"), Monitors(Vec::new()));
        let (changes, received) = sink(1);
        displays.watch(changes).expect("watches");

        let monitors = Monitors(vec![Monitor {
            name: String::from("main"),
            origin: Position { x: 0, y: 0 },
            width: 1920,
            height: 1080,
            orientation: Orientation::Landscape,
            primary: true,
            scale_percent: 100,
        }]);
        fake.set_monitors(monitors.clone());
        assert_eq!(received.try_recv(), Ok(DisplaysChanged));
        assert_eq!(displays.monitors().expect("reads"), monitors);
    }
}
