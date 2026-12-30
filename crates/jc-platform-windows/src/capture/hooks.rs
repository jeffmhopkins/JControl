//! The hook thread's side: the low-level hooks, the window that hides the pointer, and the
//! state they share, which lives in a thread-local only this thread touches.

use std::cell::RefCell;
use std::ptr::null_mut;

use jc_core::msg::Position;
use jc_core::platform::{CapturedEvent, PlatformError, Sink};
use windows_sys::Win32::Devices::HumanInterfaceDevice::{
    GUID_DEVINTERFACE_KEYBOARD, GUID_DEVINTERFACE_MOUSE,
};
use windows_sys::Win32::Foundation::{
    ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows_sys::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::SystemInformation::GetTickCount;
use windows_sys::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, CreateWindowExW, DBT_DEVICEARRIVAL, DBT_DEVICEREMOVECOMPLETE,
    DBT_DEVTYP_DEVICEINTERFACE, DEV_BROADCAST_DEVICEINTERFACE_W, DEV_BROADCAST_HDR,
    DEVICE_NOTIFY_WINDOW_HANDLE, DefWindowProcW, DestroyWindow, EVENT_SYSTEM_DESKTOPSWITCH,
    GetCursorPos, HC_ACTION, HDEVNOTIFY, HHOOK, HOOKPROC, HWND_TOPMOST, KBDLLHOOKSTRUCT,
    LLKHF_EXTENDED, LLKHF_INJECTED, LLKHF_LOWER_IL_INJECTED, LLKHF_UP, LLMHF_INJECTED,
    LLMHF_LOWER_IL_INJECTED, LWA_ALPHA, MA_NOACTIVATE, MSLLHOOKSTRUCT, RegisterClassExW,
    RegisterDeviceNotificationW, SW_HIDE, SWP_NOACTIVATE, SWP_SHOWWINDOW, SetCursor, SetCursorPos,
    SetLayeredWindowAttributes, SetTimer, SetWindowPos, SetWindowsHookExW, ShowWindow,
    UnhookWindowsHookEx, UnregisterDeviceNotification, WH_KEYBOARD_LL, WH_MOUSE_LL,
    WINDOWS_HOOK_ID, WINEVENT_OUTOFCONTEXT, WM_DEVICECHANGE, WM_MOUSEACTIVATE, WM_SETCURSOR,
    WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
    WS_POPUP,
};

use windows_sys::core::GUID;

use super::Command;
use super::route::{self, Gone, Raw, Router, Watch};
use super::thread::os_error;
use crate::devices;

/// What the hooks read and change on each event.
struct State {
    router: Router,
    sink: Sink<CapturedEvent>,
    watch: Watch,
    hooks: Hooks,
    /// The hiding window, which [`Installed`] owns, for the desktop-switch hook.
    window: HWND,
}

thread_local! {
    /// The hooks' state. Only the hook thread touches it: its hooks, which Windows calls on
    /// that thread, and [`Installed`], which lives there.
    static STATE: RefCell<Option<State>> = const { RefCell::new(None) };
}

/// Runs `f` on the hooks' state. `None` when there is none, or it is in use further up this
/// thread's stack, which only a hook re-entered during a command could see.
fn with_state<R>(f: impl FnOnce(&mut State) -> R) -> Option<R> {
    STATE
        .try_with(|cell| {
            let mut state = cell.try_borrow_mut().ok()?;
            state.as_mut().map(f)
        })
        .ok()
        .flatten()
}

/// Routes one event and reports it, and says whether it reaches the local apps. Anything
/// unexpected lets the event through: a hook never swallows input it can't account for.
/// `before` is where the pointer was before a real move, read inside the hook.
fn deliver(raw: Raw, injected: bool, before: Option<Position>) -> bool {
    with_state(|state| {
        let verdict = state.router.route_from(raw, injected, before);
        if let Some(event) = verdict.report {
            // Never waits: a full sink drops the event and counts it (R-INPUT-002).
            state.sink.push(event);
        }
        verdict.pass
    })
    .unwrap_or(true)
}

/// Records that a hook was called, whatever for.
fn called() {
    let now = tick_count();
    with_state(|state| state.watch.saw(now));
}

