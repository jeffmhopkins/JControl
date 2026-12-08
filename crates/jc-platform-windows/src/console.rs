//! The console of the program that started JControl, for `jcontrol mcp` and its messages.
//!
//! JControl is a GUI-subsystem program, so starting it from Explorer, the Start menu or at
//! sign-in opens no console window. The price is that Windows gives it no console of its
//! own: when it is started from a terminal with nothing redirected, it has no stderr.
//! `jcontrol mcp` calls [`attach_parent_console`] to borrow the terminal's console in that
//! case, so `jcontrol mcp --help` and the first-start fingerprint still show there. The tray
//! app never calls it: an attached process ends when its console closes. An MCP client that starts
//! `jcontrol mcp` passes pipes, which are kept as they are.

use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
use windows_sys::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE,
};

/// Attaches to the console of the process that started this one, when this process has no
/// stderr of its own and that process has a console. Does nothing otherwise: a redirected
/// stderr, such as an MCP client's pipe, is kept, and a start from Explorer stays windowless.
pub fn attach_parent_console() {
    // SAFETY: GetStdHandle takes a constant handle id and only reads this process's table.
    let stderr = unsafe { GetStdHandle(STD_ERROR_HANDLE) };
    if !stderr.is_null() && stderr != INVALID_HANDLE_VALUE {
        return;
    }
    // SAFETY: AttachConsole takes a process id constant and touches no memory of ours. It
    // fails harmlessly when the parent has no console or this process already has one.
    unsafe {
        AttachConsole(ATTACH_PARENT_PROCESS);
    }
}
