<!-- @doc
id = "CRATE-JC-PLATFORM-WINDOWS"
title = "Crate jc-platform-windows"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-platform-windows`

> Input hooks and injection, clipboard and drag on Windows.

The package doc for [`crates/jc-platform-windows`](../../crates/jc-platform-windows/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-platform-windows/src/**"]
depends_on = ["ADR-0014"]
-->

- **Owns:** input hooks and injection, screen capture, the clipboard and drag on Windows, implementing `jc-core`'s traits.
- **Never:** holds session state.
- **Depends on:** `jc-core`, `windows-sys` and `png`, only when building for Windows ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Windows (`#![cfg(windows)]` at its root, and its dependencies under `[target.'cfg(windows)'.dependencies]`), so on any other OS it builds as an empty crate and `cargo test --workspace` stays green on Linux CI.

The crate's root declares `unsafe_code` once ([R-RUST-005](../../stacks/rust/RULES.md#R-RUST-005)): each Win32 call sits behind a safe function next to it ([R-RUST-007](../../stacks/rust/RULES.md#R-RUST-007)); injection's are in `src/inject/sys.rs`, the clipboard's in `src/clipboard/win32.rs`, where each handle is owned by a type that releases it on drop.

- **Injection** (`src/inject/`): `WindowsInject` implements `InputInject` with `SendInput`. An absolute move is normalized across the whole virtual desktop (`MOUSEEVENTF_VIRTUALDESK`), read afresh each move so a monitor change is counted; keys go by scan code with the extended flag from the `E0` prefix, except NumLock and Pause, which go by virtual key. Wrap it in `HeldInput` for [R-INPUT-001](../RULES.md#R-INPUT-001).
- **The pointer while controlled:** Windows hides the pointer on a PC with no mouse. While a peer is in control and Windows is hiding the pointer, `WindowsInject` turns on Mouse Keys, which makes Windows draw it, for this sign-in only; when control leaves, or on drop, the user's own Mouse Keys settings come back exactly. Windows counts as hiding it when it reports no mouse or Raw Input lists no real one (the Remote Desktop virtual mouse doesn't count), or when the cursor isn't showing and Windows suppressed it for touch or pen, or the mice can't be counted. A cursor that an app hid on purpose on a PC with a mouse is left alone, and so is a PC whose pointer shows. Before turning Mouse Keys on, the user's settings are written to `mouse-keys-restore` in the settings folder, whole (a temporary file renamed over it, so a crash never leaves part of one), and removed once they are back; if JControl died in between, the next `WindowsInject::new` puts them back, if Mouse Keys is still exactly as JControl set it.
- **Capture** (`src/capture/`): `WindowsCapture` implements `InputCapture` with low-level mouse and keyboard hooks on their own thread and message loop. The hooks read state only that thread touches, hand events to the `Sink` and return, never waiting ([R-INPUT-002](../RULES.md#R-INPUT-002)). While swallowing, the pointer is parked at the centre of the primary monitor and motion is reported relative to where it is before each move, as Windows reports it inside the hook, so a pointer moved off the park by any program, through `SetCursorPos` too, never makes it run away (#48); when that read fails, from the park or wherever injected input moved it since; a key or button comes up on the side it went down on, so no local app is left holding one. A button that went down locally and comes up while swallowing is still reported, since that release drops a file drag carried to the peer; `jc-core` sends it to no peer. Input that software injected always reaches the local apps.
- **Hiding the pointer while it is away:** a 1-by-1 pixel, nearly transparent, topmost window owned by the hook thread sits under the parked pointer and sets no cursor. Hiding asked for while not swallowing is for a pointer a peer's pointer left behind: the window goes under it where it stands, and `jc-core` asks to show it once the local mouse moves it. Nothing system-wide changes, so the pointer shows again as soon as it leaves that pixel, and Windows destroys the window when the thread or process ends, a crash included. On return, on stop and on drop the window is hidden and the pointer is put back where it left.
- **Monitors** (`src/displays.rs`): `WindowsDisplays` implements `Displays` from `EnumDisplayMonitors`, in physical pixels, named by the display settings' model names (`QueryDisplayConfig`) and ordered by display number. A hidden top-level window on its own thread hears `WM_DISPLAYCHANGE`.
- **Screenshots** (`src/screen/`): `WindowsScreen` implements `ScreenCapture`. Each capture checks that a monitor still covers exactly the asked monitor's rectangle (`MonitorFromRect`), copies it from the desktop in physical pixels with GDI (`BitBlt` with `CAPTUREBLT`, so layered windows show) into a top-down 32-bit DIB section, and returns it as an opaque RGB PNG. It runs only when asked and keeps nothing between calls: one still image, never a stream ([ADR-0019](../adr/0019-agent-clipboard-and-files.md)). A monitor with no area or a side over 32,767 pixels is refused as unsupported; one that went away, or the secure desktop (the lock screen or an elevation prompt) showing, fails with an OS error. The device contexts, the bitmap and its selection are owned by types in `src/screen/gdi.rs` that release them on drop.
- **Clipboard** (`src/clipboard/`): `WindowsClipboard` implements `jc-core`'s `Clipboard`. One `jc-clipboard` thread owns a hidden message-only window and makes every clipboard call, so what it writes has an owner window. The clipboard format listener posts it `WM_CLIPBOARDUPDATE` on each change. Text is `CF_UNICODETEXT`. An image is read from the registered `PNG` format when an app offers one, else from `CF_DIBV5` or `CF_DIB` converted to PNG, and written as both `PNG` and `CF_DIBV5`. When the clipboard holds text and an image, text wins. Copied files are `CF_HDROP`, a list of full paths (`read_files` and `write_files`, [ADR-0020](../adr/0020-files-on-the-shared-clipboard.md)); they are written with the registered `Preferred DropEffect` set to copy, so Explorer pastes a copy and never moves the landed files. After a write the thread keeps the clipboard's sequence number and drops the change notice carrying it, so a peer's copy is never reported back as the user's.
- **Other sharing apps** (`src/conflicts.rs`): `other_sharing_app` walks the process list (`CreateToolhelp32Snapshot`) for Mouse Without Borders, standalone or in PowerToys, which hooks the mouse too and fights JControl over the pointer.
- **Console** (`src/console.rs`): `attach_parent_console` attaches a GUI-subsystem `jcontrol.exe` to the console of the program that started it, when it has no stderr of its own (`GetStdHandle`, then `AttachConsole(ATTACH_PARENT_PROCESS)`). A redirected stderr, such as an MCP client's pipe, is kept, and a start from Explorer, which has no console, stays windowless.
- **Drag** (`src/drag/`): `WindowsDragDrop` implements `DragDrop`. Windows tells only a drop target which files an OLE drag carries, so when `jc-core` asks, the `jc-drag` thread (in OLE's single-threaded apartment) shows a 64-pixel, nearly transparent, topmost window under the pointer, with a hand-made COM `IDropTarget` registered on it (`src/drag/target.rs`). A drag under way there enters it within `LOOK_WAIT`: the target reads its `CF_HDROP` files and answers `DROPEFFECT_NONE`; otherwise the window hides at once. Ending the drag taps Escape with `SendInput` on the caller's thread, queued ahead of the release the crossing sends, which cancels it; should the release reach the drag first, it drops on the window, which accepts nothing. The window hides once the drag leaves it or drops on it, or after `SHOW_AT_MOST`.