/// The low-level mouse hook.
unsafe extern "system" fn mouse_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        called();
        // SAFETY: for HC_ACTION, Windows passes a valid MSLLHOOKSTRUCT in `lparam` for the
        // length of this call, and we only read it here.
        let info = unsafe { &*(lparam as *const MSLLHOOKSTRUCT) };
        let at = Position {
            x: info.pt.x,
            y: info.pt.y,
        };
        let message = u32::try_from(wparam).unwrap_or(0);
        if let Some(raw) = route::mouse(message, at, info.mouseData) {
            let injected = info.flags & (LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED) != 0;
            // Inside the hook, before a move takes effect, Windows still reports where the
            // pointer was, however it got there (#48). Only a real move needs it.
            let before = match raw {
                Raw::Move(_) if !injected => cursor(),
                _ => None,
            };
            if !deliver(raw, injected, before) {
                return 1;
            }
        }
    }
    // SAFETY: passes this hook's own arguments on, as every hook must when it doesn't
    // swallow the event; the hook handle is ignored since Windows 2000.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// The low-level keyboard hook.
unsafe extern "system" fn keyboard_proc(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    if code == HC_ACTION.cast_signed() {
        called();
        // SAFETY: for HC_ACTION, Windows passes a valid KBDLLHOOKSTRUCT in `lparam` for the
        // length of this call, and we only read it here.
        let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        let extended = info.flags & LLKHF_EXTENDED != 0;
        let up = info.flags & LLKHF_UP != 0;
        if let Some(raw) = route::key(info.vkCode, info.scanCode, extended, up) {
            let injected = info.flags & (LLKHF_INJECTED | LLKHF_LOWER_IL_INJECTED) != 0;
            if !deliver(raw, injected, None) {
                return 1;
            }
        }
    }
    // SAFETY: as in `mouse_proc`.
    unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) }
}

/// Called when another desktop takes input. When the lock screen, the sign-in screen or a
/// UAC prompt does, the low-level hooks see nothing more until it goes, so a pointer that
/// is on another PC comes home: the park ends, the hiding window goes, and the capture
/// reports [`CapturedEvent::CaptureLost`] (ADR-0030). The peer releases what it held.
unsafe extern "system" fn desktop_switched(
    _hook: HWINEVENTHOOK,
    _event: u32,
    _window: HWND,
    _object: i32,
    _child: i32,
    _thread: u32,
    _time: u32,
) {
    if crate::secure::input_on_default_desktop() {
        return;
    }
    with_state(|state| {
        if state.router.parked().is_some() {
            state.router.unpark(None);
            // SAFETY: `state.window` is this thread's own live window, as `Installed` keeps
            // it until after the state is cleared.
            unsafe { ShowWindow(state.window, SW_HIDE) };
            state.sink.push(CapturedEvent::CaptureLost);
        }
    });
}

/// The desktop-switch hook, removed on drop.
struct DesktopHook(HWINEVENTHOOK);

impl DesktopHook {
    fn new() -> Result<Self, PlatformError> {
        // SAFETY: an out-of-context hook for one event, on every process and thread, whose
        // procedure lives as long as the process; Windows calls it on this thread.
        let hook = unsafe {
            SetWinEventHook(
                EVENT_SYSTEM_DESKTOPSWITCH,
                EVENT_SYSTEM_DESKTOPSWITCH,
                null_mut(),
                Some(desktop_switched),
                0,
                0,
                WINEVENT_OUTOFCONTEXT,
            )
        };
        if hook.is_null() {
            return Err(os_error("SetWinEventHook"));
        }
        Ok(Self(hook))
    }
}

impl Drop for DesktopHook {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a hook this value installed and nothing else removes.
        unsafe { UnhookWinEvent(self.0) };
    }
}

/// An installed low-level hook, removed on drop.
struct Hook(HHOOK);

impl Hook {
    fn new(id: WINDOWS_HOOK_ID, proc: HOOKPROC) -> Result<Self, PlatformError> {
        // SAFETY: a null name asks for this process's own module, which holds `proc`.
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        // SAFETY: `proc` is a hook procedure of the right kind for `id`, and lives as long
        // as the process; thread id 0 with a low-level hook calls it on this thread.
        let hook = unsafe { SetWindowsHookExW(id, proc, module, 0) };
        if hook.is_null() {
            return Err(os_error("SetWindowsHookExW"));
        }
        Ok(Self(hook))
    }
}

