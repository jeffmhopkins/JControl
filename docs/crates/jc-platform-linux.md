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
- **Depends on:** `jc-core` (whose `msg` re-exports the `jc-proto` types its traits take), only when building for Linux ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)). On Wayland, `ashpd` for the portals and `reis` for libei ([ADR-0014](../adr/0014-architecture.md)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate's code compiles only for Linux (`#![cfg(target_os = "linux")]` at its root, and its dependencies under `[target.'cfg(target_os = "linux")'.dependencies]`), so on any other OS it builds as an empty crate.

Its modules, by desktop:

- **`wayland`** (GNOME on Wayland):
  - `wayland::capture`: `PortalCapture`, the `InputCapture` trait through the InputCapture portal, with pointer barriers on the desktop's outside edges (or only its crossing edges, once the runtime sets them), and libei for the captured events. The compositor captures when the pointer pushes against a barrier, reported as `PointerAt`; an activation the runtime doesn't swallow within 250 ms is released. The local pointer is hidden only while a capture is kept for a pointer on another PC; a request to show it releases the capture, and if JControl exits or crashes the portal session closes and the compositor shows the pointer again.
  - `wayland::displays`: `GnomeDisplays`, the `Displays` trait from Mutter's display settings (`org.gnome.Mutter.DisplayConfig`), and `StageMap`, the one desktop-wide factor between the compositor's stage coordinates and JControl's desktop coordinates: 1 in Mutter's physical layout mode or with mixed scales, the shared scale when every monitor has the same one.
  - `wayland::inject`: `WaylandInject`, the `InputInject` trait through the RemoteDesktop portal and libei; [Wayland injection](#wayland-inject) describes it.

<a id="wayland-inject"></a>
## Wayland injection
<!-- @section
covers = ["crates/jc-platform-linux/src/wayland/inject/**"]
depends_on = ["ADR-0014"]
-->

`wayland::inject` plays a peer's input into a GNOME Wayland session.

- **Session:** `RemoteDesktopPortal::start` opens a RemoteDesktop portal session for the keyboard and the pointer, on the caller's tokio runtime. It asks for the restore token to be kept until the user revokes it, and saves it in the OS credential store the binary hands in (`jc-core`'s `SecretStore`, the Secret Service on Linux), under the account `remote-desktop-token`: the token restores a session without the prompt, so it is a secret ([R-SEC-001](../RULES.md#R-SEC-001)) and never goes in a file, a log or an error. A token that can't be read counts as none. With a saved token the portal starts without asking; without one, or when the token is stale, it asks again and the new token replaces it. Declining is `PlatformError::Denied`; a portal older than version 2, which can't hand over libei, is `Unsupported`.
- **Input:** `WaylandInject::connect` speaks libei (`reis`) as a sender on the socket the portal hands over, and implements `InputInject`. It binds GNOME's relative pointer, absolute pointer and keyboard, and sends each event with its own frame. Keys go from scan codes to evdev codes; a key with no evdev code is `Unsupported`. While GNOME pauses the devices, input is `Denied`; once GNOME ends the session, every call is `Denied`.
- **Coordinates:** an absolute move divides the desktop position by one factor for the whole desktop (`set_desktop_factor`, default 1) to reach GNOME's stage coordinates, which libei regions use; `wayland::displays::StageMap` reads that factor from GNOME. A point outside every region moves to the nearest point of the nearest region, since GNOME drops absolute motion outside them.
- **Wheel:** GNOME acts only on whole notches of a discrete scroll, so fractions of a notch add up until they make one; turning back drops the leftover. A wheel turned away from the user scrolls up.
- **Pointer:** GNOME shows the pointer on any motion from a libei pointer device, as for a mouse, so `set_pointer_shown(true)` sends a motion of nothing to show it at once, and every later motion from the peer keeps it shown. Only a touch on the PC's own touchscreen hides it, until the next motion.
- **Releasing (R-INPUT-001):** dropping the injector releases each key, then each button, it still holds, newest first, then disconnects. GNOME also releases what a vanished client held.
