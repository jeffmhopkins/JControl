//! The binary: tray icon, settings window, wiring the crates together.
//!
//! Docs: CRATE-JCONTROL#overview

#[cfg(target_os = "linux")]
mod linux;
mod platform;
mod tray;
mod wire;

/// The settings window and its look.
mod ui {
    pub(crate) mod pages;
    pub(crate) mod prompt;
    pub(crate) mod shell;
    pub(crate) mod theme;
}

fn main() -> eframe::Result {
    let (shell, core) = ui::shell::link::pair();
    // The core runs on its own thread; the window works without it if it can't start.
    if let Err(e) = wire::pairing::start(core) {
        eprintln!("jcontrol: the core didn't start: {e}");
    }
    ui::shell::run(shell)
}
