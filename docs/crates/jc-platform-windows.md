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
- **Depends on:** `jc-core`, only when building for Windows ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Windows (`#![cfg(windows)]` at its root, and its dependencies under `[target.'cfg(windows)'.dependencies]`), so on any other OS it builds as an empty crate and `cargo test --workspace` stays green on Linux CI.

The crate declares `unsafe_code` once at its root ([R-RUST-005](../../stacks/rust/RULES.md#R-RUST-005)): it calls the Win32 API through Microsoft's raw `windows-sys` bindings, and wraps each call in a safe type next to it that releases its handle on drop ([R-RUST-007](../../stacks/rust/RULES.md#R-RUST-007)).

- **Clipboard** (`src/clipboard/`): `WindowsClipboard` implements `jc-core`'s `Clipboard`. One `jc-clipboard` thread owns a hidden message-only window and makes every clipboard call, so what it writes has an owner window. The clipboard format listener posts it `WM_CLIPBOARDUPDATE` on each change. Text is `CF_UNICODETEXT`. An image is read from the registered `PNG` format when an app offers one, else from `CF_DIBV5` or `CF_DIB` converted to PNG, and written as both `PNG` and `CF_DIBV5`. When the clipboard holds text and an image, text wins. After a write the thread keeps the clipboard's sequence number and drops the change notice carrying it, so a peer's copy is never reported back as the user's.
