<!-- @doc
id = "ADR-0032"
title = "One shared pointer: a PC sent home by itself joins again at a press"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0032: One shared pointer: a PC sent home by itself joins again at a press

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

<a id="context"></a>
## Context
[ADR-0031](0031-one-shared-pointer.md) gave every connected PC one shared pointer: each PC's
mouse and keyboard drive the active PC, the one the pointer is on. It left one way for them
to drift apart. A PC that loses its capture, or its session with the active PC, works on its
own until the pointer next crosses an edge. On Windows every lock screen and admin prompt
loses the capture, and any network drop closes the session.

So with the mouse plugged into A and the keyboard into B, an admin prompt on A sends A's
mouse home while B stays the active PC. The user clicks on A and types, and the text lands
on B. The same goes for two PCs with a mouse and keyboard each. Nothing tells the user that
pushing the pointer across an edge would put it right. The maintainer's report of having to
move a mouse to the other PC to get things working fits this, though its cause isn't
confirmed.

Taking the pointer at the moment the capture is lost would be wrong: a PC that locks itself
while its user works elsewhere would pull every keyboard to its lock screen.

This ADR keeps ADR-0031's decision and changes only how such a PC joins again.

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
  loses its capture, or loses its session with the active PC works on its own; an active PC
  that quits or pauses sends `Input::Leave`, which does the same for every PC whose input
  went to it.
- **Joining again.** A PC on its own joins when the pointer next crosses. One whose input
  came home by itself, from a lost capture or a dropped session, joins sooner: the first key
  or button pressed on it, once the active PC is connected and not paused, makes it the
  active PC. Moving its mouse alone doesn't. A PC that paused, or whose active PC paused or
  quit, was sent home by someone's choice, so it still waits for a crossing.
- **Nothing stays held.** A PC whose input stops going to a PC sends there the `Up` of every
  `Down` it sent; the active PC releases what each peer pressed when that peer leaves, and
  everything when it stops being active ([R-INPUT-001](../RULES.md#R-INPUT-001)).
- **Software doesn't cross.** Captures report a move made by software, JControl's own or
  another program's, as `CapturedEvent::InjectedAt`, which never crosses an edge.
- The wire protocol stays at 15, as ADR-0031 set it.

<a id="consequences"></a>
## Consequences

### Positive
- Plugging, unplugging or moving a mouse or keyboard between PCs never strands input, as
  under ADR-0031, and that now holds after a lock screen, an admin prompt or a network drop
  too: a click or a key brings every device to the PC in use.
- No message changes, so a PC with this and one without it still work together.

### Negative
- A PC that is not active swallows its own input, so two people can't use two paired PCs
  at once; one of them pauses sharing. After a drop or a lock screen, a press on the PC that
  came home takes the pointer from whoever is using the other one.
- On Wayland a PC sees its own keys and clicks only while the pointer is on another PC, so
  there it still joins at the next crossing.
- A PC with a mouse but no session to the active PC works on its own, so a split network
  can still show two pointers until it heals and the user next presses something there.
