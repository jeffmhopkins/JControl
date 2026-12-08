<!-- @doc
id = "ADR-0022"
title = "Agent control over MCP: regions and windows"
kind = "adr"
status = "superseded"
tier = "maintainer"
superseded_by = "ADR-0024"
-->

# ADR-0022: Agent control over MCP: regions and windows

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0024](0024-network-agents.md)
<!-- @generated end adr-status -->

> ADR-0019's decision, restated with one change: `screenshot` may return one rectangle of
> a monitor, and a new `list_windows` tool gives the windows on screen and where they are,
> so an agent can look at one window. It supersedes ADR-0019.

<a id="context"></a>
## Context
[ADR-0019](0019-agent-clipboard-and-files.md) lets an agent take a screenshot of one whole
monitor. The maintainer asked that an agent can look at a chosen region of a chosen PC, and
at a single window where that is possible. A region is a rectangle of the monitor the
agent already may see, so it shipped within ADR-0019 (#176): `jcontrol mcp` cuts it from the
monitor's image on the agent's own PC, and the target and the wire are unchanged. This ADR
names it in the tool list. A window needs more: the agent has to learn where each
window is, which tells it every visible window's title, whether or not it looks at it.

Each platform answers differently. Windows lists top-level windows with their titles and
rectangles (`EnumWindows`, `DwmGetWindowAttribute`). X11 desktops publish their windows in
`_NET_CLIENT_LIST`, with `_NET_WM_NAME` and each window's geometry. Wayland gives no
program another program's windows or positions: GNOME has no such interface, and the
portals let only the user pick a window, in a dialog, for each capture. Capturing a window
covered by others is possible on Windows (`PrintWindow`, or Windows.Graphics.Capture) and
on X11 with the Composite extension, but each is a capture path of its own per platform,
and none exists on Wayland either. The maintainer chose the window list with a region
screenshot over that.

What an agent may do on a PC is maintainer tier ([ADR-0003](0003-decision-tiers.md)), and
an accepted ADR changes only by being superseded ([R-DOC-008](../RULES.md#R-DOC-008)), so
this ADR restates ADR-0019 in full with the new tool.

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
- **Tools.** `list_pcs`, `list_monitors`, `list_windows`, `screenshot` (one monitor, or
  one rectangle of it, one still image, on request; never a stream), `mouse_move`,
  `mouse_click`, `mouse_drag`, `scroll`, `key_press`, `type_text`, `set_clipboard` and
  `send_file`, each naming its target PC and monitor where it needs one. A refused call
  says which switch refused it.
- **Windows.** `list_windows` lists a PC's top-level application windows that are on
  screen now (not minimized, not cloaked or hidden, not JControl's own): each one's title,
  its program's name, whether it has the keyboard focus, and its rectangle as the monitor
  it is mostly on and that monitor's pixels, the coordinates `screenshot` and the pointer
  tools take. It needs the target's **Screenshots** switch, because a title can say as
  much as the window shows. A window is seen with a region `screenshot` of that rectangle:
  the pixels on screen there, so a window covered by another shows the one on top. No
  window is captured on its own, behind others, and no window is raised, moved or focused
  by this tool. It works on Windows and on Linux under X11; Wayland lets no program list
  other programs' windows or their positions, so on a Wayland desktop it is refused as
  not supported there.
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
  stores screenshot or pasted image pixels, typed or pasted text, a sent file's name or
  content, or a window's title or program, only their size or count. Entries older than 30 days are deleted. The MCP page shows the latest
  entries.
- **Unchanged:** no elevation, so no agent reaches Windows' secure desktop; nothing goes off
  the LAN from JControl itself.
- **Delivery:** milestone [M9](../ROADMAP.md#m9) is part of the alpha bar: the 0.1.0 alpha
  ships with agent control on Windows, clipboard and files included, and the alpha waits
  for the M9 demo on two Windows PCs. Each Linux desktop follows as M5 and M6 bring it, and is part of the beta bar with
  the rest of Linux. `list_windows` follows the alpha, on Windows and X11 together, and is
  not part of the alpha or beta bar.

<a id="consequences"></a>
## Consequences

### Positive
- An agent can operate any of the user's PCs with no extra software, and no network port is
  opened for it.
- An agent can paste any text it can write, in any keyboard layout, or an image, and hand
  a file to any PC that allows it, without typing it key by key or a shared folder.
- Off by default and paired like a PC, so a PC whose user never turns it on is unchanged.
- An agent can find a window by its title and look at just that window, instead of
  searching a whole monitor's screenshot for it, which costs it fewer tokens and fewer
  mistakes.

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
- A window's title can name what the user is reading or writing, including windows the
  agent never looked at. It goes to the agent's model provider like a screenshot, and only
  where the Screenshots switch already allows it.
- A window on Wayland can't be listed, so agents there still find windows in a whole
  screenshot. A window partly off its monitor, or across two, is listed by the monitor it
  is mostly on, and its rectangle is cut to that monitor.
- `list_windows` is a new agent action and reply in `jc-proto`, through the `protocol`
  serial lane, and a window enumeration in each platform crate.
