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
- **Depends on:** `jc-core`, only when building for Linux ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Linux (`#![cfg(target_os = "linux")]` at its root, and its dependencies under `[target.'cfg(target_os = "linux")'.dependencies]`), so on any other OS it builds as an empty crate.

The crate holds no code yet beyond its root.