impl Hook {
    /// Removes the hook. Whether it was still installed: Windows removes one by itself when
    /// its thread was too slow.
    fn remove(self) -> bool {
        let hook = std::mem::ManuallyDrop::new(self);
        // SAFETY: `hook.0` is a hook this value installed, and its drop, which would remove
        // it again, never runs.
        unsafe { UnhookWindowsHookEx(hook.0) != 0 }
    }
}

impl Drop for Hook {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a hook this value installed and nothing else removes.
        unsafe { UnhookWindowsHookEx(self.0) };
    }
}

/// The two low-level hooks.
struct Hooks {
    mouse: Hook,
    keyboard: Hook,
}

impl Hooks {
    fn new() -> Result<Self, PlatformError> {
        Ok(Self {
            mouse: Hook::new(WH_MOUSE_LL, Some(mouse_proc))?,
            keyboard: Hook::new(WH_KEYBOARD_LL, Some(keyboard_proc))?,
        })
    }

    /// Removes both. Whether both were still installed.
    fn remove(self) -> bool {
        let mouse = self.mouse.remove();
        let keyboard = self.keyboard.remove();
        mouse && keyboard
    }
}

/// Milliseconds since Windows started, wrapping.
fn tick_count() -> u32 {
    // SAFETY: GetTickCount has no preconditions.
    unsafe { GetTickCount() }
}

/// The tick count of the last input this sign-in got, from any device.
fn last_input() -> Option<u32> {
    let mut info = LASTINPUTINFO {
        cbSize: u32::try_from(size_of::<LASTINPUTINFO>()).unwrap_or(0),
        dwTime: 0,
    };
    // SAFETY: `info` is a LASTINPUTINFO with its size set, as the call requires.
    (unsafe { GetLastInputInfo(&raw mut info) } != 0).then_some(info.dwTime)
}

/// Installs fresh hooks when input came that the hooks weren't called for. Input no hook
/// is called for, such as touch, looks the same, so what was held is given up only when the
/// old hooks turn out to have been removed.
fn check_hooks(window: HWND) {
    let Some(last) = last_input() else {
        return;
    };
    if !with_state(|state| state.watch.missed(last)).unwrap_or(false)
        // The secure desktop's input never reaches the hooks, and needs none.
        || !crate::secure::input_on_default_desktop()
    {
        return;
    }
    // Both are installed before the old ones go, and this thread takes no input in between,
    // so none is missed or seen twice.
    let Ok(fresh) = Hooks::new() else {
        return;
    };
    let mut fresh = Some(fresh);
    let old = with_state(|state| {
        fresh
            .take()
            .map(|fresh| std::mem::replace(&mut state.hooks, fresh))
    })
    .flatten();
    let Some(old) = old else {
        return;
    };
    if !old.remove() {
        eprintln!("jcontrol: Windows had removed the input hooks; they are installed again");
        release_gone(Gone::Hooks);
    }
    // Without the hooks the mouse moved this PC's own pointer off the park. Microsoft doesn't
    // say what removing a hook Windows already removed answers, so this doesn't rely on it.
    if let Some(park) = with_state(|state| state.router.parked()).flatten() {
        let here = cursor();
        if here != Some(park) {
            with_state(|state| state.router.park(park, here));
            cover(window, park);
        }
    }
}

/// Reports the release of every key and button the peer holds whose own release may never
/// come (R-INPUT-001).
fn release_gone(gone: Gone) {
    with_state(|state| {
        for event in state.router.release_gone(gone) {
            state.sink.push(event);
        }
    });
}

