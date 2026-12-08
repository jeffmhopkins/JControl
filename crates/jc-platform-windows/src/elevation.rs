//! Elevation: whether this process runs as administrator, and starting a program at the
//! signed-in user's normal level from one that does.
//!
//! An elevated JControl hands its elevation to everything it starts. When it runs an update's
//! setup, setup starts the new JControl, which would run as administrator too: its local
//! channel then refuses every `jcontrol mcp` an agent starts normally. [`spawn_as_user`]
//! starts the program as a child of the desktop shell instead (Explorer, found by
//! `GetShellWindow`), with `PROC_THREAD_ATTRIBUTE_PARENT_PROCESS`, so it takes the shell's
//! token: the same user, at the normal level.

use std::ffi::{OsStr, c_void};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::path::Path;
use std::process::Command;

use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
use windows_sys::Win32::Security::{
    EqualSid, GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation,
    TokenUser,
};
use windows_sys::Win32::System::Threading::{
    CreateProcessW, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess,
    InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST, OpenProcess, OpenProcessToken,
    PROC_THREAD_ATTRIBUTE_PARENT_PROCESS, PROCESS_CREATE_PROCESS, PROCESS_INFORMATION,
    PROCESS_QUERY_LIMITED_INFORMATION, STARTUPINFOEXW, UpdateProcThreadAttribute,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};

/// How [`spawn_as_user`] started the program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Started {
    /// At this process's own level, which isn't elevated.
    AsThisProcess,
    /// Under the desktop shell, at the signed-in user's normal level.
    UnderShell,
    /// Elevated, as this process is: no shell of this user's could take it.
    Elevated,
}

/// Whether this process runs elevated, as administrator. `false` when it can't be read.
#[must_use]
pub fn is_elevated() -> bool {
    // SAFETY: the pseudo-handle for this process is always valid and needs no closing.
    let Some(token) = Owned::token(unsafe { GetCurrentProcess() }) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION { TokenIsElevated: 0 };
    let mut size = 0_u32;
    // SAFETY: `elevation` is a TOKEN_ELEVATION, whose size is passed, and outlives the call.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of_u32::<TOKEN_ELEVATION>(),
            &raw mut size,
        )
    };
    ok != 0 && elevation.TokenIsElevated != 0
}

/// Starts `program` with `args`, not elevated even when this process is: from an elevated
/// process, as a child of the signed-in user's desktop shell. When no shell of this user's
/// runs, or starting under it fails, the program starts as this process's child, elevated.
///
/// # Errors
///
/// The OS's error when the program couldn't be started at all.
pub fn spawn_as_user(program: &Path, args: &[&str]) -> io::Result<Started> {
    if !is_elevated() {
        Command::new(program).args(args).spawn()?;
        return Ok(Started::AsThisProcess);
    }
    if let Some(shell) = users_shell()
        && spawn_under(&shell, program, args).is_ok()
    {
        return Ok(Started::UnderShell);
    }
    Command::new(program).args(args).spawn()?;
    Ok(Started::Elevated)
}

/// The desktop shell's process, opened to be a parent, when it runs as this process's user.
fn users_shell() -> Option<Owned> {
    // SAFETY: takes no arguments; a null window means there is no shell.
    let window = unsafe { GetShellWindow() };
    if window.is_null() {
        return None;
    }
    let mut pid = 0_u32;
    // SAFETY: `window` came from GetShellWindow; `pid` is a valid place for the id.
    unsafe { GetWindowThreadProcessId(window, &raw mut pid) };
    if pid == 0 {
        return None;
    }
    // SAFETY: plain values; the handle, if any, is closed by `Owned`.
    let shell = unsafe {
        OpenProcess(
            PROCESS_CREATE_PROCESS | PROCESS_QUERY_LIMITED_INFORMATION,
            0,
            pid,
        )
    };
    if shell.is_null() {
        return None;
    }
    let shell = Owned(shell);
    // SAFETY: the pseudo-handle for this process needs no closing.
    let ours = unsafe { GetCurrentProcess() };
    same_user(shell.0, ours).then_some(shell)
}

