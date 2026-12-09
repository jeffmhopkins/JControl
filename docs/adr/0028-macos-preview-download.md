<!-- @doc
id = "ADR-0028"
title = "Product scope and platforms: macOS, with a preview download"
kind = "adr"
status = "proposed"
tier = "maintainer"
-->

# ADR-0028: Product scope and platforms: macOS, with a preview download

<!-- @generated begin adr-status -->
> **Status:** proposed
<!-- @generated end adr-status -->

> ADR-0023's decision, restated with one change: releases offer the Mac download before a Mac
> has passed the demos, marked as an untested preview until it has. It supersedes ADR-0023.

<a id="context"></a>
## Context
[ADR-0023](0023-macos-support.md) adds macOS on Apple Silicon and holds every Mac download
back until the M1 to M4 demos pass between a Mac and a Windows PC on real hardware (M10-18).
The Mac code is on `main` and passes its tests on GitHub's hosted macOS runner, and the
release workflow can build, sign and attach `JControl.app`
([ADR-0026](0026-mac-release-file.md)), but the maintainer has no Mac. They will test the
Mac build from a release, on a volunteer's Mac, so the release has to carry it first. The
plan, with its items and order, is in [macOS support](../design/macos.md).

What macOS needs that Windows and Linux don't:

- **Permissions the user grants by hand.** Reading the keyboard and mouse with an event tap
  needs Input Monitoring; posting input, or swallowing it while another PC has control,
  needs Accessibility; screenshots need Screen Recording; finding PCs on the LAN needs Local
  Network. The system keeps each grant against the app's code signature.
- **Signing.** Apple Silicon runs only signed code. Gatekeeper lets a downloaded app open
  without a warning only if it is signed with a Developer ID and notarized, which needs the
  Apple Developer Program: a paid yearly membership and an account. A free self-signed
  certificate gives the app a signature that stays the same from one version to the next,
  so the permission grants and the Keychain's trust survive updates; an ad-hoc signature
  changes with every build, and each update would ask for every permission again. Without
  notarization, the first launch of a downloaded copy is blocked until the user presses
  "Open Anyway" in System Settings › Privacy & Security.
- **No Mac to test on.** The maintainer's PCs are two Windows PCs and one Ubuntu PC. GitHub's
  hosted macOS runners are free for a public repo, five at a time, and build and unit-test
  the code, but they can't grant the permissions above, so nothing there proves input,
  capture or the clipboard work.

