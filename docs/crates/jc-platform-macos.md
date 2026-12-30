<!-- @doc
id = "CRATE-JC-PLATFORM-MACOS"
title = "Crate jc-platform-macos"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-platform-macos`

> Input, displays, clipboard, screen and drag on macOS ([ADR-0028](../adr/0028-macos-preview-download.md)).

The package doc for [`crates/jc-platform-macos`](../../crates/jc-platform-macos/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it, and [the macOS design](../design/macos.md#platform) lists what each part needs.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-platform-macos/src/**"]
depends_on = ["ADR-0014", "ADR-0028"]
-->

- **Owns:** the monitor list on macOS, the key map between scan codes and macOS's
  virtual key codes, input capture, the clipboard, input injection, and screenshots and
  the window list for agents, and reading a drag of files that leaves the screen,
  implementing `jc-core`'s traits. It also reads and opens the permissions JControl's
  Permissions page lists (M10-13).
- **Never:** holds session state.
- **Depends on:** `jc-core`, `png` and `tiff` everywhere, and only when building for macOS
  the objc2 project's bindings: `objc2-core-graphics`, `objc2-core-foundation`,
  `objc2-foundation`, `objc2-app-kit` and `objc2-screen-capture-kit`, with `objc2` and
  `block2` for their objects and completion handlers
  ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

Unlike the Windows crate, the parts that are plain functions build on every OS, so Linux
CI runs their tests: `src/keymap.rs`, `src/geometry.rs`, `src/clipboard/convert.rs`,
`src/clipboard/change.rs`, `src/capture/route.rs`, `src/drag/mod.rs`, `src/inject/events.rs`,
`src/inject/position.rs`,
`src/screen/image.rs` and `src/screen/layout.rs`. Everything that calls macOS compiles only
there (`#[cfg(target_os = "macos")]`), and the `test-macos` check lints and
tests it on the hosted Apple Silicon runner. Nothing that needs a real display, event tap
or permission is claimed as tested until it runs on a Mac (M10-18).

