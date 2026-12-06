<!-- @doc
id = "ADR-0018"
title = "Agent control over MCP: agents bound to their launcher"
kind = "adr"
status = "superseded"
tier = "maintainer"
superseded_by = "ADR-0019"
-->

# ADR-0018: Agent control over MCP: agents bound to their launcher

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0019](0019-agent-clipboard-and-files.md)
<!-- @generated end adr-status -->

> ADR-0017's decision, restated with two changes: each paired agent is bound to the MCP
> client that launched it as well as to its key, and the ADR says plainly that the OS user
> account is the trust boundary. It supersedes ADR-0017.

<a id="context"></a>
## Context
[ADR-0017](0017-agent-control-in-alpha.md) says that "the pairing prompt and the per-agent
key are what stop" another program running as the same user from acting unapproved. Review
of `jcontrol mcp` (#116, N2) showed that this claims too much. The agent's key sits in the
user's credential store, and any program running as that user can read it, or simply run
`jcontrol mcp --name "<an approved agent>"`. It then answers each connection's challenge
exactly as the real agent does. No user-space design fully stops a program that runs as
the user. Such a program can already take screenshots and inject input on its own PC
without JControl, so what JControl adds for it is reach to the user's other PCs.

The maintainer asked that each agent be bound one to one at first pair, and that nothing be
added for the user beyond the first-pair approval. Binding each agent also to the program
that launched `jcontrol mcp` raises the bar for a stray script reusing an approved agent's
key, and costs the user nothing. Who an agent is and what may act on a PC is maintainer tier
([ADR-0003](0003-decision-tiers.md)), and an accepted ADR changes only by being superseded
([R-DOC-008](../RULES.md#R-DOC-008)).

<a id="decision"></a>
## Decision
- **Optional, off by default.** Each PC has its own "Allow agents to control this PC"
  switch, off on install. Under it, three abilities each have their own switch, also off:
  screenshots, mouse, keyboard. Only that PC's own settings window changes them; no peer
  and no agent can.
- **Local transport only.** The agent's MCP client starts `jcontrol mcp`, which speaks MCP
  over stdio and relays to the running JControl process over a local channel only the
  signed-in user can open: a named pipe with a current-user ACL on Windows, a socket with
  mode `0600` under `$XDG_RUNTIME_DIR` on Linux. JControl opens no TCP or HTTP listener for
  MCP.
- **Agents pair like PCs.** On first start, `jcontrol mcp` makes a key pair for the agent,
  kept in the OS credential store, and asks to pair. The PC accepts the ask only while its
  user has turned on **Agent pairing**, which, like Discoverable, turns itself off once an
  agent pairs or after two minutes. The prompt shows the agent's name, the PC it runs on
  and a short fingerprint with colour squares, which the agent also prints; the user
  presses Approve or Decline. Trust lasts until the agent is removed on any of the user's
  PCs, which removes it on all of them. A removed key is never approved again: the agent
  makes a new key and asks to pair with that.
- **Each agent is bound to its launcher.** On each connection the PC finds the MCP client
  that started `jcontrol mcp`: the client's process on the local channel's other end, then
  that process's parent. At first pair it records that client's executable name and, on
  Windows, the publisher of its code signature; on Linux, its executable path. The prompt
  shows it on one more line, with nothing more for the user to do. Later connections whose
  launcher differs are refused. An update by the same publisher, or a package update to the
  same path, still matches, so updates need no new pairing.
- **Trust boundary.** The OS user account is the boundary. The key, the challenge on each
  connection and the launcher binding stop a stray program reusing an approved agent. They
  can't stop a program running as the user that starts the approved client itself or
  injects into it. "Agents on my other PCs" stays off until the user turns it on, so such a
  program reaches only the PC it already runs on.
- **Reach through the mesh is opt-in per PC.** An agent always reaches the PC it runs on (if
  that PC allows agents). It reaches another paired PC only if that PC's own "Agents on my
  other PCs" switch is on, over the existing encrypted QUIC link. The target checks its
  own switches and that the agent was approved on a PC it is paired with, for every request.
- **Tools.** `list_pcs`, `list_monitors`, `screenshot` (one monitor, one still image, on
  request; never a stream), `mouse_move`, `mouse_click`, `mouse_drag`, `scroll`,
  `key_press` and `type_text`, each naming its target PC and monitor. A refused call says
  which switch refused it.
- **The user always sees it and always wins.** While an agent acts on a PC, that PC shows an
  accent border, a banner naming the agent with a Stop button, and a dot on the tray icon.
  Stop, the shortcut `Ctrl+Alt+Esc`, or any movement of the user's own mouse or keyboard
  ends the agent's control at once; held keys and buttons are released
  ([R-INPUT-001](../RULES.md#R-INPUT-001)).
- **Audit log.** Each PC appends every agent request it acted on or refused to a log in the
  user's data folder: time, agent, the PC it came from, the action and its target. It never
  stores screenshot pixels or typed text, only their size. Entries older than 30 days are
  deleted. The MCP page shows the latest entries.
- **Unchanged:** no elevation, so no agent reaches Windows' secure desktop; nothing goes off
  the LAN from JControl itself.
- **Delivery:** milestone [M9](../ROADMAP.md#m9) is part of the alpha bar: the 0.1.0 alpha
  ships with agent control on Windows, and the alpha waits for the M9 demo on two Windows
  PCs. Each Linux desktop follows as M5 and M6 bring it, and is part of the beta bar with
  the rest of Linux.

<a id="consequences"></a>
## Consequences

### Positive
- An agent can operate any of the user's PCs with no extra software, and no network port is
  opened for it.
- Off by default and paired like a PC, so a PC whose user never turns it on is unchanged.

### Negative
- A screenshot handed to an agent may leave the LAN through that agent's own model provider.
  JControl can't prevent that; the pairing prompt and the MCP page say so.
- Any program running as the same user can start `jcontrol mcp`. The pairing prompt, the
  per-agent key and the launcher binding stop casual reuse of an approved agent, but not a
  program that runs the approved client itself (Trust boundary).
- Finding the launcher needs OS calls on each platform, including a little more `unsafe` on
  Windows. A client whose launcher can't be identified is refused, never trusted.
- Screenshots on GNOME Wayland go through the Screenshot or ScreenCast portal, which asks
  the user's permission the first time.
- A new message family in `jc-proto` for relayed agent requests, through the `protocol`
  serial lane ([R-NET-002](../RULES.md#R-NET-002)).
