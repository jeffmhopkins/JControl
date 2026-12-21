<!-- @doc
id = "PRODUCT"
title = "Product"
kind = "product"
status = "active"
review_every = "30d"
-->

# Product

> What JControl is, who it is for, what it must reach and what it must never do. Intake
> wrote it from the maintainer's answers.

Scope and platform changes are the maintainer's decision
([ADR-0028](adr/0028-macos-preview-download.md)).

<a id="pitch"></a>
## Pitch
<!-- @section
-->

JControl shares one mouse, keyboard and clipboard across Windows, Linux and Mac computers on a local
network, with drag-and-drop file transfer, automatic discovery and approve-once pairing.

<a id="users"></a>
## Users and environment
<!-- @section
-->

- **Who:** one person with two to four PCs on one desk and one local network. The
  reference setup is the maintainer's: two Windows PCs and one Ubuntu PC.
- **Operating systems, in build order:** Windows 10 and 11 (x64), working Windows to Windows
  first; then Ubuntu's current release on GNOME Wayland; then Linux on X11; then KDE Plasma
  on Wayland; then macOS 14 Sonoma and later on Apple Silicon, released as an untested
  preview until it passes the demos on a real Mac ([macOS support](design/macos.md)). Intel Macs are out of scope.
- **Hardware:** ordinary desktop PCs, any number of monitors each, on wired or Wi-Fi LAN.
  No special hardware.
- **Setting:** a home or office LAN the user trusts enough to put their PCs on. JControl
  doesn't assume the LAN is safe: everything it sends is encrypted
  ([never-rules](#never)).

<a id="demos"></a>
## Demos
<!-- @section
-->

1. **Pair.** The user names each PC. They mark one Windows PC discoverable; the other lists
   it by name; they press Connect, the first shows "Office-PC wants to connect" and they
   press Approve. After a reboot of both, they are still paired, until the
   connection is deleted on either PC.
2. **Share.** The mouse slides off the right edge of one Windows PC's screen onto the
   other's and types there; later, the same onto the Ubuntu PC. Text, an image or files copied on one PC paste on the other; copied files land in
   the other PC's JControl folder first, and paste from there.
3. **Drop.** A 10 GB file dragged off the screen edge lands in a JControl folder under the
   other PC's Downloads, at 80% or more of the link's speed, with progress shown.

<a id="pairing"></a>
## Discovery, naming and pairing
<!-- @section
-->

- Every PC has a name the user sets, shown wherever another PC appears: in discovery, in the
  approve prompt and in the list of paired PCs.
- A PC is found only while its user has marked it **discoverable**. Marking it discoverable
  is temporary and turns itself off once a PC pairs, or after a few minutes.
- Pairing uses **no codes**. A PC that sees a discoverable one asks to connect; the
  discoverable PC's user approves or declines. The prompt shows the asking PC's name and a
  short fingerprint to glance at, with nothing to type.
- A pairing lasts until the user deletes the connection on **either** PC. Deleting it on one
  side ends it on both: the other side refuses that PC from then on.

<a id="agents"></a>
## Agent control (optional)
<!-- @section
-->

An AI agent the user pairs, such as Claude Desktop, can take screenshots of the user's PCs,
use their mouse and keyboard, put text or an image on their clipboard and send them files,
through MCP ([ADR-0025](adr/0025-agent-window-capture-and-focus.md)).

- **Off until the user turns it on,** on each PC separately, with screenshots, mouse,
  keyboard, clipboard and files each switched on separately too.
- **Agents pair like PCs:** the user turns on Agent pairing, the agent asks, and the user
  approves its name and fingerprint. An agent reaches another PC only if that PC allows
  agents from the user's other PCs, and an agent on a machine that isn't one of the user's
  PCs connects only to a PC that allows agents from other machines on the network.
- **Visible and interruptible:** a banner and border show while an agent acts; Stop, a
  shortcut or touching the mouse takes over. Every action goes in a local log.

<a id="look"></a>
## Look and feel
<!-- @section
-->

The maintainer decides how every GUI looks: the settings window, the tray menu, the approve
prompt and the layout editor. Each is shown to them as mockups before it is finalized, and
the one they pick is built ([project instructions](agents/project-instructions.md)). The
picks so far are in [GUI decisions](design/gui-decisions.md).

<a id="closest"></a>
## Closest existing product
<!-- @section
-->

- **Mouse without Borders:** the model for the experience, but Windows only.
- **Deskflow and Input Leap:** Windows and Linux, but no file drag and drop, and setup by
  host names and server or client roles.

JControl's difference: Windows, Linux and Mac together, file drag and drop of any size, and
discovery with approve-once pairing instead of configuration.

<a id="performance"></a>
## Performance bars
<!-- @section
-->

Measured between two PCs on wired gigabit Ethernet, from the first milestone that ships each
feature:

- **Input latency** added by JControl, from capture to injection: under 5 ms median and under
  15 ms at the 99th percentile.
- **File transfer:** 80% or more of the link's measured speed for a single large file.
- **Idle cost:** under 1% of one CPU core and under 50 MB of memory per PC.

<a id="out-of-scope"></a>
## Out of scope
<!-- @section
-->

- Intel Macs, mobile devices and remote access over the internet.
- Screen sharing or remote viewing: each PC keeps its own monitors. The one exception is a
  still screenshot a paired agent asks for ([Agent control](#agents)).
- Syncing folders, or file transfer other than drag and drop and the clipboard.
- Controlling a Windows PC before anyone signs in to it, after a restart or a sign-out.
  The lock screen and UAC prompts are in scope, through the opt-in secure-desktop helper
  ([ADR-0030](adr/0030-secure-desktop-helper.md)).

<a id="never"></a>
## Never-rules
<!-- @section
-->

JControl never:
- requires an account, a cloud service or a subscription;
- sends anything off the local network, including telemetry or crash reports; the one
  exception is the update check and download the user asks for with a button, from this
  repo's GitHub Releases ([ADR-0030](adr/0030-secure-desktop-helper.md));
- sends anything unencrypted;
- accepts input, clipboard data or files from a PC the user hasn't approved;
- lets an agent see or control a PC unless that PC's user turned it on and approved the
  agent;
- needs admin rights for everyday use (installing an update on Ubuntu asks for the
  system password once, and the Windows secure-desktop helper, off unless the user turns
  it on, asks once to install and once per update:
  [ADR-0030](adr/0030-secure-desktop-helper.md)).

<a id="distribution"></a>
## Distribution
<!-- @section
-->

JControl is free, forever. It ships through the repo's GitHub Releases: a Windows installer
and an Ubuntu `.deb`, unsigned, since nothing is paid for, and a Mac app in a `.zip`, signed
with a free self-signed certificate and not notarized, an untested preview until a Mac has
passed the demos. No domain, store or package registry. Releases are **alpha** until every feature works across the maintainer's three PCs
(two Windows, one Ubuntu), then **beta**. Nothing promises compatibility before 1.0; from
1.0, PCs on the same major version always work together ([ADR-0029](adr/0029-mac-release-file-preview.md)).
