<!-- @doc
id = "ROADMAP"
title = "Roadmap"
kind = "product"
status = "active"
review_every = "30d"
-->

# Roadmap

> The milestones of JControl, each with the demo that shows it working. Status is derived
> from `main`, never written here.

Intake wrote these milestones; the planner turns each into items in
[`progress.toml`](progress.toml) and keeps this doc in step. Each item's status is derived
from `main` ([DOCS › Progress](DOCS.md#progress)) and shown in the pinned **Progress** issue,
or by `scripts/repo progress` in a clone.

<a id="m0"></a>
## M0: Template in place
<!-- @section
-->

The repo is created from the template, bootstrap has run, and the checks pass on `main`.
Intake's design PR completes it, with `Completes: M0-1`
([intake › Outputs](agents/intake.md#outputs)).

**Demo:** a PR that changes one doc section is reviewed, restamped and auto-merged.

<a id="m1"></a>
## M1: Find, name and pair
<!-- @section
-->

Discovery on the LAN, user-set PC names, the discoverable switch, the approve prompt, and pairings that survive restarts until either side deletes them, between two Windows PCs. A minimal settings window and tray icon to drive it.

**Demo:** One Windows PC is marked discoverable, the other lists it by name and connects, the first user approves, and after both reboot they reconnect by themselves; deleting the pairing on one ends it on both.

<a id="m2"></a>
## M2: One mouse and keyboard
<!-- @section
-->

Capture and injection on Windows, screen edges arranged in a layout editor, and the hand-over of the pointer and keyboard at the edge, within the latency bars in [PRODUCT › Performance](PRODUCT.md#performance).

**Demo:** The mouse slides off one Windows PC's screen onto the other's, types into Notepad there, and slides back.

<a id="m3"></a>
## M3: Shared clipboard
<!-- @section
-->

Text and images copied on one paired Windows PC paste on the other.

**Demo:** A screenshot copied on one Windows PC pastes into Paint on the other, and text pastes back the other way.

<a id="m4"></a>
## M4: Drag and drop files
<!-- @section
-->

A drag that leaves the screen edge carries its files to the other PC's `Downloads\JControl` folder, streamed in chunks with progress and cancel, at the transfer-speed bar.

**Demo:** A 10 GB file dragged off one Windows PC's screen lands on the other at 80% or more of the link's speed, with progress shown.

<a id="m5"></a>
## M5: Ubuntu on GNOME Wayland
<!-- @section
-->

Everything M1 to M4 delivered, between Windows and Ubuntu's current release on GNOME Wayland, through the portals and libei. The Linux code may be built alongside M1 to M4, but it is tested on the maintainer's Ubuntu PC only once Windows to Windows works (M2).

**Demo:** The M1 to M4 demos pass between a Windows PC and the Ubuntu PC, in both directions.

<a id="m6"></a>
## M6: More Linux desktops
<!-- @section
-->

Linux on X11, then KDE Plasma on Wayland, for everything M1 to M4 delivered.

**Demo:** The M1 to M4 demos pass between Windows and Linux on an X11 session and on KDE Plasma Wayland.

<a id="m7"></a>
## M7: Alpha release
<!-- @section
-->

Installers (a Windows installer and an Ubuntu `.deb`), start at sign-in, and release notes, published as an alpha on GitHub Releases on the maintainer's word. The alpha includes agent control over MCP on Windows ([M9](#m9)), so it waits for the M9 demo on two Windows PCs. It can go out earlier than the Linux demos, on the maintainer's word, once Windows to Windows works.

**Demo:** A fresh Windows PC and a fresh Ubuntu PC install from the release page and pass the M1 to M4 demos.

<a id="m8"></a>
## M8: Beta release
<!-- @section
-->

Every feature works across the maintainer's three PCs (two Windows, one Ubuntu), and the first beta is published. Outside contributions open with it.

**Demo:** On the maintainer's two Windows PCs and Ubuntu PC, the M1 to M4 demos pass between every pair, with the pointer moving across all three screens in one layout.

<a id="m9"></a>
## M9: Agent control over MCP
<!-- @section
-->

The optional MCP server of [ADR-0025](adr/0025-agent-window-capture-and-focus.md): the MCP tab, agent pairing, screenshots, mouse and keyboard, pasting text and images and sending files, the on-screen banner and Stop, and the audit log, on Windows first; each Linux desktop follows once M5 or M6 brings it. It can start once M2 works. Windows agent control is part of the alpha; each Linux desktop is part of the beta with the rest of Linux.

**Demo:** With MCP off, an agent's call is refused. The user turns it on and pairs Claude Desktop on one Windows PC; the agent takes a screenshot of the other paired PC, clicks into Notepad there and types, while that PC shows the banner; moving the real mouse stops it, and the log lists each step.

<a id="m10"></a>
## M10: macOS
<!-- @section
depends_on = ["ADR-0028"]
-->

Everything M1 to M4 delivered, and agent control over MCP, on macOS 14 and later on Apple
Silicon, through a new `jc-platform-macos` crate, a menu bar app and a self-signed `.app`
([ADR-0028](adr/0028-macos-preview-download.md)). The items, order and risks are in
[macOS support](design/macos.md). Its code merges once it builds and passes unit tests on
the hosted macOS runner. Releases offer the Mac file as an untested preview until the demo
passes on a real Mac, which the maintainer doesn't have yet.

**Demo:** The M1 to M4 demos pass between a Mac and a Windows PC, and between a Mac and the Ubuntu PC, in both directions; then the M9 demo passes with the agent on the Mac.

<a id="endgame"></a>
## What's left
<!-- @section
-->

The planner keeps the "what's left" view: each unfinished item and its next need (build,
wave, hardware or maintainer).
