//! The binary: tray icon, settings window, wiring the crates together.
//!
//! Docs: CRATE-JCONTROL#overview

#[cfg(target_os = "linux")]
mod linux;
mod tray;

/// The settings window and its look.
mod ui {
    pub(crate) mod pages;
    pub(crate) mod shell;
    pub(crate) mod theme;
}

fn main() -> eframe::Result {
    let (shell, _core) = ui::shell::link::pair();
    // The core's end stays open while the window runs; the wiring rows hand it to jc-core.
    ui::shell::run(shell)
}
