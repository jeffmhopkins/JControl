<!-- @doc
id = "ADR-0015"
title = "Agent control over MCP"
kind = "adr"
status = "superseded"
tier = "maintainer"
superseded_by = "ADR-0017"
-->

# ADR-0015: Agent control over MCP

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0017](0017-agent-control-in-alpha.md)
<!-- @generated end adr-status -->

> An optional MCP server lets an AI agent the user paired take screenshots and drive the
> mouse and keyboard on the user's own PCs. It is off on every PC until its user turns it on,
> it is reached only from the same PC, and every action shows on screen and in a local log.

<a id="context"></a>
## Context
The maintainer wants an AI agent, such as Claude Desktop or Claude Code, to see and use his
PCs through the [Model Context Protocol](https://modelcontextprotocol.io/specification):
capture a screenshot, move and click the mouse, and type. JControl already injects input
into every paired PC and runs in the user's session on each, so it is a natural host.

This adds a feature to [ADR-0010](0010-product-scope-and-platforms.md)'s list and lets a
new kind of client act on a PC, which [ADR-0012](0012-security-and-privacy.md) didn't
consider. [PRODUCT › Out of scope](../PRODUCT.md#out-of-scope) also lists screen viewing.
Scope and what a client may access are maintainer tier
([ADR-0003](0003-decision-tiers.md)). This ADR adds to both ADRs and contradicts neither:
nothing leaves the LAN, and only approved peers act on a PC.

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
  PCs, which removes it on all of them.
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
- **Delivery:** milestone [M9](../ROADMAP.md#m9), Windows first, then each Linux desktop as
  M5 and M6 bring it. It is not part of the alpha or beta bar.

<a id="consequences"></a>
## Consequences

### Positive
- An agent can operate any of the user's PCs with no extra software, and no network port is
  opened for it.
- Off by default and paired like a PC, so a PC whose user never turns it on is unchanged.

### Negative
- A screenshot handed to an agent may leave the LAN through that agent's own model provider.
  JControl can't prevent that; the pairing prompt and the MCP page say so.
- Any program running as the same user could start `jcontrol mcp`; the pairing prompt and
  the per-agent key are what stop it acting unapproved.
- Screenshots on GNOME Wayland go through the Screenshot or ScreenCast portal, which asks
  the user's permission the first time.
- A new message family in `jc-proto` for relayed agent requests, through the `protocol`
  serial lane ([R-NET-002](../RULES.md#R-NET-002)).
