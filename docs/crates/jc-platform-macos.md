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

- **Owns:** the monitor list on macOS, and the key map between scan codes and macOS's
  virtual key codes; input capture and injection, the clipboard, screenshots and drag
  follow (M10-7 to M10-11), implementing `jc-core`'s traits.
- **Never:** holds session state.
- **Depends on:** `jc-core` everywhere, and `objc2-core-graphics` only when building for
  macOS ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

Unlike the Windows crate, the parts that are plain functions build on every OS, so Linux
CI runs their tests: `src/keymap.rs` and `src/geometry.rs`. Everything that calls macOS
compiles only there (`#[cfg(target_os = "macos")]`), and the `test-macos` check lints and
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