/// Starts `program` as a child of `parent`, which it takes its token from.
fn spawn_under(parent: &Owned, program: &Path, args: &[&str]) -> io::Result<()> {
    let mut attributes = ParentAttribute::new(parent)?;
    let mut info = STARTUPINFOEXW::default();
    info.StartupInfo.cb = size_of_u32::<STARTUPINFOEXW>();
    info.lpAttributeList = attributes.list();
    let application = wide(program.as_os_str());
    let mut line = wide(OsStr::new(&command_line(program, args)));
    let mut process = PROCESS_INFORMATION::default();
    // SAFETY: `application` and `line` are NUL-terminated UTF-16 buffers that outlive the
    // call, `line` writable as CreateProcessW requires; `info` is a STARTUPINFOEXW whose
    // attribute list `attributes` keeps alive; null security attributes, environment and
    // folder mean this process's own. The handles it returns are closed below.
    let ok = unsafe {
        CreateProcessW(
            application.as_ptr(),
            line.as_mut_ptr(),
            std::ptr::null(),
            std::ptr::null(),
            0,
            EXTENDED_STARTUPINFO_PRESENT,
            std::ptr::null(),
            std::ptr::null(),
            &raw const info.StartupInfo,
            &raw mut process,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    drop(Owned(process.hThread));
    drop(Owned(process.hProcess));
    Ok(())
}

/// A process-and-thread attribute list holding one attribute: the parent process. Deleted on
/// drop; it borrows the parent's handle, so it can't outlive it.
struct ParentAttribute<'a> {
    /// The list's memory; `u64`s keep it aligned.
    buffer: Vec<u64>,
    /// The handle the attribute points at, kept at a fixed address for the list's life.
    parent: Box<HANDLE>,
    _borrow: std::marker::PhantomData<&'a Owned>,
}

impl<'a> ParentAttribute<'a> {
    fn new(parent: &'a Owned) -> io::Result<Self> {
        let mut size = 0_usize;
        // SAFETY: a null list asks only for the size one attribute needs, written to `size`;
        // the call fails by design.
        unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &raw mut size) };
        if size == 0 {
            return Err(io::Error::last_os_error());
        }
        let mut this = Self {
            buffer: vec![0; size.div_ceil(8)],
            parent: Box::new(parent.0),
            _borrow: std::marker::PhantomData,
        };
        // SAFETY: `buffer` holds at least `size` bytes, aligned, and lives as long as `this`.
        if unsafe { InitializeProcThreadAttributeList(this.list(), 1, 0, &raw mut size) } == 0 {
            // Not initialized, so `Drop` must not delete it: forget the buffer instead.
            this.buffer = Vec::new();
            return Err(io::Error::last_os_error());
        }
        let value: *const HANDLE = &raw const *this.parent;
        // SAFETY: the list was initialized for one attribute; `value` points at a HANDLE, of
        // the size passed, that lives in its box as long as the list does.
        let ok = unsafe {
            UpdateProcThreadAttribute(
                this.list(),
                0,
                PROC_THREAD_ATTRIBUTE_PARENT_PROCESS as usize,
                value.cast::<c_void>(),
                size_of::<HANDLE>(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(this)
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.buffer.as_mut_ptr().cast()
    }
}

impl Drop for ParentAttribute<'_> {
    fn drop(&mut self) {
        if !self.buffer.is_empty() {
            // SAFETY: the buffer holds a list InitializeProcThreadAttributeList initialized,
            // deleted once, here.
            unsafe { DeleteProcThreadAttributeList(self.list()) };
        }
    }
}

/// A handle this module opened, closed on drop.
struct Owned(HANDLE);

impl Owned {
    /// `process`'s access token, opened to query.
    fn token(process: HANDLE) -> Option<Self> {
        let mut token: HANDLE = std::ptr::null_mut();
        // SAFETY: `process` is a valid process handle; `token` is a valid place for the out
        // handle, which `Owned` closes.
        (unsafe { OpenProcessToken(process, TOKEN_QUERY, &raw mut token) } != 0)
            .then_some(Self(token))
    }
}

impl Drop for Owned {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: the handle was opened by this module, is valid, and is closed once, here.
            unsafe { CloseHandle(self.0) };
        }
    }
}