/// Which kind of device a `WM_DEVICECHANGE` names, if it is a mouse or keyboard.
///
/// # Safety
/// `lparam` is the one Windows sent with an arrival or a completed removal.
unsafe fn device_kind(lparam: LPARAM) -> Option<Gone> {
    let header = lparam as *const DEV_BROADCAST_HDR;
    if header.is_null() {
        return None;
    }
    // SAFETY: by this function's contract, Windows passes a DEV_BROADCAST_HDR, valid for the
    // length of the message.
    if unsafe { (*header).dbch_devicetype } != DBT_DEVTYP_DEVICEINTERFACE {
        return None;
    }
    // SAFETY: its type says it is a DEV_BROADCAST_DEVICEINTERFACE_W, whose fixed part holds
    // the class; only that field is read.
    let class = unsafe { (*header.cast::<DEV_BROADCAST_DEVICEINTERFACE_W>()).dbcc_classguid };
    if same(&class, &GUID_DEVINTERFACE_KEYBOARD) {
        Some(Gone::Keyboard)
    } else if same(&class, &GUID_DEVINTERFACE_MOUSE) {
        Some(Gone::Mouse)
    } else {
        None
    }
}

/// Whether two GUIDs are equal.
fn same(a: &GUID, b: &GUID) -> bool {
    (a.data1, a.data2, a.data3, a.data4) == (b.data1, b.data2, b.data3, b.data4)
}

/// Windows' notices of one kind of device coming and going, sent to the hiding window; ended
/// on drop.
struct DeviceNotices(HDEVNOTIFY);

impl DeviceNotices {
    fn new(window: HWND, class: GUID) -> Result<Self, PlatformError> {
        let filter = DEV_BROADCAST_DEVICEINTERFACE_W {
            dbcc_size: u32::try_from(size_of::<DEV_BROADCAST_DEVICEINTERFACE_W>()).unwrap_or(0),
            dbcc_devicetype: DBT_DEVTYP_DEVICEINTERFACE,
            dbcc_classguid: class,
            ..DEV_BROADCAST_DEVICEINTERFACE_W::default()
        };
        // SAFETY: `window` is this thread's own live window, and `filter` a filled-in
        // DEV_BROADCAST_DEVICEINTERFACE_W that outlives the call, which copies it.
        let notices = unsafe {
            RegisterDeviceNotificationW(
                window,
                (&raw const filter).cast(),
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
        };
        if notices.is_null() {
            return Err(os_error("RegisterDeviceNotificationW"));
        }
        Ok(Self(notices))
    }
}

impl Drop for DeviceNotices {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a registration this value made and nothing else ends.
        unsafe { UnregisterDeviceNotification(self.0) };
    }
}

/// The hiding window's timer that runs [`check_hooks`].
const CHECK_TIMER: usize = 1;

/// How often it does, in milliseconds.
const CHECK_EVERY: u32 = 1_000;

/// The window class's name, NUL-terminated.
fn class_name() -> Vec<u16> {
    "JControlHiddenPointer\0".encode_utf16().collect()
}

/// The hiding window's procedure: no cursor over it, and clicking it never activates it. It
/// also gets the hook check's timer and the notices of devices coming and going.
unsafe extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_SETCURSOR => {
            // SAFETY: a null cursor hides the pointer while it is over this window only.
            unsafe { SetCursor(null_mut()) };
            1
        }
        WM_MOUSEACTIVATE => MA_NOACTIVATE as LRESULT,
        WM_TIMER if wparam == CHECK_TIMER => {
            check_hooks(window);
            0
        }
        WM_DEVICECHANGE => {
            let event = u32::try_from(wparam).unwrap_or(0);
            if matches!(event, DBT_DEVICEARRIVAL | DBT_DEVICEREMOVECOMPLETE) {
                // SAFETY: this is the `lparam` Windows sent with one of these two events.
                if let Some(gone) = unsafe { device_kind(lparam) } {
                    devices::changed();
                    // Windows doesn't say which device holds a key. Many mice and headsets
                    // list a keyboard too, so unplugging one lets go of a key held on the
                    // real keyboard: rare, and better than one held for good.
                    if event == DBT_DEVICEREMOVECOMPLETE {
                        release_gone(gone);
                    }
                }
            }
            // TRUE: nothing here objects to the change.
            1
        }
        // SAFETY: the default handling, with this message's own arguments.
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

/// The 1-by-1 pixel window that hides the pointer while the pointer is on it. Destroyed on
/// drop, and by Windows when its thread ends.
struct HidingWindow(HWND);

