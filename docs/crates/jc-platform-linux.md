<!-- @doc
id = "CRATE-JC-PLATFORM-LINUX"
title = "Crate jc-platform-linux"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-platform-linux`

> Input, clipboard and drag on Linux: portals and libei on Wayland, XInput2 and XTest on X11.

The package doc for [`crates/jc-platform-linux`](../../crates/jc-platform-linux/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-platform-linux/src/**"]
depends_on = ["ADR-0014"]
-->

- **Owns:** input, screen capture, the clipboard and drag on Linux: portals and libei on Wayland, XInput2, XTest and XGetImage on X11, implementing `jc-core`'s traits.
- **Never:** holds session state.
- **Depends on:** `jc-core` (whose `msg` re-exports the `jc-proto` types its traits take), only when building for Linux ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)). On Wayland, `ashpd` for the portals and `reis` for libei ([ADR-0014](../adr/0014-architecture.md)); on KDE Plasma, `wayland-client` with `wayland-protocols` and `wayland-protocols-plasma` for the monitor list, which KWin offers only as Wayland outputs; `png` to read the Screenshot portal's file and write a monitor's screenshot.
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Linux (`#![cfg(target_os = "linux")]` at its root, and its dependencies under `[target.'cfg(target_os = "linux")'.dependencies]`), so on any other OS it builds as an empty crate.

Its modules, by desktop:

