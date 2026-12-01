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

The milestones of JControl, each with the demo that shows it working. Intake wrote them;
the planner turns each into items in [`progress.toml`](progress.toml) and keeps this doc in
step. Status is derived from `main` ([DOCS › Progress](DOCS.md#progress)) and shown in the
root README.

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

Discovery on the LAN, user-set PC names, the discoverable switch, the approve prompt, and pairings that survive restarts until either side deletes them, on Windows and Ubuntu. A minimal window and tray icon to drive it.

**Demo:** The Windows PC is marked discoverable, the Ubuntu PC lists it by name, connects, the Windows user approves, and after both reboot they reconnect by themselves; deleting the pairing on Ubuntu ends it on Windows too.

<a id="m2"></a>
## M2: One mouse and keyboard
<!-- @section
-->

Capture on Windows and on GNOME Wayland, injection on the other side, screen edges arranged in a layout editor, and the hand-over of the pointer and keyboard at the edge, within the latency bars in [PRODUCT › Performance](PRODUCT.md#performance).

**Demo:** The mouse slides off the Windows screen onto the Ubuntu screen, types into a text editor there, and slides back.

<a id="m3"></a>
## M3: Shared clipboard
<!-- @section
-->

Text and images copied on one paired PC paste on the other, in both directions.

**Demo:** A screenshot copied on Windows pastes into an image editor on Ubuntu, and text copied on Ubuntu pastes into Notepad.

<a id="m4"></a>
## M4: Drag and drop files
<!-- @section
-->

A drag that leaves the screen edge carries its files to the other PC's `Downloads/JControl` folder, streamed in chunks with progress, cancel and the transfer-speed bar.

**Demo:** A 10 GB file dragged off the Windows screen lands on Ubuntu at 80% or more of the link's speed, with progress shown.

<a id="m5"></a>
## M5: More Linux desktops
<!-- @section
-->

Linux on X11, then KDE Plasma on Wayland, for everything M1 to M4 delivered.

**Demo:** The M2 to M4 demos pass between Windows and Linux on an X11 session and on KDE Plasma Wayland.

<a id="m6"></a>
## M6: Alpha release
<!-- @section
-->

Installers (a Windows installer and an Ubuntu `.deb`), start at sign-in, and release notes,
published as an alpha on GitHub Releases on the maintainer's word. Alpha releases can start
as soon as M1 to M3 work; this milestone is the packaging and start-up that make them
installable.

**Demo:** a fresh Windows PC and a fresh Ubuntu PC install from the release page and pass the
M1 to M3 demos.

<a id="m7"></a>
## M7: Beta release
<!-- @section
-->

Every feature works across the maintainer's three PCs (two Windows, one Ubuntu), and the
first beta is published. Outside contributions open with it.

**Demo:** on the maintainer's two Windows PCs and Ubuntu PC, the M1 to M4 demos pass between
every pair, with the pointer moving across all three screens in one layout.

<a id="endgame"></a>
## What's left
<!-- @section
-->

The planner keeps the "what's left" view: each unfinished item and its next need (build,
wave, hardware or maintainer).
