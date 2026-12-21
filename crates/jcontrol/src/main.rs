//! The binary: tray icon, settings window, wiring the crates together, and the
//! `jcontrol mcp` subcommand.
//!
//! Without the `desktop` feature it is the headless build (ADR-0024): only
//! `jcontrol mcp --remote`, with no window, tray or keyring.
//!
//! Docs: CRATE-JCONTROL#overview

// A GUI-subsystem program on Windows, so starting it opens no console window; a start from
// a terminal opens none either, and only `jcontrol mcp` and the answers in `cli` (`--help`,
// `--version`) borrow the terminal's console (`jc_platform_windows::console`).
// Debug builds keep the console, for their logs.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(feature = "desktop")]
mod autostart;
mod cli;
#[cfg(all(target_os = "linux", feature = "desktop"))]
mod linux;
mod mcp_cmd;
#[cfg(feature = "desktop")]
mod platform;
#[cfg(unix)]
mod remote;
#[cfg(feature = "desktop")]
mod secure;
#[cfg(feature = "desktop")]
mod tray;
#[cfg(feature = "desktop")]
mod update;
#[cfg(feature = "desktop")]
mod wire;

/// The settings window and its look.
#[cfg(feature = "desktop")]
mod ui {
    pub(crate) mod banner;
    pub(crate) mod pages;
    pub(crate) mod prompt;
    pub(crate) mod shell;
    pub(crate) mod theme;
}

/// Answers the command lines that start no tray app: `jcontrol mcp`, `--help`, `--version`
/// and an argument it doesn't know. `None` starts the tray app.
fn answer(args: &[String]) -> Option<i32> {
    // `jcontrol mcp`: an agent's MCP server, with no window or tray (ADR-0017).
    if args.first().map(String::as_str) == Some(mcp_cmd::SUBCOMMAND) {
        // Only `jcontrol mcp` borrows a terminal's console: the tray app stays detached, so
        // closing the terminal it was started from doesn't end it.
        #[cfg(all(windows, feature = "desktop"))]
        jc_platform_windows::console::attach_parent_console();
        return Some(mcp_cmd::main(&args[1..]));
    }
    // The Windows secure-desktop helper's service, helper and elevated install (ADR-0030).
    #[cfg(feature = "desktop")]
    if let Some(code) = secure::answer(args) {
        return Some(code);
    }
    // `--help`, `--version` or an argument it doesn't know: answer on the terminal and
    // exit, never start a second tray app.
    cli::answer(args)
}

/// The headless build has no tray app: anything but `jcontrol mcp` is answered.
#[cfg(not(feature = "desktop"))]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(answer(&args).unwrap_or_else(cli::headless));
}

#[cfg(feature = "desktop")]
fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(code) = answer(&args) {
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
