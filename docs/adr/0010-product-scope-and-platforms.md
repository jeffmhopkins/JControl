<!-- @doc
id = "ADR-0010"
title = "Product scope and platforms"
kind = "adr"
status = "superseded"
superseded_by = "ADR-0020"
tier = "maintainer"
-->

# ADR-0010: Product scope and platforms

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0020](0020-files-on-the-shared-clipboard.md)
<!-- @generated end adr-status -->

> JControl shares input, clipboard and dragged files between paired PCs on one LAN, on Windows
> first, then Ubuntu's GNOME Wayland, then X11 and KDE Wayland. It stays free.

<a id="context"></a>
## Context
The maintainer uses Mouse without Borders between two Windows PCs and wants the same across a
third PC running Ubuntu's current release, which ships GNOME on Wayland only. Existing tools
either stop at Windows or leave out file drag and drop and easy pairing. Scope and platforms
are maintainer tier ([ADR-0003](0003-decision-tiers.md)).

<a id="decision"></a>
## Decision
- **Features:** a shared mouse and keyboard, a shared clipboard (text and images), file drag
  and drop of any size into a landing folder, discovery on the LAN, user-set PC names, and
  pairing by marking a PC discoverable and approving the PC that asks, with no codes. A
  pairing lasts until it is deleted on either PC. The details are in
  [PRODUCT](../PRODUCT.md).
- **Platforms, in this order:** Windows 10 and 11 (x64), working Windows to Windows first;
  Ubuntu's current release on GNOME Wayland, whose code may be built alongside but is tested
  only once Windows to Windows works; Linux on X11; KDE Plasma on Wayland. macOS and mobile are out of scope.
- **Cost:** free, forever. No paid tier, subscription or paid service.
- **Releases:** alpha until every feature works across the maintainer's three PCs (two
  Windows, one Ubuntu), then a beta. Outside contributions stay closed until the beta.

<a id="consequences"></a>
## Consequences

### Positive
- The first four milestones need only the maintainer's two Windows PCs.
- One person's setup is a concrete bar for "done".

### Negative
- GNOME Wayland first means the portal and libei path is built before the simpler X11 one.
- Adding macOS, or reordering platforms, takes a new maintainer-tier ADR.
