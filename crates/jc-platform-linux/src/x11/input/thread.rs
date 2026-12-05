//! [`EventThread`]: a thread that reads one X11 connection's events, and can be told to stop.
//!
//! A blocked `wait_for_event` can't be interrupted, so stopping sends a client message to a
//! window of this thread's own: the X server hands it back on the same connection, the thread
//! wakes, sees the stop flag and ends.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;

use jc_core::platform::PlatformError;
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::{
    AtomEnum, ClientMessageEvent, ConnectionExt, CreateWindowAux, EventMask, Window, WindowClass,
};
use x11rb::rust_connection::RustConnection;

use super::os_error;

/// A running event thread. Dropping it stops it.
#[derive(Debug)]
pub(crate) struct EventThread {
    conn: Arc<RustConnection>,
    window: Window,
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl EventThread {
    /// Starts a thread named `name` that hands each event of `conn` to `on_event`, except its
    /// own wake-ups. It ends when stopped or when the connection breaks.
    ///
    /// # Errors
    /// [`PlatformError::Os`] when the wake window or the thread could not be made.
    pub(crate) fn spawn<F>(
        conn: &Arc<RustConnection>,
        root: Window,
        name: &str,
        mut on_event: F,
    ) -> Result<Self, PlatformError>
    where
        F: FnMut(&RustConnection, Event) + Send + 'static,
    {
        let window = conn.generate_id().map_err(os_error("XAllocID"))?;
        conn.create_window(
            0,
            window,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new().override_redirect(1),
        )
        .map_err(os_error("XCreateWindow"))?;
        conn.flush().map_err(os_error("XFlush"))?;

        let stop = Arc::new(AtomicBool::new(false));
        let thread_conn = Arc::clone(conn);
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name(name.to_owned())
            .spawn(move || {
                while let Ok(event) = thread_conn.wait_for_event() {
                    if let Event::ClientMessage(message) = &event
                        && message.window == window
                    {
                        if thread_stop.load(Ordering::Acquire) {
                            return;
                        }
                        continue;
                    }
                    on_event(&thread_conn, event);
                }
            })
            .map_err(os_error("spawn thread"))?;
        Ok(Self {
            conn: Arc::clone(conn),
            window,
            stop,
            handle: Some(handle),
        })
    }

    /// Stops the thread and waits for it to end.
    pub(crate) fn stop(mut self) {
        self.shut_down();
    }

    fn shut_down(&mut self) {
        let Some(handle) = self.handle.take() else {
            return;
        };
        self.stop.store(true, Ordering::Release);
        let wake = ClientMessageEvent::new(32, self.window, AtomEnum::ANY, [0_u32; 5]);
        // A broken connection ends the thread by itself, so a failed send needs no handling.
        let _ = self
            .conn
            .send_event(false, self.window, EventMask::NO_EVENT, wake);
        let _ = self.conn.destroy_window(self.window);
        let _ = self.conn.flush();
        // A panic in the thread already ended it; there is nothing more to do here.
        let _ = handle.join();
    }
}

impl Drop for EventThread {
    fn drop(&mut self) {
        self.shut_down();
    }
}
