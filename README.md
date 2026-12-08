<!-- @doc
id = "README"
title = "Project README"
kind = "readme"
status = "active"
review_every = "90d"
-->

# JControl

[![CI](https://github.com/jeffmhopkins/JControl/actions/workflows/ci.yml/badge.svg)](.github/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/jeffmhopkins/JControl?include_prereleases&label=release)](https://github.com/jeffmhopkins/JControl/releases)
[![Built with Rust](https://img.shields.io/badge/built%20with-Rust-dea584)](rust-toolchain.toml)
[![Encryption: post-quantum TLS 1.3](https://img.shields.io/badge/encryption-post--quantum%20TLS%201.3-2e7d32)](#security)
[![Licence: MIT OR Apache-2.0](https://img.shields.io/badge/licence-MIT%20OR%20Apache--2.0-blue)](#licence)

> One mouse, keyboard and clipboard across your Windows and Linux PCs on the local network,
> with drag-and-drop files, automatic discovery and approve-once pairing.

JControl lets the PCs on your desk act like one. Push the pointer off the edge of one
screen and it carries on onto the next PC, with the keyboard following it. Copy on one PC
and paste on another. Drag a file across the edge and it lands on the other PC. There's no
account, no cloud and no server: your PCs find each other on the local network, you approve
each one once, and everything between them is encrypted.

> [!NOTE]
> JControl is in **alpha**. It works between Windows PCs, and between Windows and Ubuntu,
> but expect rough edges, and install the same release on every PC. The
> [release notes](docs/releases/README.md) list what doesn't work yet.

![A tour of JControl's window on GNOME, in the dark theme: Paired PCs, This PC, the Layout page and Transfers](docs/media/tour.gif)

<sub>Every screenshot here is the real app in the dark theme, in its real window frame: Windows
11, GNOME (mutter) or KDE Plasma (KWin), as each caption says. The window looks the same
everywhere; only the frame and the tray follow the OS. The Linux shots ran on Xorg.</sub>

<a id="features"></a>
## What it does
<!-- @section
-->

<a id="share"></a>
### One mouse and keyboard

Arrange your PCs on the **Layout** page the way they sit on your desk. Every monitor of every
PC is drawn to scale, and the edges where two PCs touch are where the pointer crosses. The
arrangement is shared with your other PCs, so they all agree, and it stays after a restart.
The keyboard follows the pointer, and pushing back across the same edge brings it home.

![The Layout page on GNOME: Ubuntu-Box's monitor in green and Desk-PC's in red, side by side, with the shared edge drawn bold and listed below as 1080 pixels where the pointer crosses](docs/media/gnome-layout.png)

<a id="clipboard"></a>
### Shared clipboard and file drag and drop

Text and images you copy on one PC paste on the PC you move to. Drag files off one PC's
screen and let go on the other: they land in a `JControl` folder in its Downloads, each on
its own stream so a big file never holds up a keystroke. Progress shows as a ring on the
tray icon and on the **Transfers** page, with Cancel and Retry.

<a id="pairing"></a>
### Pairing with no codes

Name each PC, turn on **Discoverable** on one, and press **Connect** on the other. The first
PC asks you to approve, showing the other PC's fingerprint as eight characters and four
colour squares, so you can check it's the right one. Paired PCs find each other again after
every restart, until you remove the pairing on either PC.

| | |
|---|---|
| ![KDE Plasma: Desk-PC's This PC lists Ubuntu-Box under Nearby PCs, discoverable, with a Connect button](docs/media/kde-nearby.png) | ![GNOME: Ubuntu-Box's approve prompt, "Desk-PC wants to connect", with Desk-PC's fingerprint AF5B 1305 and its colour squares, and Decline or Approve](docs/media/gnome-approve.png) |
| <sub>KDE Plasma: Desk-PC finds Ubuntu-Box</sub> | <sub>GNOME: Ubuntu-Box approves Desk-PC, whose fingerprint matches</sub> |

<a id="app"></a>
### Tray icon and settings window

JControl lives in the tray. Left click opens the window; right click shows each paired PC,
**Make discoverable**, **Settings…** and **Quit JControl**. The window follows your OS's light or
dark setting, or the one you pick, and JControl starts at sign-in unless you turn that off.

| | |
|---|---|
| ![Windows 11: This PC, with Office PC's name, its fingerprint, Appearance, Start at sign-in and Discoverable](docs/media/windows-this-pc.png) | ![GNOME: This PC, with Ubuntu-Box's name, its fingerprint, Appearance, Start at sign-in and Discoverable](docs/media/gnome-this-pc.png) |
| <sub>Windows 11: This PC</sub> | <sub>GNOME: This PC</sub> |
| ![GNOME: Paired PCs, with Desk-PC connected, its address, its fingerprint, Arrange in layout and Remove](docs/media/gnome-paired.png) | ![KDE Plasma: Transfers, with the landing folder and no transfers yet](docs/media/kde-transfers.png) |
| <sub>GNOME: Paired PCs</sub> | <sub>KDE Plasma: Transfers</sub> |

<a id="mcp"></a>
### AI agents over MCP

JControl has a built-in [MCP](https://modelcontextprotocol.io/specification) server, so an AI
agent such as Claude Desktop can take a screenshot of one of your PCs, move and click the
mouse, scroll, press keys and type there, put text or an image on its clipboard to paste, and
send it a file. In this alpha an agent can act on Windows PCs;
Ubuntu PCs follow in a later release.

- **Off until you turn it on.** Each PC has its own **MCP** page, where **Allow agents to
  control this PC** and the switches under it, **Screenshots**, **Mouse**, **Keyboard**,
  **Paste text**, **Receive files** and **Agents on my other PCs**, all start off.
- **Agents pair like PCs.** Add `jcontrol mcp --name "Claude Desktop"` to the agent's MCP
  config, turn on **Agent pairing**, and approve the agent once its fingerprint matches.
- **You always see it and always win.** While an agent acts, the PC shows an accent border
  round every screen, a banner naming the agent with **Stop**, and a dot on the tray icon.
  Moving your own mouse, pressing a key, **Stop** or `Ctrl+Alt+Esc` takes control back at
  once.
- **Logged and local.** Each PC keeps a 30-day log of what agents did or were refused there,
  without screenshots, typed or pasted text, or files' names or content. The agent talks to JControl over a channel only your
  OS account can open, and JControl opens no network port for it.

Your OS user account is the trust boundary: approving an agent keeps out other people and
other PCs, but any program already running under your account can reach the agent channel
as an agent you approved. A screenshot goes to the agent, and from there to its AI provider,
so turn on **Screenshots** only where that's fine. Setup, including the Claude Desktop
config, is in the [user guide](docs/USER-GUIDE.md#mcp); the design is
[ADR-0024](docs/adr/0024-network-agents.md).

<a id="platforms"></a>
## Platforms
<!-- @section
-->

| Platform | Mouse and keyboard | Clipboard | Drag files off it | Drop files on it |
|---|---|---|---|---|
| **Windows 10 and 11**, 64-bit | yes | yes | yes | yes |
| **Ubuntu, GNOME on Wayland** (the default) | yes | yes | no | yes |
| **Ubuntu, GNOME on Xorg** | yes | yes | yes | yes |
| **KDE Plasma on Wayland** | yes | yes | no | yes |

On Wayland, an app can't see a drag leaving the screen, so the pointer crosses but the files
stay behind; dragging files onto a Wayland PC works. On Wayland, the first start explains
the two questions the desktop asks before JControl may use the mouse and keyboard; Xorg
asks nothing. Some hardware runs on real PCs are still to come, Xorg's and KDE Plasma's
most of all ([release notes](docs/releases/0.1.4.md#limits)). Only Ubuntu is packaged,
and macOS isn't supported.

<a id="install"></a>
## Get started
<!-- @section
-->

| PC | Download | Install |
|---|---|---|
| **Windows 10 or 11**, 64-bit | `JControl-<version>-setup.exe`: installs for your account only; one admin prompt adds its firewall rule | [Windows](docs/USER-GUIDE.md#install) |
| **Ubuntu**, current release, 64-bit | `jcontrol_<version>-1_amd64.deb` | [Ubuntu](docs/USER-GUIDE.md#install) |
| **An AI agent's machine** on your network, any 64-bit Linux, no desktop needed | `jcontrol-headless-<version>-x86_64-linux` and its `.sha256` | [Agents](docs/USER-GUIDE.md#mcp) |

1. **Download** the file for each PC from the
   [releases page](https://github.com/jeffmhopkins/JControl/releases). Neither is signed,
   so Windows may say **"Windows protected your PC"**: press **More info**, then **Run
   anyway**.
2. **Answer the first-start questions:** on Windows, allow JControl through the firewall on
   private networks; on Ubuntu on Wayland, allow the two questions the welcome page explains.
3. **Pair and arrange your PCs** as the [user guide](docs/USER-GUIDE.md) says: name each PC,
   pair them, and drag them into place on the Layout page.

Found a bug? Open an [issue](https://github.com/jeffmhopkins/JControl/issues) saying which
PCs you used, what you did and what happened. Report a security problem privately, as
[SECURITY.md](SECURITY.md) says.

<a id="security"></a>
## Private and encrypted
<!-- @section
-->

- **Local only.** JControl never contacts anything outside your local network: no account,
  no cloud, no telemetry. The one exception is **Check for updates**, which asks this repo's
  GitHub Releases only when you press it, and installs a new version only once its SHA-256
  matches the one GitHub lists.
- **Post-quantum encryption.** Every connection is mutual TLS 1.3 over QUIC, narrowed to one
  suite: the hybrid **X25519MLKEM768** key exchange and **AES-256-GCM**. Traffic recorded
  today stays secret even against a future quantum computer, unless both X25519 and
  ML-KEM-768 are broken. It runs on [`rustls`](https://github.com/rustls/rustls) with the
  [`aws-lc-rs`](https://github.com/aws/aws-lc-rs) provider.
- **Pinned identities.** Each PC has its own **ECDSA P-384** key, made on first start and
  kept in Windows Credential Manager or the Linux desktop's keyring. A PC is accepted only
  by the fingerprint you approved, never through a certificate authority, and only while
  you keep it paired.
- **No admin rights to run.** JControl runs as you, with no service and no driver. On Windows
  the installer asks for admin once, only to add its firewall rule.

The details are in [jc-net](docs/crates/jc-net.md) and
[ADR-0021](docs/adr/0021-updates-from-github-releases.md).

<a id="build"></a>
## Build from source
<!-- @section
-->

You need Rust through `rustup` (`rust-toolchain.toml` pins the version), and a C compiler
and CMake for AWS-LC.

```sh
cargo build --release -p jcontrol
cargo test --workspace
```

The Ubuntu package is built with `packaging/linux/build.sh`, which runs `cargo deb`
([Ubuntu package](docs/crates/jcontrol.md#package)), and the Windows installer with
`packaging/windows/build.sh`, which needs NSIS 3. Both stop when
`packaging/notices/THIRD-PARTY-NOTICES.txt` is stale; `packaging/notices/generate.sh`
regenerates it.

<a id="documentation"></a>
## Documentation
<!-- @section
-->

| For | Read |
|---|---|
| Using JControl | The [user guide](docs/USER-GUIDE.md) and the [release notes](docs/releases/README.md) |
| What it is and where it's going | [PRODUCT.md](docs/PRODUCT.md) and the [roadmap](docs/ROADMAP.md) |
| How it works | [Architecture](docs/ARCHITECTURE.md), the [crate docs](docs/crates/) and the [decisions](docs/adr/README.md) |
| Working on it | [CONTRIBUTING.md](CONTRIBUTING.md), [RULES.md](docs/RULES.md) and every doc in [docs/](docs/README.md) |

<a id="status"></a>
## Status
<!-- @section
-->

JControl's first alpha, [0.1.0](docs/releases/0.1.0.md), covers pairing, sharing the mouse,
keyboard and clipboard, file drag and drop, the Layout page, start at sign-in and the two
installers, and optional control by an AI agent over MCP on Windows ([above](#mcp)). Next is the beta (M8):
every feature across two Windows PCs and one Ubuntu PC, when outside contributions open
([CONTRIBUTING.md](CONTRIBUTING.md)).

<a id="progress"></a>
## Progress
<!-- @section
-->

Milestones are in [docs/ROADMAP.md](docs/ROADMAP.md). Their status is derived from the
commits on `main` ([DOCS › Progress](docs/DOCS.md#progress)) and kept in the pinned
**Progress** issue on the repo's Issues tab, rewritten on every push to `main`.
`scripts/repo progress` prints the same table from a clone.

<a id="how"></a>
## How this repo works
<!-- @section
-->

> [!IMPORTANT]
> **Agent?** Read [CLAUDE.md](CLAUDE.md) and your brief in [docs/agents/](docs/agents/README.md)
> first. **Maintainer?** [docs/GETTING-STARTED.md](docs/GETTING-STARTED.md) explains how this
> works, with no git experience needed.

AI agents write the code here, and GitHub runs the checks on every change before it is
accepted. Each kind of agent has a short brief in [docs/agents/](docs/agents/README.md);
builders start at [CLAUDE.md](CLAUDE.md), and the reviewer agent follows
[REVIEW.md](REVIEW.md). Each part of a doc names the code it describes, and when that code
changes the doc must be re-read and confirmed before the change can land, so the docs stay
true. [docs/RULES.md](docs/RULES.md) lists every rule and [docs/adr/](docs/adr/README.md)
every decision; `scripts/repo` is the checking tool, and [`repo.toml`](repo.toml) its
settings.

A change goes through four steps:

1. An agent takes one item from the plan and proposes it as a pull request.
2. GitHub runs the automatic checks on it.
3. The reviewer agent reads it and approves it or asks for fixes.
4. Once everything is green, GitHub merges it on its own, and the plan marks the item done.

The full design is in [docs/design/template-design.md](docs/design/template-design.md).
This repo uses template version 0.1.0<!--fact:template-version-->.

<a id="licence"></a>
## Licence
<!-- @section
-->

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT), at your option. The bundled fonts are under the SIL Open Font
Licence 1.1 ([ADR-0016](docs/adr/0016-bundled-font-licences.md)).