- **`wayland`** (GNOME on Wayland):
  - `wayland::capture`: `PortalCapture`, the `InputCapture` trait through the InputCapture portal, with pointer barriers on the desktop's outside edges (or only its crossing edges, once the runtime sets them), and libei for the captured events. The session is armed in the portal's documented order, with the libei connection open before the session is enabled: GNOME 50 refuses to enable it otherwise. The compositor captures when the pointer pushes against a barrier, reported as `PointerAt`; an activation the runtime doesn't swallow within 250 ms is released. The local pointer is hidden only while a capture is kept for a pointer on another PC; a request to show it releases the capture. A kept capture the compositor ends by itself (deactivated or disabled, or JControl's own disable when it moves the barriers), or a swallow asked for after the capture was released, is reported as `CaptureLost` and ends swallowing, so the next push against a barrier is a new activation rather than one kept silently (issue #37). A drag carried across loses its button release to the capture, since the compositor hands JControl every event while capturing: a release during a capture of a button not pressed during it marks that capture, and once it ends, however it ends, the `DragCanceller` set with `set_drag_canceller` taps Escape (through `WaylandInject::cancel_drag`), so the drag doesn't stay live in its app after the pointer comes home. The canceller runs on the capture thread, so it hands the tap to the injector's thread rather than waiting. If JControl exits or crashes the portal session closes and the compositor shows the pointer again.
  - `wayland::displays`: `GnomeDisplays`, the `Displays` trait from Mutter's display settings (`org.gnome.Mutter.DisplayConfig`), and `StageMap`, the one desktop-wide factor between the compositor's stage coordinates and JControl's desktop coordinates: 1 in Mutter's physical layout mode or with mixed scales, the shared scale when every monitor has the same one.
  - `wayland::drag`: `WaylandDragDrop`, the `DragDrop` trait, which always answers `Unsupported`: a Wayland drag offers its files only to the surface under the pointer, no portal carries drag data, and GNOME lets no client put a drop window there, so a drag crosses the edge as a plain pointer and carries nothing. Files dropped here from another PC need nothing from this crate.
  - `wayland::inject`: `WaylandInject`, the `InputInject` trait through the RemoteDesktop portal and libei; [Wayland injection](#wayland-inject) describes it.
  - `wayland::clipboard`: `WaylandClipboard`, the `Clipboard` trait through the Clipboard portal on that same RemoteDesktop session; [Wayland clipboard](#wayland-clipboard) describes it.
  - `wayland::screen`: `PortalScreen`, the `ScreenCapture` trait through the Screenshot portal, on GNOME and KDE Plasma alike: one non-interactive whole-desktop screenshot per request, never a stream ([ADR-0025](../adr/0025-agent-window-capture-and-focus.md)). The portal writes a PNG file and hands back its URI; the file is read and deleted at once, so nothing of it is kept. The image covers every monitor, so it is cut down to the monitor asked for by the monitor list `PortalScreen` is given, scaled when the image holds more pixels than the desktop has coordinates (GNOME with monitors at different scales) and resampled, nearest pixel, to the monitor's own size, so a point on the screenshot is the same point on the monitor. A declined prompt is `Denied`, a desktop without the portal `Unsupported`. `screen::image` holds the pure pixel work: cutting, PNG decoding of any colour type and depth, and encoding as opaque RGB.
  - `wayland::idle`: `GnomeIdle`, the time since the last input of any kind from Mutter's idle monitor (`org.gnome.Mutter.IdleMonitor`), on a thread of its own. The portal capture reports the user's input only while the pointer is away, so the agent wiring reads this while an agent is in control to see the user's own input. Without Mutter's idle monitor it is `Unsupported`. `GnomeIdle::ECHO` (40 ms) is how long after an injected input the idle time may still count it as the latest.
  - `wayland::kde` (KDE Plasma on Wayland): what KWin needs beyond GNOME, for the same portals and libei. `is_plasma` reads `XDG_CURRENT_DESKTOP`.
    - `wayland::kde::barriers`: KWin's InputCapture portal takes a barrier only along a whole screen edge that no other screen touches, and silently refuses any other (it lists it in `failed_barriers` and answers success; the capture logs each refused barrier's position, so a layout that never crosses leaves a trace). `barriers` has the same shape as `wayland::capture::barriers::barriers`, but chooses the whole screen edges a crossing edge overlaps instead of cutting them down to it; a push against the part of such an edge where no PC lies is released after 250 ms like any edge that leads nowhere. An edge another screen touches in part can carry no barrier on KWin. `accepted` is KWin's rule, which the tests check every barrier against.
    - `wayland::kde::screen`: `PlasmaScreen`, `PortalScreen` cut by `PlasmaDisplays`: `xdg-desktop-portal-kde` answers the same Screenshot portal with KWin's image of the whole workspace.
    - `wayland::kde::idle`: `PlasmaIdle`, the time since the last input from KWin's `ext_idle_notify_v1`, since KWin's `GetSessionIdleTime` answers 0 on Wayland. A notification with a 50 ms timeout says `idled` after that long without input and `resumed` at the next; idle, the last input was 50 ms before `idled`, and active it counts as now, so `PlasmaIdle::ECHO`, how long after an injected input it may still count it, is 90 ms. Version 2's input notification ignores idle inhibitors such as a playing video; with only version 1 a video holds it active. A thread of its own polls the Wayland socket and ends once the reader has gone. Without the protocol or a seat it is `Unsupported`.
    - `wayland::kde::displays`: `PlasmaDisplays`, the `Displays` trait from the compositor's `wl_output` (connector, description, current mode, transform) and `zxdg_output_v1` (the rectangle in KWin's logical space), ordered by `kde_output_order_v1` where KWin offers it, whose first output is the primary. A thread of its own holds the Wayland connection; each output's `done` is a change. Its `stage_map` applies GNOME's logical-mode rule: one scale on every monitor makes that scale the factor, mixed scales keep the desktop logical.
- **`x11`** (Xorg), through `x11rb` with no unsafe code:
  - `x11::input`: `X11Input` opens two connections, one for capture's events, grabs and pointer queries and one for injection, and hands out `X11Capture` and `X11Inject`; both set the pointer's visibility through the injection connection, so that one X client owns it. `X11Capture` reads XInput2 raw events on the root window; while input is swallowed it grabs the pointer and keyboard, parks the pointer at the centre of its monitor, reports each motion as the distance from there, and takes keys from the keyboard grab, which carries key repeats. Keys and buttons from the X server's XTest devices were injected, so capture doesn't report them; their motion, while input is local, is reported as `InjectedAt`, which never crosses an edge. `X11Inject` plays input through XTest: keys by evdev key code plus 8 (`keymap.rs` maps them to and from scan codes), the wheel as clicks of buttons 4 to 7, adding up fractions of a notch. The pointer is hidden with XFixes only while capture asks and injection doesn't, so the PC the pointer is on always shows it; the X server drops a client's hide and its grabs when its connection closes, so no pointer stays hidden or grabbed after JControl exits or crashes.
  - `x11::screen`: `X11Screen`, the `ScreenCapture` trait through `GetImage` of the monitor's rectangle of the root window, on a connection of its own, in the root's physical pixels; the reply is read by the root visual's channel masks, in the server's byte order and scanline padding, and encoded as opaque RGB PNG. A root of other than 24 or 32 bits of true colour is `Unsupported`. X11 asks nobody, and nothing is kept between calls. `x11::screen::windows` lists the windows for `list_windows` (ADR-0025) from the window manager's EWMH properties: `_NET_CLIENT_LIST_STACKING` (else `_NET_CLIENT_LIST`) read topmost first, leaving out windows not viewable, `_NET_WM_STATE_HIDDEN` ones and this process's own (`_NET_WM_PID`); the title from `_NET_WM_NAME` or `WM_NAME`, the program from `WM_CLASS`'s instance, the rectangle from the client's place on the root grown by `_NET_FRAME_EXTENTS`, and focus from `_NET_ACTIVE_WINDOW`; each window's id is its client XID. For the window tools (ADR-0025), `windows::find` accepts only an id in that list that is viewable or `_NET_WM_STATE_HIDDEN` (minimized), not this process's own; `x11::screen::composite` captures the window's top-level frame through the Composite extension (0.2 or later, else `Unsupported`): an automatic `RedirectWindow` for the length of the call, `NameWindowPixmap`, and `GetImage` of that pixmap read by the window's own visual, so covered parts show the window's own pixels under a compositing window manager (GNOME and KDE on Xorg); without one the pixmap is new at the read, so covered parts come back blank; and `windows::focus` maps a minimized window and sends the root a `_NET_ACTIVE_WINDOW` client message as a pager. Without a window manager's list it is `Unsupported`. `PortalScreen`, and so the Wayland screens, answer `Unsupported` (`NO_WINDOW_LIST`) for the window list and both window tools: Wayland gives no program the other programs' windows.
  - `x11::displays`: `X11Displays`, the `Displays` trait from RandR 1.5, each monitor named by the model in its EDID or else by its connector, and RandR's change events.
  - `x11::clipboard`: `X11Clipboard`, the `Clipboard` trait through the `CLIPBOARD` selection, text and PNG; [X11 clipboard](#x11-clipboard) describes it.
  - `x11::drag`: `X11DragDrop`, the `DragDrop` trait as an XDND drop target that reads a drag's `text/uri-list`; [X11 drag](#x11-drag) describes it.

<a id="wayland-inject"></a>
## Wayland injection
<!-- @section
covers = ["crates/jc-platform-linux/src/wayland/inject/**"]
depends_on = ["ADR-0014"]
-->

`wayland::inject` plays a peer's input into a GNOME Wayland session.

- **Session:** `RemoteDesktopPortal::start` opens a RemoteDesktop portal session for the keyboard and the pointer, on the caller's tokio runtime. Before starting it, it asks the Clipboard portal for the session's clipboard ([Wayland clipboard](#wayland-clipboard)), so the user allows both in one prompt; without a Clipboard portal, or when the user doesn't allow it, the session starts without a clipboard. It asks for the restore token to be kept until the user revokes it, and saves it in the OS credential store the binary hands in (`jc-core`'s `SecretStore`, the Secret Service on Linux), under the account `remote-desktop-token`: the token restores a session without the prompt, so it is a secret ([R-SEC-001](../RULES.md#R-SEC-001)) and never goes in a file, a log or an error. A token that can't be read counts as none. With a saved token the portal starts without asking; without one, or when the token is stale, it asks again and the new token replaces it. Declining is `PlatformError::Denied`; a portal older than version 2, which can't hand over libei, is `Unsupported`.
- **Input:** `WaylandInject::connect` speaks libei (`reis`) as a sender on the socket the portal hands over, and implements `InputInject`. It binds GNOME's relative pointer, absolute pointer and keyboard, and sends each event with its own frame. Keys go from scan codes to evdev codes; a key with no evdev code is `Unsupported`. While GNOME pauses the devices, input is `Denied`; once GNOME ends the session, every call is `Denied`.
- **Coordinates:** an absolute move divides the desktop position by one factor for the whole desktop (`set_desktop_factor`, default 1) to reach GNOME's stage coordinates, which libei regions use; `wayland::displays::StageMap` reads that factor from GNOME. A point outside every region moves to the nearest point of the nearest region, since GNOME drops absolute motion outside them.
- **Wheel:** GNOME acts only on whole notches of a discrete scroll, so fractions of a notch add up until they make one; turning back drops the leftover. A wheel turned away from the user scrolls up.
- **Pointer:** GNOME shows the pointer on any motion from a libei pointer device, as for a mouse, so `set_pointer_shown(true)` sends a motion of nothing to show it at once, and every later motion from the peer keeps it shown. Only a touch on the PC's own touchscreen hides it, until the next motion.
- **Cancelling a drag:** `cancel_drag` taps Escape, which GNOME takes as cancelling a drag in progress; capture asks for it after a drag lost its release to a capture ([Overview](#overview)).
- **Releasing (R-INPUT-001):** dropping the injector releases each key, then each button, it still holds, newest first, then disconnects. GNOME also releases what a vanished client held.

<a id="wayland-clipboard"></a>
## Wayland clipboard
<!-- @section
covers = ["crates/jc-platform-linux/src/wayland/clipboard/**"]
depends_on = ["ADR-0014"]
-->

`wayland::clipboard` reads and writes the clipboard of a GNOME Wayland session through the Clipboard portal, on the RemoteDesktop session of [Wayland injection](#wayland-inject).

- **Session:** the portal hands out the clipboard only on a session that asked for it before starting, so `RemoteDesktopPortal::start` asks. `WaylandClipboard::start` takes the started session's clipboard, and is `Unsupported` when the session has none. It must be called before the portal goes to `WaylandInject::connect`. The clipboard lasts as long as the session.
- **Thread:** the D-Bus traffic runs on the `jc-wayland-clipboard` thread with a single-threaded tokio runtime; each `Clipboard` call hands it a command and waits up to 15 s for the answer.
- **Changes:** each `SelectionOwnerChanged` is reported as a `ClipboardChanged`, except when the session itself owns the clipboard, which is JControl's own write, so a peer's copy is never sent back. The portal sends its signals only to the connection that owns the session, and JControl opens one RemoteDesktop session.
- **Reading:** text first, since an app that copies text often adds a picture of it, from the best text type offered (`text/plain;charset=utf-8`, `UTF8_STRING`, `text/plain`, `STRING`, `TEXT`), as UTF-8 with trailing NULs dropped; then `image/png`, only when the bytes start with the PNG signature. The owner writes into a pipe from `SelectionRead`; more than 32 MiB, or no end within 5 s, is `PlatformError::Os`. While JControl owns the clipboard, a read answers its own content without asking the portal.
- **Writing:** `SetSelection` offers text under every text type above, as UTF-8, or an image as `image/png`. When an app pastes, `SelectionTransfer` names the type; the thread writes the bytes into the pipe from `SelectionWrite`, within 5 s, closes it and reports the outcome with `SelectionWriteDone`. A type JControl didn't offer, or a paste after another app took the clipboard, is refused.
- **Files** ([ADR-0028](../adr/0028-macos-preview-download.md)): `write_files` offers the paths as `x-special/gnome-copied-files` (`copy`, then one `file://` URI per line), the type Files pastes, and `text/uri-list` (RFC 2483). `read_files` asks the owner for GNOME's list, then for `text/uri-list` when the first isn't offered or names no files, and keeps only local `file://` paths. While JControl's own files are on the clipboard a text read gives nothing, and while its own text or image is there a file read gives nothing; `jc-core` reads files before text, so another app's copied files go as files. The list conversions are shared with X11, in `x11::clipboard::files`.

<a id="x11-clipboard"></a>
## X11 clipboard
<!-- @section
covers = ["crates/jc-platform-linux/src/x11/clipboard/**"]
-->

`x11::clipboard` reads and writes the `CLIPBOARD` selection of an X server, following ICCCM.

- **Connection:** `X11Clipboard::connect` opens its own connection, needs XFixes, and makes a 1×1 input-only window that owns the selection while JControl's write is on it and receives what other apps send. Its events go to the `jc-x11-clipboard` thread; a `Clipboard` call sends its requests on the same connection and waits for that thread to hand over the answer.
- **Changes:** XFixes reports each new owner of `CLIPBOARD`. Each is reported as a `ClipboardChanged`, except when the owner is JControl's own window, so a peer's copy is never sent back, or when the clipboard became empty.
- **Reading:** asks the owner for `TARGETS`, then for the best text target it offers (`UTF8_STRING`, `text/plain;charset=utf-8`, `text/plain`, `STRING`, `TEXT`), since an app that copies text often adds a picture of it, else `image/png`, kept only when the bytes start with the PNG signature. An owner that doesn't answer `TARGETS` is asked for `UTF8_STRING`, then `STRING`. `STRING` is ISO Latin-1, the rest UTF-8, with trailing NULs dropped. A value sent in `INCR` chunks is gathered; more than 32 MiB, or no end within 5 s, is `PlatformError::Os`. While JControl owns the clipboard, a read answers its own content without asking.
- **Writing:** takes the selection with a timestamp from the X server (an empty append to a property of its window), never `CurrentTime`, and checks that it owns it. It answers each paste: `TARGETS`, `TIMESTAMP`, and text under every text target above (`STRING` as Latin-1, a character outside it as `?`; `TEXT` as `UTF8_STRING`), or an image as `image/png`. A request from before JControl took the selection, a target it doesn't offer, or `MULTIPLE` is refused. An answer larger than a quarter of the X server's largest request (at most 1 MiB) goes in `INCR` chunks; one the app never takes is dropped after 5 s. Another app taking the selection ends JControl's ownership, and closing the connection gives it up.
- **Files** ([ADR-0028](../adr/0028-macos-preview-download.md)): `write_files` takes the selection the same way and answers `x-special/gnome-copied-files` and `text/uri-list`, from `x11::clipboard::files`. `read_files` asks for `TARGETS`, then for the first of those two the owner offers, and keeps only local `file://` paths, percent-decoded. As on Wayland, JControl's own files read as no text and its own text as no files.

<a id="x11-drag"></a>
## X11 drag
<!-- @section
covers = ["crates/jc-platform-linux/src/x11/drag/**"]
-->

`x11::drag` tells `jc-core` which files an XDND drag carries as the pointer leaves the PC, by being the drag's drop target, and ends the drag.

- **Connection:** `X11DragDrop::connect` opens its own connection, needs XTest, and makes a 64×64 input-only, override-redirect window that declares XDND version 5 (`XdndAware`). It stays unmapped until a look. Its events go to the `jc-x11-drag` thread.
- **Looking:** with no owner of `XdndSelection`, no drag is under way and `dragged_files` answers `None` at once. Otherwise the window goes up on top, centred on the pointer, and the pointer is warped a pixel and back, so the drag's source looks again at what is under it. A drag that enters within 150 ms and offers `text/uri-list` is asked for it, with the timestamp of its first `XdndPosition`, and has 500 ms to send it (`INCR` included, up to 4 MiB). Its local `file:` URIs (no host, or `localhost`), percent-decoded, are the files. Each `XdndPosition` is answered with an `XdndStatus` that accepts nothing. No drag entering, or one of no files, is `None`, and the window comes down.
- **Ending:** `end_drag` taps Escape (X key code 9) through XTest, which cancels the drag at its source; capture leaves XTest keys out, so no peer sees it. Until the drag leaves the window it stays under the pointer, so if the crossing's release comes first, the drop lands on it: it answers `XdndFinished` accepting nothing. The window comes down on `XdndLeave` or `XdndDrop`, or 2 s after the look.
- **The release while away:** `jc-core`'s `FileDrag` drops the files on the release of the drag's button while the pointer is away. X11 capture reports every raw button event of a real device, down or up, wherever the pointer is, so that release reaches it with no change to capture.

