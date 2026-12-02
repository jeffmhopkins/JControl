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
- **Depends on:** `jc-core` (whose `msg` re-exports the `jc-proto` types its traits take), only when building for Linux ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Linux (`#![cfg(target_os = "linux")]` at its root, and its dependencies under `[target.'cfg(target_os = "linux")'.dependencies]`), so on any other OS it builds as an empty crate.

Its modules, by desktop:

- **`wayland`** (GNOME on Wayland):
  - `wayland::capture`: `PortalCapture`, the `InputCapture` trait through the InputCapture portal, with pointer barriers on the desktop's outside edges (or only its crossing edges, once the runtime sets them), and libei for the captured events. The compositor captures when the pointer pushes against a barrier, reported as `PointerAt`; an activation the runtime doesn't swallow within 250 ms is released. The local pointer is hidden only while a capture is kept for a pointer on another PC; a request to show it releases the capture, and if JControl exits or crashes the portal session closes and the compositor shows the pointer again.
  - `wayland::displays`: `GnomeDisplays`, the `Displays` trait from Mutter's display settings (`org.gnome.Mutter.DisplayConfig`), and `StageMap`, the one desktop-wide factor between the compositor's stage coordinates and JControl's desktop coordinates: 1 in Mutter's physical layout mode or with mixed scales, the shared scale when every monitor has the same one.
