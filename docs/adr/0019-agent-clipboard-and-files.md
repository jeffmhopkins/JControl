<!-- @doc
id = "ADR-0019"
title = "Agent control over MCP: clipboard and files"
kind = "adr"
status = "superseded"
tier = "maintainer"
superseded_by = "ADR-0022"
-->

# ADR-0019: Agent control over MCP: clipboard and files

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0022](0022-agent-regions-and-windows.md)
<!-- @generated end adr-status -->

> ADR-0018's decision, restated with one change: an agent can also put text or an image
> on a PC's clipboard and send a file into a PC's landing folder, each behind a switch of
> its own on that PC, off on install. It supersedes ADR-0018.

<a id="context"></a>
## Context
[ADR-0018](0018-agents-bound-to-launcher.md) lets an agent the user paired take
screenshots and drive the mouse and keyboard on any of the user's PCs that allow it. The
maintainer wants one agent, paired on any one PC, to also paste and send files on every
PC that allows it. Today it can press `Ctrl+V` but can't choose what is pasted, and it
can't move a file from the PC it runs on to another: typing a long text key by key is
slow and limited to what the keyboard can type, and a file has no way across at all.

JControl already has both halves: it writes a PC's clipboard when a paired PC's copy
arrives, and it lands files a paired PC sends in the landing folder, with no prompt
([GUI decisions](../design/gui-decisions.md#behaviour), decision 5). What an agent may do on a PC is maintainer tier
([ADR-0003](0003-decision-tiers.md)), and an accepted ADR changes only by being superseded
([R-DOC-008](../RULES.md#R-DOC-008)), so this ADR restates ADR-0018 in full with the new
abilities.

<a id="decision"></a>
## Decision
- **Optional, off by default.** Each PC has its own "Allow agents to control this PC"
  switch, off on install. Under it, five abilities each have their own switch, also off:
  screenshots, mouse, keyboard, clipboard and files. Only that PC's own settings window
  changes them; no peer and no agent can.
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
  `key_press`, `type_text`, `set_clipboard` and `send_file`, each naming its target PC and
  monitor where it needs one. A refused call says which switch refused it.
- **Clipboard.** `set_clipboard` puts text (at most 512 KiB of UTF-8) or an image (a PNG,
  at most 16 MiB, the shared clipboard's own limit) on the target PC's clipboard, for the
  agent to paste there with `key_press`. It needs the target's **Clipboard** switch. An
  image travels to the target in chunks, as a screenshot comes back. What the agent puts
  there replaces what that PC's clipboard held, and goes nowhere else: the shared
  clipboard doesn't send it on to the user's other PCs. Files on the clipboard, and
  reading a PC's clipboard, are not part of this decision.
- **Files.** `send_file` sends one file from the PC the agent runs on, named by its path
  there, to the target PC's landing folder. It needs the target's **Files** switch. The
  target checks its switches first; only then does the file travel, over the same
  transfer stream as a dragged file, landing under a safe name that never replaces a file
  already there, and showing on both PCs' Transfers pages, where the user can cancel it.
  For the PC the agent runs on, the file is copied into that PC's own landing folder. The
  agent is told the folder it landed in. Folders are not sent.
- **The user always sees it and always wins.** While an agent acts on a PC, that PC shows an
  accent border, a banner naming the agent with a Stop button, and a dot on the tray icon.
  Stop, the shortcut `Ctrl+Alt+Esc`, or any movement of the user's own mouse or keyboard
  ends the agent's control at once; held keys and buttons are released
  ([R-INPUT-001](../RULES.md#R-INPUT-001)).
- **Audit log.** Each PC appends every agent request it acted on or refused to a log in the
  user's data folder: time, agent, the PC it came from, the action and its target. It never
  stores screenshot or pasted image pixels, typed or pasted text, or a sent file's name or
  content, only their size. Entries older than 30 days are deleted. The MCP page shows the latest
  entries.
- **Unchanged:** no elevation, so no agent reaches Windows' secure desktop; nothing goes off
  the LAN from JControl itself.
- **Delivery:** milestone [M9](../ROADMAP.md#m9) is part of the alpha bar: the 0.1.0 alpha
  ships with agent control on Windows, clipboard and files included, and the alpha waits
  for the M9 demo on two Windows PCs. Each Linux desktop follows as M5 and M6 bring it, and is part of the beta bar with
  the rest of Linux.

<a id="consequences"></a>
## Consequences

### Positive
- An agent can operate any of the user's PCs with no extra software, and no network port is
  opened for it.
- An agent can paste any text it can write, in any keyboard layout, or an image, and hand
  a file to any PC that allows it, without typing it key by key or a shared folder.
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
  serial lane ([R-NET-002](../RULES.md#R-NET-002)); the clipboard and file actions change
  it again, and add two switches to the settings through the `settings-schema` lane.
- A file an agent sends can carry anything the agent's own PC holds to another PC. The
  Files switch is off until the user turns it on, per PC, and every file shows on the
  Transfers page and in the audit log.
- What an agent puts on the clipboard can be read by any program on the target PC, as the
  user's own copies can.
