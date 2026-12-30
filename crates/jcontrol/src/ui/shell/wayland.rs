//! The settings window on a Wayland session, where an app can't hide, raise or unminimize a
//! window: winit ignores all three. So the close button closes the window for good, the shell
//! carries on without one, and the tray, or a PC or agent asking to pair, opens a new one.
//! At sign-in no window is opened at all.
//!
//! One [`Shell`] and one egui context live through every window, so the pages keep their
//! state. While no window is open this thread sleeps until the context is asked to repaint,
//! which is how the core, the tray and the updater wake the shell. The agent banner, a child
//! of the settings window while that is open, then gets a window of its own.

use std::io::Read;
use std::num::NonZeroUsize;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::time::Instant;

use eframe::egui::epaint::TextureAtlas;
use eframe::egui::{Context, RawInput, TextureId, Ui, ViewportCommand, epaint::ImageDelta};

use super::link::{ShellCommand, ShellLink};
use super::state::WindowEffect;
use super::{Shell, TITLE, window_options};
use crate::tray::menu::TrayAction;
use crate::ui::banner;
use crate::ui::theme::Palette;

/// What this process shows now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Showing {
    /// The settings window.
    Window,
    /// Only the agent banner, in its own window: an agent is in control.
    Banner,
    /// The tray alone.
    Tray,
    /// Nothing: the user quit.
    Nothing,
}

/// What to show, given the shell's state.
fn showing(quitting: bool, shown: bool, agent: bool) -> Showing {
    match (quitting, shown, agent) {
        (true, ..) => Showing::Nothing,
        (_, true, _) => Showing::Window,
        (_, _, true) => Showing::Banner,
        _ => Showing::Tray,
    }
}

impl Shell {
    fn showing(&self) -> Showing {
        showing(self.state.quitting, self.shown, self.state.agent.is_some())
    }

    /// The settings window's close button, which here lets the window go.
    fn close_window(&mut self) {
        let (effect, command) = self.state.on_close(self.tray.is_some());
        self.send(command);
        if effect == WindowEffect::Hide {
            self.shown = false;
        }
    }
}

/// Runs the shell on this thread until the user quits, opening the window now unless `hidden`.
pub(super) fn run(link: ShellLink, hidden: bool) -> eframe::Result {
    let ctx = context();
    let mut shell = Shell::new(&ctx, link, hidden);
    let gone = watch_compositor(&ctx);
    loop {
        shell.reopen = false;
        let showing = shell.showing();
        match showing {
            Showing::Window => open(&ctx, window_options(true), &mut shell, showing)?,
            Showing::Banner => {
                let mut options = window_options(true);
                if let Some(control) = &shell.state.agent {
                    let pal = Palette::of(ctx.theme());
                    options.viewport =
                        banner::alone_window(&ctx, pal, &control.agent).with_app_id("jcontrol");
                }
                open(&ctx, options, &mut shell, showing)?;
            }
            Showing::Tray => wait_in_tray(&ctx, &mut shell, &gone),
            Showing::Nothing => return Ok(()),
        }
    }
}

/// A context set up as eframe sets up its own.
fn context() -> Context {
    let ctx = Context::default();
    ctx.set_embed_viewports(false);
    ctx.options_mut(|o| o.max_passes = NonZeroUsize::MIN.saturating_add(1));
    ctx
}

/// Opens one window and runs it until it closes.
fn open(
    ctx: &Context,
    options: eframe::NativeOptions,
    shell: &mut Shell,
    showing: Showing,
) -> eframe::Result {
    upload_fonts(ctx);
    let app = OpenWindow {
        shell,
        showing,
        leaving: false,
    };
    eframe::run_native_ext(
        TITLE,
        options,
        Some(ctx.clone()),
        Box::new(move |_| Ok(Box::new(app))),
    )
}

/// Queues the whole font texture for the next window: each has its own graphics context,
/// and egui only sends what changed since the last window drew.
fn upload_fonts(ctx: &Context) {
    let image = ctx.fonts(|f| f.image());
    ctx.tex_manager().write().set(
        TextureId::default(),
        ImageDelta::full(image, TextureAtlas::texture_options()),
    );
}

