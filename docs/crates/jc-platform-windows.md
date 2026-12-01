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

The crate holds no code yet beyond its root.
