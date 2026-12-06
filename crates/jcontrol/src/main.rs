//! The binary: tray icon, settings window, wiring the crates together.
//!
//! Docs: CRATE-JCONTROL#overview

mod autostart;
#[cfg(target_os = "linux")]
mod linux;
mod platform;
mod tray;
mod wire;

/// The settings window and its look.
mod ui {
    pub(crate) mod banner;
    pub(crate) mod pages;
    pub(crate) mod prompt;
    pub(crate) mod shell;
    pub(crate) mod theme;
}

fn main() -> eframe::Result {
    // On by default: the first run adds the sign-in entry; later runs leave the user's choice.
    if let Err(e) = autostart::apply_default() {
        eprintln!("jcontrol: couldn't set up starting at sign-in: {e}");
    }
    let (shell, core) = ui::shell::link::pair();
    // The core runs on its own thread; the window works without it if it can't start.
    if let Err(e) = wire::pairing::start(core) {
        eprintln!("jcontrol: the core didn't start: {e}");
    }
    ui::shell::run(shell)
}