/// The settings window, or the banner's, while it is open.
struct OpenWindow<'a> {
    shell: &'a mut Shell,
    showing: Showing,
    /// The shell asked this window to close, so the close request isn't the user's.
    leaving: bool,
}

impl eframe::App for OpenWindow<'_> {
    fn logic(&mut self, ctx: &Context, frame: &mut eframe::Frame) {
        self.shell.tick(ctx, Some(frame));
        let closing = ctx.input(|i| i.viewport().close_requested());
        if closing && !self.leaving {
            match self.showing {
                Showing::Window => self.shell.close_window(),
                // The banner stays for as long as the agent is in control.
                _ => ctx.send_viewport_cmd(ViewportCommand::CancelClose),
            }
        }
        if self.shell.reopen || self.shell.showing() != self.showing {
            self.leaving = true;
            if !closing {
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
        }
    }

    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        if self.showing == Showing::Window {
            self.shell.ui(ui, frame);
            return;
        }
        let pal = Palette::of(ui.ctx().theme());
        if let Some(control) = &self.shell.state.agent
            && banner::show_alone(ui, pal, &control.agent)
        {
            self.shell.send(Some(ShellCommand::StopAgent));
        }
    }
}

/// Runs the shell without a window until there is something to show.
fn wait_in_tray(ctx: &Context, shell: &mut Shell, gone: &AtomicBool) {
    let (tx, wakes) = mpsc::channel();
    // Each window replaces this with its own.
    ctx.set_request_repaint_callback(move |info| {
        if let Some(at) = Instant::now().checked_add(info.delay) {
            let _ = tx.send(at);
        }
    });
    loop {
        // The first run also picks up what arrived while the last window closed.
        let _ = ctx.run_logic(&RawInput::default(), |ctx| shell.tick(ctx, None));
        if gone.load(Ordering::Acquire) && !shell.state.quitting {
            let (_, command) = shell.state.on_tray(TrayAction::Quit);
            shell.send(command);
        }
        if shell.showing() != Showing::Tray {
            return;
        }
        sleep_until_woken(&wakes);
    }
}

