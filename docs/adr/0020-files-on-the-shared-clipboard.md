<!-- @doc
id = "ADR-0020"
title = "Product scope: files on the shared clipboard"
kind = "adr"
status = "superseded"
superseded_by = "ADR-0023"
tier = "maintainer"
-->

# ADR-0020: Product scope: files on the shared clipboard

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0023](0023-macos-support.md)
<!-- @generated end adr-status -->

> ADR-0010's decision, restated with one change: the shared clipboard also carries files.
> Files copied in Explorer or a Linux file manager paste on the PC the pointer goes to.
> They are sent into its landing folder once that PC becomes active, and its clipboard then
> holds the landed files. It supersedes ADR-0010.

<a id="context"></a>
## Context
[ADR-0010](0010-product-scope-and-platforms.md) scopes the shared clipboard to text and
images. Files cross only by dragging them off a screen edge (M4). The maintainer wants the
other way that Mouse without Borders users expect: copy files on one PC with `Ctrl+C`, move
to another and paste them there with `Ctrl+V`, in the 0.1.0 alpha.

Each platform keeps copied files as a list of paths: `CF_HDROP` on Windows, and
`text/uri-list` plus `x-special/gnome-copied-files` (GNOME) on Wayland and X11. A path on
one PC means nothing on another, so the files must exist on the pasting PC before its
clipboard can name them. There are two ways to do that:

- **Send on copy, paste from the landing folder.** The files travel when the copy is shared,
  land in the landing folder as a dropped file does, and the other PC's clipboard then
  holds the paths of the landed files. Every app pastes them as local files.
- **Delayed rendering.** The other PC's clipboard announces files whose bytes arrive only
  when an app pastes. Windows supports this only through a virtual-file COM data object
  (`CFSTR_FILEDESCRIPTOR`), which many apps don't accept, and the Wayland Clipboard portal
  has no way to offer files that don't exist yet.

What the product does is maintainer tier ([ADR-0003](0003-decision-tiers.md)), and an
accepted ADR changes only by being superseded ([R-DOC-008](../RULES.md#R-DOC-008)), so this
ADR restates ADR-0010 in full.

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
  only once Windows to Windows works; Linux on X11; KDE Plasma on Wayland. macOS and mobile
  are out of scope.
- **Cost:** free, forever. No paid tier, subscription or paid service.
- **Releases:** alpha until every feature works across the maintainer's three PCs (two
  Windows, one Ubuntu), then a beta. Outside contributions stay closed until the beta.
- **Delivery:** files on the clipboard are part of the 0.1.0 alpha, Windows to Windows first,
  and each Linux desktop as M5 and M6 bring its clipboard.

<a id="consequences"></a>
## Consequences

### Positive
- The first four milestones need only the maintainer's two Windows PCs.
- One person's setup is a concrete bar for "done".
- Copied files paste in every app that accepts pasted files, on every platform, because they
  are ordinary local files by the time the clipboard names them.
- The transfer path, landing folder, progress and cancel are the drag's own (M4), so files
  on the clipboard add no second way to move bytes.

### Negative
- GNOME Wayland first means the portal and libei path is built before the simpler X11 one.
- Adding macOS, or reordering platforms, takes a new maintainer-tier ADR.
- A pasted file stays in the landing folder too, so each paste leaves a copy there, and
  files copied but never pasted still land there.
- A paste made before the files land pastes what the clipboard held before.
- Each platform's clipboard code learns to read and write file lists, and the clipboard
  message family gains a files format, through the `protocol` serial lane
  ([R-NET-002](../RULES.md#R-NET-002)).
- Agents can't yet put files on a PC's clipboard: the agent clipboard tools leave that out,
  and it is a small follow-up once this lands.