impl HidingWindow {
    fn new() -> Result<Self, PlatformError> {
        let class = class_name();
        // SAFETY: a null name asks for this process's own module.
        let module = unsafe { GetModuleHandleW(std::ptr::null()) };
        let class_info = WNDCLASSEXW {
            cbSize: u32::try_from(size_of::<WNDCLASSEXW>()).unwrap_or(0),
            lpfnWndProc: Some(window_proc),
            hInstance: module,
            // No class cursor, so nothing puts one back over this window.
            hCursor: null_mut(),
            lpszClassName: class.as_ptr(),
            ..WNDCLASSEXW::default()
        };
        // SAFETY: `class_info` is filled in and `class` outlives the call. A second start in
        // this process finds the class registered already, which is fine.
        if unsafe { RegisterClassExW(&raw const class_info) } == 0
            // SAFETY: reads this thread's last-error value.
            && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
        {
            return Err(os_error("RegisterClassExW"));
        }
        // SAFETY: the class is registered and `class` outlives the call; the window is a
        // hidden popup with no parent, menu or creation data.
        let window = unsafe {
            CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
                class.as_ptr(),
                std::ptr::null(),
                WS_POPUP,
                0,
                0,
                1,
                1,
                null_mut(),
                null_mut(),
                module,
                std::ptr::null(),
            )
        };
        if window.is_null() {
            return Err(os_error("CreateWindowExW"));
        }
        let window = Self(window);
        // Nearly transparent: an alpha of 1 can't be seen, but still takes the pointer, which
        // a fully transparent pixel would let through to the window below.
        // SAFETY: `window.0` is the layered window just created.
        if unsafe { SetLayeredWindowAttributes(window.0, 0, 1, LWA_ALPHA) } == 0 {
            return Err(os_error("SetLayeredWindowAttributes"));
        }
        Ok(window)
    }

    /// Shows the window over `at`, so the pointer there is hidden ([`cover`]).
    fn show_at(&self, at: Position) {
        cover(self.0, at);
    }

    /// Hides the window, and makes whatever is now under the pointer show it.
    fn hide(&self) {
        // SAFETY: `self.0` is this thread's own live window.
        unsafe { ShowWindow(self.0, SW_HIDE) };
        if let Some(at) = cursor() {
            set_cursor(at);
        }
    }
}

impl Drop for HidingWindow {
    fn drop(&mut self) {
        // SAFETY: `self.0` is a window this thread made and nothing else destroys.
        unsafe { DestroyWindow(self.0) };
    }
}

/// Shows the hiding `window` over `at`, above every window, without activating it, so the
/// pointer there is hidden.
fn cover(window: HWND, at: Position) {
    // SAFETY: `window` is this thread's own live window.
    unsafe {
        SetWindowPos(
            window,
            HWND_TOPMOST,
            at.x,
            at.y,
            1,
            1,
            SWP_NOACTIVATE | SWP_SHOWWINDOW,
        )
    };
    // Moving the pointer onto the spot it is already on makes Windows ask the window now
    // under it for a cursor at once.
    set_cursor(at);
    // That asking waits for this thread's message loop, after the command that called
    // this. The pointer is over this thread's window now, so clearing the cursor here
    // hides it before it is drawn on the new spot.
    // SAFETY: a null cursor hides the pointer while it is over this thread's window only.
    unsafe { SetCursor(null_mut()) };
}

/// Where the pointer is.
fn cursor() -> Option<Position> {
    let mut at = POINT::default();
    // SAFETY: `at` is a valid POINT to write into.
    (unsafe { GetCursorPos(&raw mut at) } != 0).then_some(Position { x: at.x, y: at.y })
}

/// Moves the pointer.
fn set_cursor(at: Position) {
    // SAFETY: SetCursorPos takes plain coordinates, clamped to the desktop.
    unsafe { SetCursorPos(at.x, at.y) };
}

/// The centre of the primary monitor.
fn primary_centre() -> Option<Position> {
    // SAFETY: MonitorFromPoint takes plain values; with this flag it always returns one.
    let monitor = unsafe { MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY) };
    let mut info = MONITORINFO {
        cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0),
        ..MONITORINFO::default()
    };
    // SAFETY: `info` is a MONITORINFO with its size set, as the call requires.
    if unsafe { GetMonitorInfoW(monitor, &raw mut info) } == 0 {
        return None;
    }
    let r = info.rcMonitor;
    Some(Position {
        x: r.left + (r.right - r.left) / 2,
        y: r.top + (r.bottom - r.top) / 2,
    })
}