What the product does and where it runs is maintainer tier
([ADR-0003](0003-decision-tiers.md)), and an accepted ADR changes only by being superseded
([R-DOC-008](../RULES.md#R-DOC-008)), so this ADR restates ADR-0023 in full.

<a id="decision"></a>
## Decision
- **Features:** a shared mouse and keyboard, a shared clipboard (text, images and files),
  file drag and drop of any size into a landing folder, discovery on the LAN, user-set PC
  names, and pairing by marking a PC discoverable and approving the PC that asks, with no
  codes. A pairing lasts until it is deleted on either PC. The details are in
  [PRODUCT](../PRODUCT.md).
- **Files on the clipboard: send on copy, paste from the landing folder.**
  - A copy of files goes to the active peer as text and images do: when it is made, or as
    soon as a peer becomes active, once per peer.
  - Each file travels on a transfer stream of its own, as a dragged file does, lands in the
    landing folder under a safe name that never replaces a file already there, and shows on
    both PCs' Transfers pages, where the user can cancel it.
  - Once every file has landed or failed, the receiving PC puts the landed files on its
    clipboard, so `Ctrl+V` in Explorer or a file manager copies them where the user
    pastes. Until then its clipboard keeps what it held.
  - A newer copy on either PC cancels any copy of files still on its way.
  - Folders are not sent, as with a drag; a copy that holds only folders isn't shared.
  - A copy over 2 GiB in total isn't sent, and the tray says to drag it instead, so moving
    the pointer across never starts a transfer the user didn't mean.
  - Delayed rendering is not built.
- **Platforms, in this order:** Windows 10 and 11 (x64), working Windows to Windows first;
  Ubuntu's current release on GNOME Wayland, whose code may be built alongside but is tested
  only once Windows to Windows works; Linux on X11; KDE Plasma on Wayland; then macOS 14
  Sonoma and later on Apple Silicon. Intel Macs and mobile are out of scope.
- **macOS:**
  - Everything above, and agent control over MCP
    ([ADR-0024](0024-network-agents.md)), through a new `jc-platform-macos`
    crate: event taps and posted events for input, ScreenCaptureKit for screenshots, the
    general pasteboard for the clipboard.
  - JControl runs as a menu bar app with no Dock icon, starts at sign-in from a LaunchAgent
    in the user's `~/Library/LaunchAgents`, keeps its keys in the login Keychain, and asks for
    no admin rights.
  - A page in the settings window shows each permission JControl needs, whether it is
    granted, and opens the System Settings pane that grants it. Its look goes through
    mockups to the maintainer, as every GUI does.
  - The Mac's Command key does what Ctrl does on Windows and Linux: when the pointer is on
    a PC of the other kind, Command and Ctrl swap, and a setting per paired PC turns that
    off.
  - **Signing: free.** Releases are signed with one self-signed certificate whose key is a
    secret of the release workflow, and are not notarized. The release notes and the user
    guide show the one "Open Anyway" step. No Apple account or paid membership is used.
  - **Released as a preview until tested.** Mac code may merge once it builds and its unit
    tests pass on the hosted macOS runner. Releases offer the Mac download from the next
    release on, but until the M1 to M4 demos pass between a Mac and a Windows PC on real
    hardware (M10-18), the README, the user guide and each release's notes call it an
    **untested preview**: it has never run on a real Mac, and input, capture, the clipboard,
    drag and drop and start at sign-in may not work. No Mac item counts as done on the
    hosted runner alone. Once M10-18 passes, the preview label comes off.
- **Cost:** free, forever. No paid tier, subscription or paid service.
- **Releases:** alpha until every feature works across the maintainer's three PCs (two
  Windows, one Ubuntu), then a beta. A Mac joins that bar once the maintainer has one.
  Outside contributions stay closed until the beta.
- **Delivery:** files on the clipboard are part of the 0.1.0 alpha, Windows to Windows first,
  and each Linux desktop as M5 and M6 bring its clipboard; the Mac brings its own with M10.

<a id="consequences"></a>
## Consequences

### Positive
- The first four milestones need only the maintainer's two Windows PCs.
- One person's setup is a concrete bar for "done".
- Copied files paste in every app that accepts pasted files, on every platform, because they
  are ordinary local files by the time the clipboard names them.
- The transfer path, landing folder, progress and cancel are the drag's own (M4), so files
  on the clipboard add no second way to move bytes.
- Mac users get the same product without anyone paying for it, and the shared crates need
  no change beyond a platform hint in the hello: the Mac is one more platform crate.
- A stable self-signed identity keeps the Mac's permission grants and Keychain trust across
  one-click updates ([ADR-0021](0021-updates-from-github-releases.md)).
- The Mac build can be tested by anyone with a Mac, straight from a release, without the
  maintainer owning one or an agent building it by hand.

### Negative
- GNOME Wayland first means the portal and libei path is built before the simpler X11 one.
- Reordering platforms, or adding Intel Macs or mobile, takes a new maintainer-tier ADR.
- A pasted file stays in the landing folder too, so each paste leaves a copy there, and
  files copied but never pasted still land there.
- A paste made before the files land pastes what the clipboard held before.
- Each platform's clipboard code learns to read and write file lists, and the clipboard
  message family gains a files format, through the `protocol` serial lane
  ([R-NET-002](../RULES.md#R-NET-002)).
- A Mac user opens a first download through System Settings, and grants three or four
  permissions by hand before JControl works. Notarizing instead needs a paid Apple account,
  and so a new ADR.
- The release workflow holds a signing key; losing it means every Mac user grants the
  permissions again after the next update.
- The hello gains the sender's platform, through the `protocol` lane, so the Command and
  Ctrl swap knows which side is a Mac; the per-PC setting goes through `settings-schema`.
- macOS work can run ahead of a Mac only as far as the hosted runner reaches: the Mac
  milestone's demos wait for the maintainer to have a Mac, or a volunteer's.
- The first Mac users run a build no one has seen work. Whatever fails on a real Mac reaches
  them before it reaches the project, and a bug in the Mac app's updater could leave them
  updating by hand. The preview label is what tells them so.
- [ADR-0013](0013-distribution-and-compatibility.md) and ADR-0021 name the Windows and
  Ubuntu release files only. The Mac's release file, and how the updater checks and swaps
  the Mac app, are maintainer tier too, so M10's packaging and updater items each open an
  ADR that supersedes one of them before they build.
