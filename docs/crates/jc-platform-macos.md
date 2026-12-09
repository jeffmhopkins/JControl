<!-- @doc
id = "CRATE-JC-PLATFORM-MACOS"
title = "Crate jc-platform-macos"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-platform-macos`

> Input, displays, clipboard, screen and drag on macOS ([ADR-0023](../adr/0023-macos-support.md)).

The package doc for [`crates/jc-platform-macos`](../../crates/jc-platform-macos/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it, and [the macOS design](../design/macos.md#platform) lists what each part needs.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-platform-macos/src/**"]
depends_on = ["ADR-0014", "ADR-0023"]
-->

- **Owns:** the monitor list on macOS, the key map between scan codes and macOS's
  virtual key codes, the clipboard, and screenshots and the window list for agents; input
  capture and injection and drag follow (M10-7, M10-8 and M10-11), implementing
  `jc-core`'s traits.
- **Never:** holds session state.
- **Depends on:** `jc-core`, `png` and `tiff` everywhere, and only when building for macOS
  the objc2 project's bindings: `objc2-core-graphics`, `objc2-core-foundation`,
  `objc2-foundation`, `objc2-app-kit` and `objc2-screen-capture-kit`, with `objc2` and
  `block2` for their objects and completion handlers
  ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

Unlike the Windows crate, the parts that are plain functions build on every OS, so Linux
CI runs their tests: `src/keymap.rs`, `src/geometry.rs`, `src/clipboard/convert.rs`,
`src/clipboard/change.rs`, `src/screen/image.rs` and `src/screen/layout.rs`. Everything that
calls macOS compiles only there (`#[cfg(target_os = "macos")]`), and the `test-macos` check lints and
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
  origin) and sized in pixels; its origin is scaled by its own pixels per point, which is
  exact while the displays share a scale. The main display is primary and listed first,
  then left to right. A display is named "Built-in Display" or "Display" and its place,
  until the menu bar app can ask AppKit for its name (M10-12). Changes are found by reading
  the list every two seconds on a `jc-mac-displays` thread, stopped and joined on drop.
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
  monitor's screenshot pixels on a Retina display too. A display mirroring another is left
  out. Nothing is kept between calls.