`unsafe_code` is allowed one module at a time, each with its reason
([R-RUST-005](../../stacks/rust/RULES.md#R-RUST-005)), behind a safe function next to the
call ([R-RUST-007](../../stacks/rust/RULES.md#R-RUST-007)).

- **Key map** (`src/keymap.rs`): `key_code_of` and `scan_code_of` map a set-1 scan code to
  and from a `kVK_*` virtual key code, following the HID usage the scan code stands for, as
  macOS maps a PC keyboard: Windows is Command, Alt is Option, Insert is Help, Num Lock is
  the keypad's Clear, Backspace and Delete are Delete and Forward Delete. Print Screen,
  Scroll Lock and Pause read as F13 to F15, one way only. Fn has no scan code. Swapping
  Command and Ctrl is `jc-core`'s (M10-6).
- **Monitors** (`src/displays.rs`, `src/geometry.rs`): `MacDisplays` implements `Displays`
  from `CGGetActiveDisplayList`, leaving out a display that mirrors another
  (`CGDisplayMirrorsDisplay`), each display placed by `CGDisplayBounds` (points, top-left
  origin) and sized in pixels. Every origin is scaled by the desktop's largest pixels per
  point, so displays of different scales never overlap in pixels (#218), and a display
  left of or above the main display keeps its far edge against it; exact while the
  displays share a scale. A display's scale is its own pixels per point. The main display is primary and listed first,
  then left to right. A display is named "Built-in Display" or "Display" and its place;
  AppKit's own name for it isn't read yet. Changes are found by reading
  the list every two seconds on a `jc-mac-displays` thread, stopped and joined on drop.
- **Capture** (`src/capture/`): `MacCapture` implements `InputCapture` with a Core
  Graphics event tap at the HID level, on a `jc-mac-capture` thread with its own run loop,
  stopped and joined on drop. It needs Input Monitoring to listen, checked with
  `CGPreflightListenEventAccess` only (asking is M10-13's page); without it `start` returns
  `Denied`. Swallowing needs an active tap, which macOS allows only with Accessibility;
  with Input Monitoring alone the tap listens, and a request to swallow is answered with
  `CaptureLost`. The callback never waits (R-INPUT-002): whether to swallow and whether the
  pointer is hidden are atomics, and a new sink comes through a channel it drains. A panic
  in it passes the event rather than unwinding into Core Graphics.
  `route.rs` decodes each event and routes it by the same rules as Windows, so a key or
  button comes up where it went down: a modifier is down while its side's bit is set (its
  flag on a keyboard without side bits), Caps Lock's one flags change is a press and a
  release, Fn is left out, a wheel turns by lines and a touchpad by pixels at ten to a
  line, and the local pointer is reported in desktop pixels through `position.rs`'s
  `pixel_of`, the way back from injection's `point_of`. Events posted by software, ours
  included, pass and only report the pointer, as `InjectedAt`, which never crosses an
  edge. Swallowing moves the pointer to the centre
  of the main display and holds it there (`CGAssociateMouseAndMouseCursorPosition`), so
  the Dock and hot corners stay quiet; motion is read from each event's deltas, scaled by
  that display's pixels per point, the parts of a pixel kept for the next move. Giving
  input back puts the pointer where it was. Hiding is `CGDisplayHideCursor`, shown again
  on the first local move after swallowing ends, on `stop` and on drop; whether macOS
  hides it for an app that isn't frontmost is checked on a real Mac (M10-18). While
  Secure Event Input is on (Carbon's `IsSecureEventInputEnabled`: a password field has
  focus), keys skip every tap, so swallowing ends with `CaptureLost`, as Windows ends it
  at the secure desktop. A tap macOS turned off for a slow callback or for user input is
  turned back on, and the second also ends swallowing with `CaptureLost`.
- **Clipboard** (`src/clipboard/`): `MacClipboard` implements `Clipboard` on the general
  `NSPasteboard`, with no `unsafe`. Text is `public.utf8-plain-text`. Images are read from
  `public.png`, else from `public.tiff` decoded in pure Rust (grey or RGB, with or without
  alpha, 8 or 16 bits; premultiplied alpha undone; 8K by 4K pixels at most), and written as
  `public.png`. Files are one pasteboard item per file with its `public.file-url`, as
  Finder copies them; a file reference URL is resolved through Foundation. Changes are
  found by reading `changeCount` every 250 ms on a `jc-mac-clipboard` thread, stopped and
  joined on drop. Each write keeps the count it left, with the watcher held off, and that
  count is never reported, so a peer's copy isn't sent back. Moving files, the landing
  folder and the size limit are `jc-core`'s, as on Windows and Linux. The conversions
  (`src/clipboard/convert.rs`) and the change filter (`src/clipboard/change.rs`) are plain
  functions, tested on every OS.
- **Drag** (`src/drag/`): `MacDragDrop` implements `DragDrop` from the drag pasteboard
  (`NSPasteboardNameDrag`), where AppKit puts a drag's items as it starts and which any app
  may read, so no window at the edge is needed and nothing takes clicks or focus (M10-11's
  spike). The pasteboard keeps the last drag's
  items after it ends, so a `jc-mac-drag` thread looks at the left button every 50 ms
  (`CGEventSourceButtonState`) and notes the pasteboard's change count as it goes down; a
  drag is under way only while the button is held and the count has changed since
  (`Press`, plain and tested everywhere). Its files are each item's `public.file-url`.
  Ending the drag posts Escape from a private event source, which cancels it, as on
  Windows; without Accessibility that answers `Denied`. A drag of files from a peer lands
  in the landing folder through `jc-core`, as on Windows and Linux, with nothing from this
  crate.
- **Injection** (`src/inject/`): `MacInject` implements `InputInject` by posting Core
  Graphics events at the HID tap from a private event source, so each event carries only
  the peer's modifier flags. `events.rs` builds every event as plain data: a modifier key
  is a flags change that sets its side's device bit, Caps Lock toggles, a key pressed again
  while held is a repeat, and keypad, arrow and function keys carry their class flags.
  Every mouse and scroll event carries the modifiers held, so Shift-click and
  Command-scroll work. A press of the same button within half a second and four points of
  the last counts one more click in a row, and its release carries the same count. A move
  while a button is held is a drag. Whole notches of the wheel scroll by lines; parts of a
  notch scroll by pixels, Core Graphics' pixels per line to a notch, the rest kept for the
  next turn. `position.rs` turns a place in the wire's pixels into points by the display
  it is on, and a relative move by the display the pointer is on; a move off every
  display stops at the edge of its own. It reads the displays as `MacDisplays` does, mirrors
  left out, at most once a second. Without the Accessibility permission each call
  returns `Denied`, since Core Graphics drops the event silently, and
  the event builder goes back to how it was, so a refused press isn't held. `jc-core`'s `HeldInput`
  releases what a peer left held when control leaves (R-INPUT-001), and each release
  clears its modifier flag.
- **Screen** (`src/screen/`): `MacScreen` implements `ScreenCapture`. Both calls first check
  Screen Recording (`CGPreflightScreenCaptureAccess`); without it they answer `Denied` with
  `layout::NO_SCREEN_RECORDING`, never an empty list, and the first refusal asks macOS
  once, which lists JControl in System Settings for the user to turn on. A screenshot
  finds the display the monitor was made from (`layout::display_of`), takes one image of
  it at its size in pixels with ScreenCaptureKit's `SCScreenshotManager` (macOS 14),
  without the pointer, waiting at most ten seconds, draws it into an sRGB buffer and
  encodes an opaque RGB PNG (`src/screen/image.rs`). The window list is
  `CGWindowListCopyWindowInfo`'s on-screen windows, front to back: those on the normal
  layer, visible, titled and not JControl's own, the frontmost one focused, named by
  their application. Their bounds, in points, are placed in pixels from the origin of the
  display each is mostly on, by that display's scale, as the monitor list places
  monitors (`src/screen/layout.rs`), so a window's pixels within its monitor are that
  monitor's screenshot pixels on a Retina display too. Each window's id is its
  `kCGWindowNumber` (`CGWindowID`, ADR-0025). `screenshot_window` and `focus_window` answer
  `Unsupported` on a Mac for now. A display mirroring another is left out. Nothing is kept
  between calls.
- **Permissions** (`src/lib.rs`, M10-13): `Permission` names Input Monitoring,
  Accessibility, Screen Recording and Local Network, each with the
  `x-apple.systempreferences` URL of its Privacy & Security pane, built and tested on every
  OS. On a Mac, `granted` reads each from the preflight calls, which never prompt
  (`CGPreflightListenEventAccess`, `CGPreflightPostEventAccess`,
  `CGPreflightScreenCaptureAccess`). Local Network has no such call, so
  `local_network_granted` sends an empty mDNS query (a header with no questions) to the
  mDNS group: macOS refuses it with "no route to host" without the permission; any other
  failure reads as unknown. `open_pane` first calls the matching request call
  (`CGRequestListenEventAccess`, `CGRequestPostEventAccess`,
  `CGRequestScreenCaptureAccess`), which lists JControl in the pane and shows macOS's
  prompt the first time, then opens the pane with `open`.