/// The hooks and window, installed on the hook thread, and what only that thread changes.
/// Dropping it, on that thread, shows the pointer, puts it back where it was before
/// swallowing began, and removes the hooks.
pub(super) struct Installed {
    window: HidingWindow,
    /// Where the pointer was when swallowing began.
    return_to: Option<Position>,
    // Dropped after `drop` below has put things back and removed the input hooks.
    _desktop: DesktopHook,
    _keyboards: Option<DeviceNotices>,
    _mice: Option<DeviceNotices>,
    _watching: Option<devices::Watching>,
}

impl Installed {
    /// Installs the hooks on this thread, handing events to `sink`, input not swallowed.
    pub(super) fn new(sink: Sink<CapturedEvent>) -> Result<Self, PlatformError> {
        let window = HidingWindow::new()?;
        let hooks = Hooks::new()?;
        let desktop = DesktopHook::new()?;
        // Capture works without these, only without noticing an unplugged device or a
        // removed hook, so a refusal is no reason not to start.
        let keyboards = DeviceNotices::new(window.0, GUID_DEVINTERFACE_KEYBOARD).ok();
        let mice = DeviceNotices::new(window.0, GUID_DEVINTERFACE_MOUSE).ok();
        let watching = mice.is_some().then(devices::Watching::new);
        // SAFETY: `window.0` is this thread's own live window, and the timer goes with it; no
        // callback is passed, so the window gets WM_TIMER.
        unsafe { SetTimer(window.0, CHECK_TIMER, CHECK_EVERY, None) };
        // Until this runs, the hooks let everything through.
        STATE.with(|cell| {
            *cell.borrow_mut() = Some(State {
                router: Router::default(),
                sink,
                watch: Watch::new(tick_count()),
                hooks,
                window: window.0,
            });
        });
        Ok(Self {
            window,
            return_to: None,
            _desktop: desktop,
            _keyboards: keyboards,
            _mice: mice,
            _watching: watching,
        })
    }

    fn parked(&self) -> Option<Position> {
        with_state(|state| state.router.parked()).flatten()
    }

    /// Applies one command. OS calls here have no one to report a failure to; each one
    /// that fails leaves the pointer shown, since it is hidden only while on the window.
    pub(super) fn apply(&mut self, command: Command) {
        match command {
            Command::Sink(sink) => {
                with_state(|state| state.sink = sink);
            }
            Command::Swallow(true) if self.parked().is_none() => {
                let here = cursor();
                let Some(park) = primary_centre().or(here) else {
                    return;
                };
                with_state(|state| state.router.park(park, here));
                self.return_to = here;
                // The window goes on the park first, then the pointer onto it, so it is
                // never drawn there. A parked pointer is always hidden, whether or not
                // hiding was asked for yet: the swallow and the hide arrive as two
                // commands, which may be applied on two wakes.
                self.window.show_at(park);
            }
            Command::Swallow(false) if self.parked().is_some() => {
                let back = self.return_to.take();
                with_state(|state| state.router.unpark(back));
                // The pointer leaves the window's pixel first, which shows it where it
                // lands, and never on the park.
                if let Some(back) = back {
                    set_cursor(back);
                }
                // Then the window, which hid only the parked pointer, goes.
                self.window.hide();
            }
            Command::Swallow(_) => {}
            Command::Hide(true) => {
                // Parked, the window is on the park already. Not parked, this is a pointer
                // left behind by a peer's: the window goes under it where it stands, so it
                // shows again as soon as anything moves it off that pixel. A later park
                // moves the window there.
                if self.parked().is_none()
                    && let Some(at) = cursor()
                {
                    self.window.show_at(at);
                }
            }
            Command::Hide(false) => {
                // A parked pointer stays hidden until the park ends, which puts it back
                // first: hiding the window now would show it on the park.
                if self.parked().is_none() {
                    self.window.hide();
                }
            }
        }
    }
}

impl Drop for Installed {
    fn drop(&mut self) {
        self.apply(Command::Hide(false));
        self.apply(Command::Swallow(false));
        let _ = STATE.try_with(|cell| {
            if let Ok(mut state) = cell.try_borrow_mut() {
                *state = None;
            }
        });
    }
}
