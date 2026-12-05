<!-- @doc
id = "CRATE-JCONTROL"
title = "Crate jcontrol"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jcontrol`

> The binary: tray icon, settings window, wiring the crates together.

The package doc for [`crates/jcontrol`](../../crates/jcontrol/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jcontrol/src/**"]
depends_on = ["ADR-0014", "ADR-0015"]
-->

- **Owns:** the binary: the tray icon, the settings window, the agent banner, wiring the crates together, and the `jcontrol mcp` subcommand.
- **Never:** holds logic a test needs.
- **Depends on:** every other crate; each platform crate only on its own OS ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/main.rs`, whose `//! Docs:` line names this section.
- **Layout:**
  - `src/ui/theme/`: direction C, "Friendly", the look every page shares: the light and
    dark palettes, Figtree and Geist Mono, the rail's line icons, the widgets pages build
    from (cards, rows, pill buttons, switches, PC avatars, fingerprints), and the per-PC
    colours. The Appearance setting (System, Light, Dark) picks the theme; System follows
    the OS.
  - `src/ui/shell/`: the settings window: the icon rail (Paired PCs, This PC, Layout,
    Transfers), the page beside it, and the rule that it opens on Paired PCs once a PC is
    paired, otherwise on This PC. It talks to the core only through the channels in
    `link.rs`. A page not built yet shows a placeholder from the shell. On a Wayland
    session, once the core reports the portal prompts, the first-start page takes the
    whole window, without the rail, while a prompt is not yet allowed; "Set up later"
    leaves a banner on This PC that reopens it.
  - `src/ui/pages/`: one module per page; `pages/mod.rs` sends each page to its module.
    `onboarding.rs` is the first-start page on a Wayland desktop, explaining GNOME's two
    portal prompts (input capture, then remote desktop) before the user asks for each.
  - `src/ui/pages/layout/`: the Layout page: every monitor drawn to scale in its PC's
    colour, a drag that moves a whole PC and snaps on drop through `jc_core::layout`, the
    crossing edges drawn bold and listed with their pixels, and the simulated pointer. It
    keeps its state in the window's memory: the core hands it the layout with `set` and
    takes a layout the user changed with `take_edited`. Until a monitor is known it shows
    the shell's placeholder.
  - `src/tray/`: the tray icon. A left click opens the window and a right click shows the
    menu, built from one OS-neutral model. Windows uses `tray-icon`; Linux uses
    `src/linux/`. Where there is no tray area, closing the window quits.
  - `src/linux/`: Linux desktop integration. The tray is a StatusNotifierItem with a
    dbusmenu menu, served over `zbus` 6 by this crate, because `tray-icon`'s Linux backend
    pulls in `ksni` (Unlicense) and `zbus` 5, which `cargo deny` refuses. GNOME shows it
    through the AppIndicator extension, which Ubuntu ships on. `secrets.rs` is the Secret
    Service store behind `jc-core`'s `SecretStore`, on `secret-service` 6 as in `jc-net`
    (issue #24).
  - `assets/fonts/`: Figtree and Geist Mono, OFL-1.1, each with its licence.

<a id="package"></a>
## Ubuntu package
<!-- @section
covers = ["packaging/linux/**"]
depends_on = ["ADR-0013", "ADR-0016"]
-->

The `.deb` is built with [`cargo-deb`](https://github.com/kornelski/cargo-deb):
`cargo deb -p jcontrol` on Ubuntu, from `[package.metadata.deb]` in the crate's
`Cargo.toml`. It is unsigned and goes out only as a GitHub Releases asset
([ADR-0013](../adr/0013-distribution-and-compatibility.md)). `packaging/linux/` holds what it
installs besides the binary:

- `jcontrol.desktop` → `/usr/share/applications/`: the launcher entry. Its name matches the
  window's Wayland app id, `jcontrol`, so the dock shows the right icon.
- `jcontrol-autostart.desktop` → `/etc/xdg/autostart/jcontrol.desktop`: starts JControl at
  every user's sign-in. A user turns it off in GNOME's Startup Applications, which writes
  their own copy under `~/.config/autostart/`.
- `jcontrol.svg` → `/usr/share/icons/hicolor/scalable/apps/`: the window icon drawn as a
  vector, the same geometry and accent as `app_icon` in `src/tray/icon.rs`.
- `copyright` → `/usr/share/doc/jcontrol/copyright`: JControl's dual licence and the
  bundled fonts' OFL-1.1 notices, with the licence texts installed beside it
  ([ADR-0016](../adr/0016-bundled-font-licences.md)).

The windowing libraries (EGL, GL, Wayland, X11, xkbcommon) are loaded at run time, so
`dpkg-shlibdeps` can't find them; `depends` lists them by hand. The tray's AppIndicator
extension, the Secret Service keyring and the desktop portal are `recommends`: Ubuntu ships
all three.
