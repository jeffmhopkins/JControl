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
- **Depends on:** `jc-core`, `jc-proto` and `windows-sys`, only when building for Windows ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Windows (`#![cfg(windows)]` at its root, and its dependencies under `[target.'cfg(windows)'.dependencies]`), so on any other OS it builds as an empty crate and `cargo test --workspace` stays green on Linux CI.

The crate's root declares `unsafe_code` once ([R-RUST-005](../../stacks/rust/RULES.md#R-RUST-005)): each Win32 call sits behind a safe function next to it ([R-RUST-007](../../stacks/rust/RULES.md#R-RUST-007)); injection's are in `src/inject/sys.rs`.

- **Injection** (`src/inject/`): `WindowsInject` implements `InputInject` with `SendInput`. An absolute move is normalized across the whole virtual desktop (`MOUSEEVENTF_VIRTUALDESK`), read afresh each move so a monitor change is counted; keys go by scan code with the extended flag from the `E0` prefix, except NumLock and Pause, which go by virtual key. Wrap it in `HeldInput` for [R-INPUT-001](../RULES.md#R-INPUT-001).
- **The pointer while controlled:** Windows hides the pointer on a PC with no mouse. While a peer is in control and the pointer is found hidden, `WindowsInject` turns on Mouse Keys, which makes Windows draw it, for this sign-in only; when control leaves, or on drop, the user's own Mouse Keys settings come back exactly. A PC whose pointer shows is left alone.
- **Capture** (`src/capture/`): `WindowsCapture` implements `InputCapture` with low-level mouse and keyboard hooks on their own thread and message loop. The hooks read state only that thread touches, hand events to the `Sink` and return, never waiting ([R-INPUT-002](../RULES.md#R-INPUT-002)). While swallowing, the pointer is parked at the centre of the primary monitor and motion is reported relative to it; a key or button comes up on the side it went down on, so no local app is left holding one. Input that software injected always reaches the local apps.
- **Hiding the pointer while it is away:** a 1-by-1 pixel, nearly transparent, topmost window owned by the hook thread sits under the parked pointer and sets no cursor. Nothing system-wide changes, so the pointer shows again as soon as it leaves that pixel, and Windows destroys the window when the thread or process ends, a crash included. On return, on stop and on drop the window is hidden and the pointer is put back where it left.
- **Monitors** (`src/displays.rs`): `WindowsDisplays` implements `Displays` from `EnumDisplayMonitors`, in physical pixels, named by the display settings' model names (`QueryDisplayConfig`) and ordered by display number. A hidden top-level window on its own thread hears `WM_DISPLAYCHANGE`.
