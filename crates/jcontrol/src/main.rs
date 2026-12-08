//! The binary: tray icon, settings window, wiring the crates together, and the
//! `jcontrol mcp` subcommand.
//!
//! Docs: CRATE-JCONTROL#overview

// A GUI-subsystem program on Windows, so starting it opens no console window; a start from
// a terminal opens none either, and only `jcontrol mcp` and the answers in `cli` (`--help`,
// `--version`) borrow the terminal's console (`jc_platform_windows::console`).
// Debug builds keep the console, for their logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod autostart;
mod cli;
#[cfg(target_os = "linux")]
mod linux;
mod mcp_cmd;
mod platform;
mod tray;
mod update;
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
    // `jcontrol mcp`: an agent's MCP server, with no window or tray (ADR-0017).
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some(mcp_cmd::SUBCOMMAND) {
        // Only `jcontrol mcp` borrows a terminal's console: the tray app stays detached, so
        // closing the terminal it was started from doesn't end it.
        #[cfg(windows)]
        jc_platform_windows::console::attach_parent_console();
        std::process::exit(mcp_cmd::main(&args[1..]));
    }
    // `--help`, `--version` or an argument it doesn't know: answer on the terminal and
    // exit, never start a second tray app.
    if let Some(code) = cli::answer(&args) {
        std::process::exit(code);
    }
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