/// Sleeps until the earliest repaint asked for on `wakes` is due.
fn sleep_until_woken(wakes: &Receiver<Instant>) {
    let Ok(mut due) = wakes.recv() else { return };
    loop {
        match wakes.recv_timeout(due.saturating_duration_since(Instant::now())) {
            Ok(at) => due = due.min(at),
            Err(RecvTimeoutError::Timeout | RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Sets the flag, and wakes `ctx`, once the desktop's compositor goes away, as when the user
/// signs out. An open window notices by itself, but nothing reads the window's connection
/// while there is none, and JControl must not outlive its session.
fn watch_compositor(ctx: &Context) -> Arc<AtomicBool> {
    let gone = Arc::new(AtomicBool::new(false));
    // Without a socket to watch, the session's end still stops JControl as it does any app.
    if let Some(stream) = compositor_socket().and_then(|path| UnixStream::connect(path).ok()) {
        let (flag, ctx) = (Arc::clone(&gone), ctx.clone());
        let watch = move || {
            wait_for_end(stream);
            flag.store(true, Ordering::Release);
            ctx.request_repaint();
        };
        if let Err(e) = std::thread::Builder::new()
            .name("jc-compositor".to_owned())
            .spawn(watch)
        {
            eprintln!("jcontrol: can't watch for the end of the session: {e}");
        }
    }
    gone
}

/// The compositor's socket: `WAYLAND_DISPLAY`, in `XDG_RUNTIME_DIR` unless it is a whole path.
fn compositor_socket() -> Option<PathBuf> {
    let display = std::env::var_os("WAYLAND_DISPLAY").filter(|d| !d.is_empty())?;
    let dir = std::env::var_os("XDG_RUNTIME_DIR").unwrap_or_default();
    Some(PathBuf::from(dir).join(display))
}

/// Blocks until the other end closes `stream`. The compositor sends nothing to a client that
/// asked for nothing.
fn wait_for_end(mut stream: UnixStream) {
    let mut buf = [0; 64];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => return,
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::tray::Tray;
    use crate::tray::menu::TrayMenu;
    use crate::ui::shell::link::{self, CoreLink, ShellUpdate};
    use crate::ui::shell::state::ShellState;
    use crate::update::Updater;

    struct FakeTray;

    impl Tray for FakeTray {
        fn show(&mut self, _menu: &TrayMenu) {}
        fn set_dark(&mut self, _dark: bool) {}
    }

    /// A shell with a tray and its window open, the core's end, and the tray's clicks.
    fn shell(ctx: &Context) -> (Shell, CoreLink, mpsc::Sender<TrayAction>) {
        let (link, core) = link::pair();
        assert!(link.waker.set(ctx.clone()).is_ok());
        let (clicks, tray_actions) = mpsc::channel();
        let shell = Shell {
            state: ShellState::default(),
            link,
            tray: Some(Box::new(FakeTray)),
            tray_actions,
            dark: false,
            shown: true,
            reopen: false,
            updater: Updater::default(),
        };
        (shell, core, clicks)
    }

    #[test]
    fn closing_lets_the_window_go_and_the_tray_s_settings_opens_one() {
        let ctx = context();
        let (mut shell, _core, clicks) = shell(&ctx);
        assert_eq!(shell.showing(), Showing::Window);
        shell.close_window();
        assert_eq!(shell.showing(), Showing::Tray);

        let click = std::thread::spawn({
            let ctx = ctx.clone();
            move || {
                std::thread::sleep(Duration::from_millis(50));
                clicks.send(TrayAction::OpenSettings).expect("send");
                ctx.request_repaint();
            }
        });
        wait_in_tray(&ctx, &mut shell, &AtomicBool::new(false));
        assert_eq!(shell.showing(), Showing::Window);
        assert!(!shell.reopen, "there was no window to reopen");
        click.join().expect("click");
    }

    #[test]
    fn settings_reopens_a_window_that_is_not_in_front() {
        let ctx = context();
        let (mut shell, _core, clicks) = shell(&ctx);
        clicks.send(TrayAction::OpenSettings).expect("send");
        shell.tick(&ctx, None);
        assert!(shell.reopen);
        assert_eq!(shell.showing(), Showing::Window);
    }

    #[test]
    fn closing_without_a_tray_quits() {
        let ctx = context();
        let (mut shell, core, _clicks) = shell(&ctx);
        shell.tray = None;
        shell.close_window();
        assert_eq!(shell.showing(), Showing::Nothing);
        assert_eq!(core.commands.try_recv(), Ok(ShellCommand::Quit));
    }

    #[test]
    fn the_core_s_updates_are_read_with_no_window() {
        let ctx = context();
        let (mut shell, core, clicks) = shell(&ctx);
        shell.close_window();
        core.send(ShellUpdate::Paused(true)).expect("send");
        clicks.send(TrayAction::Quit).expect("send");
        wait_in_tray(&ctx, &mut shell, &AtomicBool::new(false));
        assert!(shell.state.paused);
        assert_eq!(shell.showing(), Showing::Nothing);
    }

    #[test]
    fn the_end_of_the_session_quits_with_no_window() {
        let ctx = context();
        let (mut shell, core, _clicks) = shell(&ctx);
        shell.close_window();
        wait_in_tray(&ctx, &mut shell, &AtomicBool::new(true));
        assert_eq!(shell.showing(), Showing::Nothing);
        assert_eq!(core.commands.try_recv(), Ok(ShellCommand::Quit));
    }

    #[test]
    fn a_closed_socket_ends_the_wait() {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        drop(theirs);
        wait_for_end(ours);
    }

    #[test]
    fn an_agent_in_control_shows_the_banner_without_the_window() {
        assert_eq!(showing(false, false, true), Showing::Banner);
        assert_eq!(showing(false, true, true), Showing::Window);
        assert_eq!(showing(true, true, true), Showing::Nothing);
    }

    #[test]
    fn each_window_gets_the_whole_font_texture() {
        let ctx = context();
        for _ in 0..2 {
            upload_fonts(&ctx);
            let mut out = ctx.run_ui(RawInput::default(), |ui| {
                ui.label("JControl");
            });
            let whole = out
                .textures_delta
                .set
                .get(&TextureId::default())
                .is_some_and(|deltas| deltas.iter().any(ImageDelta::is_whole));
            assert!(whole);
            out.textures_delta.clear();
        }
    }
}
