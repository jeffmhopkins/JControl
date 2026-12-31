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
> [release notes](docs/releases/README.md) list what doesn't work yet. Since 0.1.6, releases
> include a Mac download as an untested preview ([Platforms](#platforms)).

![A tour of JControl 0.1.5's window in the dark theme: Pairing, This PC, Layout, Transfers, MCP and About](docs/media/tour.gif)

<sub>Every screenshot here is JControl 0.1.5's window in the dark theme, drawn by its own UI
code with sample PCs: Desk-PC, Office-PC and Ubuntu-Box. The window looks the same on Windows
and Ubuntu; only the title bar and the tray follow the OS.</sub>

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
Paired [AI agents](#mcp) show as badges under the PC each one runs on.

If the pointer is ever stuck on another PC, `Ctrl+Alt+Esc` brings it straight home, and
**Pause sharing** in the tray menu keeps your mouse and keyboard on one PC until you resume.

![The Layout page: Desk-PC's two monitors in purple, Office-PC's landscape and portrait monitors in yellow and Ubuntu-Box's monitor in pink, side by side, with the two crossing edges drawn bold and listed below with how many pixels cross, and the paired agents as badges under the PC each runs on: Claude Desktop under Desk-PC and Claude Code under Ubuntu-Box](docs/media/layout.png)

<a id="clipboard"></a>
### Shared clipboard and file drag and drop

Text, images and files you copy on one PC paste on the PC you move to: copy files in
Explorer or Files, move across, and press `Ctrl+V`. Or drag files off one PC's screen and let
go on the other. Either way they land in a `JControl` folder in its Downloads, or a folder
you pick, each on its own stream so a big file never holds up a keystroke. Progress shows as
a ring on the tray icon and on the **Transfers** page, with Cancel and Retry.

<a id="pairing"></a>
### Pairing with no codes

Everything about pairing is on the **Pairing** page. Name each PC, turn on **Discoverable**
on one, and press **Connect** beside it on the other. The first PC asks you to approve,
showing the other PC's fingerprint as eight characters and four colour squares, so you can
check it's the right one. Paired PCs find each other again after every restart, until you
remove the pairing on either PC. Your paired [AI agents](#mcp) are listed there too, each
with Remove.

| | |
|---|---|
| ![Pairing: Ubuntu-Box and Office-PC connected, with their addresses and fingerprints, then Paired agents, Claude Desktop on Desk-PC and Claude Code on Ubuntu-Box, and under Nearby PCs, Den-Laptop with a Connect button](docs/media/pairing.png) | ![The approve prompt: "Den-Laptop wants to connect", with its address, its fingerprint E147 2B9C and colour squares, and Decline or Approve](docs/media/pair-prompt.png) |
| <sub>Pairing: your paired PCs and agents, then Nearby PCs</sub> | <sub>Approving a new PC once its fingerprint matches</sub> |

<a id="app"></a>
### Tray icon and settings window

JControl lives in the tray. Left click opens the window; right click shows each paired PC,
**Pause sharing**, **Make discoverable**, **Settings…**, **Check for updates…** and **Quit
JControl**. The window follows your OS's light or dark setting, or the one you pick, and
JControl starts at sign-in unless you turn that off. On Windows it warns you while Mouse
Without Borders is running, since the two fight over the pointer. Also on Windows, if you
turn on **Control the lock screen and admin prompts**, your other PCs can unlock it, answer
its admin (UAC) prompts and press Ctrl+Alt+Del on it, through a small helper service
([Lock screen and admin prompts](docs/USER-GUIDE.md#secure-desktop)).

| | |
|---|---|
| ![This PC: Desk-PC's name, its fingerprint, Appearance, Start at sign-in, and Version 0.1.5 with Check for updates](docs/media/this-pc.png) | ![Transfers: the landing folder with Change, 38 photos arriving from Ubuntu-Box with a progress bar and Cancel, and two finished files with Show in folder](docs/media/transfers.png) |
| <sub>This PC</sub> | <sub>Transfers</sub> |

<a id="update"></a>
### One-click updates and the About page

Press **Check for updates** on **This PC** or **About**, or in the tray menu. When a newer
release is out, **Update to** downloads it from this repo's GitHub releases, checks its
SHA-256, installs it and restarts JControl, keeping your settings and pairings. On Windows it
asks nothing; on Ubuntu it asks for your password once. JControl only looks when you press
the button. **About** shows the version you're running, whether it's up to date, and links to
the source code and release notes.

![About: JControl 0.1.5, "This is the newest version" with Check for updates, and links to the source code, the release notes and the licence](docs/media/about.png)

<a id="mcp"></a>
### AI agents over MCP

JControl has a built-in [MCP](https://modelcontextprotocol.io/specification) server, so an AI
agent such as Claude Desktop can take a screenshot of one of your PCs, or of just a region
of a monitor, list the windows open there so it can find the one it needs, move and click
the mouse, scroll, press keys and type there, put text or an image on its clipboard to paste,
and send it a file. An agent can act on Windows PCs and on Ubuntu PCs (GNOME on Wayland or
Xorg, and KDE Plasma). Listing windows works on Windows and on Xorg; Wayland doesn't let any
app see other apps' windows.

| | |
|---|---|
| ![The MCP page: Allow agents to control this PC on, the switches for screenshots, mouse, keyboard, paste text, receive files, agents on my other PCs and agents from other machines on my network, Claude Desktop and Claude Code paired, and the activity log](docs/media/mcp.png) | ![The agent pairing prompt: "Claude Code wants to control your PCs", started by claude.exe signed by Anthropic, PBC, with the abilities it gets, its fingerprint, and Decline or Approve](docs/media/agent-prompt.png) |
| <sub>MCP: what agents may do on this PC, and what they did</sub> | <sub>Pairing an agent, bound to the program that started it</sub> |

- **Off until you turn it on.** Each PC has its own **MCP** page, where **Allow agents to
  control this PC** and the switches under it, **Screenshots**, **Mouse**, **Keyboard**,
  **Paste text**, **Receive files**, **Agents on my other PCs** and **Agents from other
  machines on my network**, all start off.
- **Agents pair like PCs.** Add `jcontrol mcp --name "Claude Desktop"` to the agent's MCP
  config, turn on **Agent pairing**, and approve the agent once its fingerprint matches.
  The agent stays bound to the program that started it, such as Claude Desktop.
- **You always see it and always win.** While an agent acts, the PC shows an accent border
  round every screen, a banner naming the agent with **Stop**, and a dot on the tray icon.
  Moving your own mouse, pressing a key, **Stop** or `Ctrl+Alt+Esc` takes control back at
  once.
- **Logged and local.** Each PC keeps a 30-day log of what agents did or were refused there,
  without screenshots, typed or pasted text, files' names or content, or window titles. An
  agent on one of your PCs talks to JControl over a channel only your OS account can open.
  An agent on another machine on your network, such as a home server running the headless
  Linux build, uses the same encrypted link your PCs use, and only where you allowed it.
  JControl opens no extra network port for either.

Your OS user account is the trust boundary: approving an agent keeps out other people and
other PCs, but any program already running under your account can reach the agent channel
as an agent you approved. A screenshot goes to the agent, and from there to its AI provider,
so turn on **Screenshots** only where that's fine. Setup, including the Claude Desktop
config, is in the [user guide](docs/USER-GUIDE.md#mcp); the design is
[ADR-0025](docs/adr/0025-agent-window-capture-and-focus.md). Its last part, letting an agent
see a window that others cover and bring a window to the front, is on `main` and comes in
the next release.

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
most of all ([release notes](docs/releases/0.1.11.md#limits)). Only Ubuntu is packaged.

**macOS** 14 or later on Apple Silicon, as a menu bar app
([macOS support](docs/design/macos.md)), is an **untested preview**. Since 0.1.6, releases
carry a signed Mac download, but it has only been built and unit-tested on GitHub's Mac
runners and has never run on a real Mac, so the mouse and keyboard, the clipboard, drag and
drop or start at sign-in may not work ([ADR-0028](docs/adr/0028-macos-preview-download.md)).
If you try it, please open an [issue](https://github.com/jeffmhopkins/JControl/issues) saying
what worked and what didn't.

<a id="install"></a>
## Get started
<!-- @section
-->

| PC | Download | Install |
|---|---|---|
| **Windows 10 or 11**, 64-bit | `JControl-<version>-setup.exe`: installs for your account only; one admin prompt adds its firewall rule | [Windows](docs/USER-GUIDE.md#install) |
| **Ubuntu**, current release, 64-bit | `jcontrol_<version>-1_amd64.deb` | [Ubuntu](docs/USER-GUIDE.md#install) |
| **Mac**, macOS 14 or later on Apple Silicon: untested preview | `JControl-<version>-macos-arm64.zip`: drag `JControl.app` to Applications | [Mac](docs/USER-GUIDE.md#install) |
| **An AI agent's machine** on your network, any 64-bit Linux, no desktop needed | `jcontrol-headless-<version>-x86_64-linux` and its `.sha256` | [Agents](docs/USER-GUIDE.md#mcp) |

1. **Download** the file for each PC from the
   [releases page](https://github.com/jeffmhopkins/JControl/releases). Neither is signed,
   so Windows may say **"Windows protected your PC"**: press **More info**, then **Run
   anyway**. The Windows setup is a short wizard: press **Install**, then **Finish**. The
   Mac app isn't notarized, so macOS blocks its first launch: open **System Settings ›
   Privacy & Security** and press **Open Anyway**.
2. **Answer the first-start questions:** on Windows, the one admin prompt lets your other
   PCs through the firewall; on Ubuntu on Wayland, allow the two questions the welcome page
   explains.
3. **Pair and arrange your PCs** as the [user guide](docs/USER-GUIDE.md) says: name each PC,
   pair them on the Pairing page, and drag them into place on the Layout page.
4. **Keep them up to date** with **Check for updates** ([above](#update)). Install the same
   release on every PC. Two PCs connect only while their releases speak the same protocol
   version, and an alpha release may change it.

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
- **No admin rights to run.** JControl runs as you, with no driver. On Windows the installer
  asks for admin once, only to add its firewall rule. The one service is the optional
  lock-screen helper, off until you turn it on with an admin prompt; with it on, any program
  running as you could answer that PC's admin prompts too
  ([ADR-0030](docs/adr/0030-secure-desktop-helper.md)).

The details are in [jc-net](docs/crates/jc-net.md) and
[ADR-0030](docs/adr/0030-secure-desktop-helper.md).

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
regenerates it. `cargo build --release -p jcontrol --no-default-features` builds the
headless agent side with no desktop, and on a Mac `packaging/macos/build.sh` wraps the
binary in a signed `JControl.app` ([Mac packaging](packaging/macos/README.md)).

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

The latest alpha is [0.1.11](docs/releases/0.1.11.md). It covers pairing, sharing the mouse,
keyboard and clipboard (files included), file drag and drop, the Layout page, start at
sign-in, the two installers, one-click updates, the About page, and optional control by an
AI agent over MCP, including seeing and focusing a single window, on Windows and Ubuntu,
from one of your PCs or another machine on your network ([above](#mcp)), and on Windows the
lock screen and admin prompts through an opt-in helper. It also carries a Mac download as an untested preview ([Platforms](#platforms)). Every release is in the
[release notes](docs/releases/README.md), and [CHANGELOG.md](CHANGELOG.md) sums them up.
Next is the beta (M8): every feature across two Windows PCs and one Ubuntu PC, when outside
contributions open ([CONTRIBUTING.md](CONTRIBUTING.md)).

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
