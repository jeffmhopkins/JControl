<!-- @doc
id = "ADR-0016"
title = "Bundled font licences"
kind = "adr"
status = "proposed"
tier = "maintainer"
-->

# ADR-0016: Bundled font licences

<!-- @generated begin adr-status -->
> **Status:** proposed
<!-- @generated end adr-status -->

> Fonts bundled with JControl as assets may be under the SIL Open Font License 1.1. This
> extends [ADR-0011](0011-licence-and-dependency-licences.md) for fonts only.

<a id="context"></a>
## Context
The approved look (direction C, "Friendly") uses Figtree for text and Geist Mono for
fingerprints. Both are under the SIL Open Font License 1.1 (OFL-1.1), the usual licence for
open fonts. The settings window embeds them in the binary, since egui draws its own text and
can't count on either font being installed.

[ADR-0011](0011-licence-and-dependency-licences.md) lists the licences dependencies may use,
and OFL-1.1 isn't on it. `cargo deny` checks only Cargo dependencies, so it never sees a font
shipped as an asset. The maintainer chose to allow OFL-1.1 for bundled fonts on the decision
card for PR #23 (card `cmsg_01RuSWLNPy6CV1CUKTiLkjjfXPfQg9pzUfD4e4SVT17PiQ`, option "Allow
OFL for fonts").

OFL-1.1 allows a font to be bundled, embedded and redistributed with software under any
licence. It asks that the font isn't sold on its own, that its copyright and licence text
travel with it, and that a modified font doesn't use the reserved font name.

<a id="decision"></a>
## Decision
- A font bundled as an asset may be under OFL-1.1, in addition to the licences ADR-0011
  lists.
- Each bundled font ships beside its licence text, in the same assets folder, and the PR
  that adds it names the font and its licence.
- A bundled font is used as published. JControl never ships a modified font under the
  original's reserved name.
- This covers fonts only. A Cargo dependency, or any other asset, under OFL-1.1 still needs
  a maintainer decision under ADR-0011.

<a id="consequences"></a>
## Consequences

### Positive
- The window uses the typefaces of the approved look, the same on Windows and Ubuntu.
- The licence of every font is next to the font, ready for an installer's notices.

### Negative
- `cargo deny` can't check fonts, so review is what holds this rule: a PR adding a font
  names its licence, and the reviewer checks it.
- Packaging (the Windows installer and the `.deb`) must carry the fonts' licence texts with
  the binary's other notices.
