<!-- @doc
id = "ADR-0031"
title = "One shared pointer: every PC's input drives the active PC"
kind = "adr"
status = "superseded"
tier = "agent"
superseded_by = "ADR-0032"
-->

# ADR-0031: One shared pointer: every PC's input drives the active PC

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0032](0032-shared-pointer-joining-again.md)
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
Until protocol 14 each PC's mouse and keyboard belonged to that PC alone. A PC was at home,
away (its devices drove one peer) or controlled (one peer's devices drove it), and the hand
over was a pair of messages between those two PCs: `Enter` from the PC whose pointer
crossed, `Leave` back from the PC it was on. No PC knew what the others were doing.

On the maintainer's two Windows PCs, with mice and keyboards moved between them while
another sharing app was quit, that left input stuck:

- A PC away at a peer swallows its own input. Unplug its mouse there and plug it into the
  peer, and nothing on the peer can bring that input back: the peer's own mouse moves a
  pointer the crossing doesn't follow, so it never reaches an edge, and only `Ctrl+Alt+Esc`
  on the first PC's keyboard frees it.
- A controlled PC ignores its own mouse, so the next injected move jumps the pointer back
  to where the controller last put it.
- With a mouse on each PC there are two pointers, and a keyboard types on its own PC, not
  where the user is looking.

The maintainer asked for a shared understanding, on every input event, of where the mouse
and keyboard are, on every PC running JControl, and chose, on a decision card in the
project thread "Keep mouse and keyboard from getting stuck", one shared pointer: every PC's
mouse and keyboard drive whichever PC is active, as Mouse Without Borders does.

<a id="decision"></a>
## Decision
- **One active PC.** The pointer is on one PC, the active one. Every other connected PC
  swallows its own mouse and keyboard and sends them to the active PC, which plays them
  with its own. Any mouse moving the pointer past the active PC's edge makes the PC there
  active.
- **Stamped activations.** A PC that makes a PC active sends `Input::Active` to every PC it
  is connected to, with a stamp: one more than the highest count it has seen, and itself
  as the tie-break. A PC takes and passes on only a later stamp than its own, so every PC
  ends with the same latest activation however messages cross. A PC that gets input while
  it isn't active answers, once per activation, with the one it holds. A session opening
  shares the latest one (`Input::Current`) without taking over an idle PC's input.
- **Taking it back.** `Ctrl+Alt+Esc` on any keyboard makes its PC active. A PC that pauses,
  loses its capture, or loses its session with the active PC works on its own until the
  pointer next crosses; an active PC that quits or pauses sends `Input::Leave`, which does
  the same for every PC whose input went to it.
- **Nothing stays held.** A PC whose input stops going to a PC sends there the `Up` of every
  `Down` it sent; the active PC releases what each peer pressed when that peer leaves, and
  everything when it stops being active ([R-INPUT-001](../RULES.md#R-INPUT-001)).
- **Software doesn't cross.** Captures report a move made by software, JControl's own or
  another program's, as `CapturedEvent::InjectedAt`, which never crosses an edge.
- The wire protocol goes to 15: `Enter` gives way to `Active`, `Leave` loses its position,
  and `Current` is new.

<a id="consequences"></a>
## Consequences

### Positive
- Plugging, unplugging or moving a mouse or keyboard between PCs never strands input: any
  device on any PC reaches the active PC, and any mouse can move the pointer anywhere.
- Two PCs never disagree for long about where input goes; a scenario test plays thousands
  of random interleavings of device use, unplugs, home keys, lost captures, pauses and
  session drops, and checks they agree and nothing stays held.

### Negative
- A PC that is not active swallows its own input, so two people can't use two paired PCs
  at once; one of them pauses sharing.
- A PC with a mouse but no session to the active PC works on its own, so a split network
  can still show two pointers until it heals and the pointer next crosses.
- Builds on protocol 14 and 15 don't talk; both PCs need the new version.