/// The `TOKEN_USER` buffer of a process's token, or `None` if it can't be read. `u64`s keep
/// it aligned.
fn token_user(process: HANDLE) -> Option<Vec<u64>> {
    let token = Owned::token(process)?;
    let mut needed = 0_u32;
    // SAFETY: a null buffer of length 0 asks only for the size needed, written to `needed`.
    unsafe { GetTokenInformation(token.0, TokenUser, std::ptr::null_mut(), 0, &raw mut needed) };
    let words = usize::try_from(needed).ok()?.div_ceil(8);
    if words == 0 {
        return None;
    }
    let mut buffer = vec![0_u64; words];
    // SAFETY: `buffer` holds at least `needed` bytes, aligned for TOKEN_USER, and outlives
    // the call.
    let ok = unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            needed,
            &raw mut needed,
        )
    };
    (ok != 0).then_some(buffer)
}

/// Whether two processes run as the same user. `false` when either can't be read.
fn same_user(a: HANDLE, b: HANDLE) -> bool {
    let (Some(a), Some(b)) = (token_user(a), token_user(b)) else {
        return false;
    };
    // SAFETY: each buffer holds a TOKEN_USER that GetTokenInformation filled in, whose SID
    // points inside that same buffer, which lives until the end of this function.
    unsafe {
        let a = &*a.as_ptr().cast::<TOKEN_USER>();
        let b = &*b.as_ptr().cast::<TOKEN_USER>();
        EqualSid(a.User.Sid, b.User.Sid) != 0
    }
}

/// `program` and `args` as one command line, each quoted the way the C runtime and
/// `CommandLineToArgvW` read it back.
fn command_line(program: &Path, args: &[&str]) -> String {
    let mut line = String::new();
    quote(&program.to_string_lossy(), &mut line);
    for arg in args {
        line.push(' ');
        quote(arg, &mut line);
    }
    line
}

/// Appends `arg` to `line` in double quotes: backslashes before a quote, or before the
/// closing quote, are doubled, and each quote inside is escaped.
fn quote(arg: &str, line: &mut String) {
    line.push('"');
    let mut backslashes = 0_usize;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                line.extend(std::iter::repeat_n('\\', backslashes * 2 + 1));
                backslashes = 0;
            }
            _ => {
                line.extend(std::iter::repeat_n('\\', backslashes));
                backslashes = 0;
            }
        }
        if c != '\\' {
            line.push(c);
        }
    }
    line.extend(std::iter::repeat_n('\\', backslashes * 2));
    line.push('"');
}

/// `s` as NUL-terminated UTF-16.
fn wide(s: &OsStr) -> Vec<u16> {
    s.encode_wide().chain(std::iter::once(0)).collect()
}

/// `size_of::<T>()` as the `u32` Win32 structures take.
fn size_of_u32<T>() -> u32 {
    u32::try_from(size_of::<T>()).unwrap_or(u32::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_lines_quote_each_part_as_windows_reads_them() {
        assert_eq!(
            command_line(
                Path::new(r"C:\Users\Jo Smith\AppData\Local\Temp\setup.exe"),
                &["/S"]
            ),
            r#""C:\Users\Jo Smith\AppData\Local\Temp\setup.exe" "/S""#
        );
        let mut line = String::new();
        quote(r#"a\"b"#, &mut line);
        assert_eq!(line, r#""a\\\"b""#);
        let mut line = String::new();
        quote(r"C:\dir\", &mut line);
        assert_eq!(line, r#""C:\dir\\""#);
    }

    #[test]
    fn a_program_starts_and_says_at_which_level() {
        let cmd =
            std::env::var_os("ComSpec").unwrap_or_else(|| r"C:\Windows\System32\cmd.exe".into());
        let started = spawn_as_user(Path::new(&cmd), &["/c", "exit", "0"]).expect("started");
        if is_elevated() {
            assert_ne!(started, Started::AsThisProcess);
        } else {
            assert_eq!(started, Started::AsThisProcess);
        }
    }

    #[test]
    fn this_process_runs_as_the_same_user_as_itself() {
        // SAFETY: the pseudo-handle for this process needs no closing.
        let ours = unsafe { GetCurrentProcess() };
        assert!(same_user(ours, ours));
    }
}
