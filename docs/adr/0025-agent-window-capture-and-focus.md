<!-- @doc
id = "ADR-0025"
title = "Agent control over MCP: window capture and focus"
kind = "adr"
status = "accepted"
tier = "maintainer"
-->

# ADR-0025: Agent control over MCP: window capture and focus

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

> ADR-0024's decision, restated with one change: `list_windows` gives each window an id,
> a new `screenshot_window` tool captures one window's own pixels even where other windows
> cover it, and a new `focus_window` tool brings a window to the front with the keyboard
> focus. It supersedes ADR-0024.

<a id="context"></a>
## Context
[ADR-0024](0024-network-agents.md) lets an agent find a window with `list_windows` and see
it with a region `screenshot` of its rectangle: the pixels on screen there, so a window
covered by another shows the one on top. It decides that no window is captured on its own,
behind others, and that no tool raises, moves or focuses a window. The maintainer asked for
both: an agent that has to read or drive one window can't, today, unless the user brings it
to the front, and an agent can only reach it itself through a click on a part of it that
shows or a guess at Alt+Tab.

Each platform can do both for a program that is not the window's own:

- **Windows.** Windows.Graphics.Capture captures one window's frames as the compositor
  draws them, covered or not (`IGraphicsCaptureItemInterop::CreateForWindow`); a single
  frame is one still image. Where it is missing or fails, `PrintWindow` with
  `PW_RENDERFULLCONTENT` asks the window to draw itself into a bitmap. Neither draws a
  minimized window. Bringing a window to the front is `ShowWindow(SW_RESTORE)` and
  `SetForegroundWindow`; Windows lets a background process do that only in narrow cases
  (the foreground lock), so the usual workaround attaches to the foreground window's input
  thread (`AttachThreadInput`) and sends an Alt key press first, as an injected key that
  JControl's own input watch already ignores.
- **X11.** The Composite extension keeps each window's contents in an off-screen pixmap
  (`NameWindowPixmap`), readable whatever covers it, while a compositing window manager
  runs or once JControl redirects the window itself. An EWMH window manager raises and
  focuses a window, restoring it if minimized, on a `_NET_ACTIVE_WINDOW` request to the
  root window.
- **Wayland** gives no program another program's windows, so neither works there, as
  `list_windows` doesn't.
- **macOS** ([ADR-0023](0023-macos-support.md)) has both: ScreenCaptureKit captures one
  window by its `CGWindowID`, and the Accessibility API raises it.

An agent names a window by an id the target gave it in `list_windows`: the window handle
on Windows (`HWND`), the X window id (`XID`) on X11, the `CGWindowID` on macOS. Each fits
in 64 bits and stays the same while the window exists. It means nothing on another PC.

What an agent may do on a PC is maintainer tier ([ADR-0003](0003-decision-tiers.md)), and
an accepted ADR changes only by being superseded ([R-DOC-008](../RULES.md#R-DOC-008)), so
this ADR restates ADR-0024 in full with the change.

<a id="decision"></a>
## Decision
- **Optional, off by default.** Each PC has its own "Allow agents to control this PC"
  switch, off on install. Under it, five abilities each have their own switch, also off:
  screenshots, mouse, keyboard, clipboard and files. Under it too are two switches for where
  an agent may run, both off: **Agents on my other PCs** and **Agents from other machines
  on my network**. The second is the only new switch: the five ability switches apply to
  every agent alike, wherever it runs, with no separate set for network agents. Only that PC's
  own settings window changes any of them; no peer and no agent can.
- **Two transports, no new port.**
  - *Local:* an agent on one of the user's PCs is unchanged from ADR-0022. Its MCP client
    starts `jcontrol mcp`, which speaks MCP over stdio and relays to the running JControl
    process over a local channel only the signed-in user can open: a named pipe with a
    current-user ACL on Windows, a socket with mode `0600` under `$XDG_RUNTIME_DIR` on
    Linux.
  - *Network:* an agent on another machine runs `jcontrol mcp --remote <pc>`, which speaks
    MCP over stdio and connects to that PC's existing QUIC endpoint, on its existing port,
    with the same suite as two PCs: mutual TLS 1.3, X25519MLKEM768, AES-256-GCM, ECDSA
    P-384. It uses its own ALPN id, so the endpoint tells an agent connection from a PC's
    at the handshake; an agent connection carries agent requests and their replies only,
    never PC messages, clipboard sync or input. The endpoint accepts it only from a LAN
    address ([R-NET-001](../RULES.md#R-NET-001)) and only while that PC's **Agents from
    other machines on my network** switch is on; when the switch turns off, open agent
    connections close.
  - JControl opens no TCP or HTTP listener for MCP, and no new port.
- **Agents pair like PCs.** On first start, `jcontrol mcp` makes a key pair for the agent
  and asks to pair. The PC accepts the ask only while its user has turned on **Agent
  pairing**, which, like Discoverable, turns itself off once an agent pairs or after two
  minutes. The prompt shows the agent's name, where it runs and a short fingerprint with
  colour squares, which the agent also prints; the user presses Approve or Decline. Trust
  lasts until the agent is removed on any of the user's PCs, which removes it on all of
  them. A removed key is never approved again: the agent makes a new key and asks to pair
  with that.
- **Each agent is bound to where it runs.**
  - *Local:* bound to its launcher, as in ADR-0022. On each connection the PC finds the MCP
    client that started `jcontrol mcp`: the client's process on the local channel's other
    end, then that process's parent. At first pair it records that client's executable name
    and, on Windows, the publisher of its code signature; on Linux, its executable path.
    The prompt shows it on one more line. Later connections whose launcher differs are
    refused. An update by the same publisher, or a package update to the same path, still
    matches.
  - *Network:* bound to the agent key and the machine's identity. A machine that runs
    `jcontrol mcp --remote` has its own ECDSA P-384 identity, made on first start and shared
    by every agent on that machine; it is the TLS client certificate. At first pair the PC
    pins both the agent's key and that machine identity, and later connections must
    present the same machine identity and prove the same agent key (a challenge signed on
    the connection). An agent key presented from any other machine identity is refused.
    The prompt for a network agent shows the agent's name, the machine's name and its
    address, and the agent's fingerprint with colour squares. The address is shown and
    logged, never pinned, so a new DHCP lease needs no new pairing. The agent pins the
    PC's identity too: at pairing it is the one the PC advertises over mDNS, which the
    agent prints for the user to compare with the PC's This PC page.
- **Keys on a headless machine.** `jcontrol mcp --remote` keeps its agent key and the
  machine identity in files, never in a desktop keyring: under
  `$XDG_CONFIG_HOME/jcontrol/` by default, or in the folder that the `JCONTROL_KEY_DIR`
  environment variable names. It creates each file with mode `0600` in a `0700` folder, and
  refuses to start if either is readable by another user, saying which file and the mode it
  needs. This is the one exception to [R-SEC-001](../RULES.md#R-SEC-001), which this ADR
  amends to name it: a machine with no OS credential store keeps these two keys in such
  files, and nothing else. The PCs keep everything in their credential stores as now.
- **Trust boundary.** For a local agent, the OS user account on the PC is the boundary, as
  in ADR-0022: the key, the challenge and the launcher binding stop a stray program reusing
  an approved agent, but not a program running as the user that starts the approved client
  itself or injects into it. For a network agent, the boundary is the account that can read
  its key files on the machine it runs on, and that machine's root. Anyone who copies both
  files can act as the agent from anywhere on the LAN until the user removes it. Nothing
  off the LAN can connect. Both where-it-runs switches stay off until the user turns them
  on, per PC.
- **Reach through the mesh is opt-in per PC.** An agent always reaches the PC it paired with
  (if that PC allows agents, and, for a network agent, allows network agents). It reaches
  another paired PC only over the existing encrypted QUIC link between the two PCs, and
  only if that PC's own switch for where the agent runs is on: **Agents on my other PCs**
  for an agent on one of the user's PCs, **Agents from other machines on my network** for
  a network agent. The target checks its own switches and that the agent was approved on a
  PC it is paired with, for every request. A network agent connects only to the PC it
  paired with; it never connects to another PC directly.
- **The headless build.** `jcontrol mcp --remote <pc>` runs with no display, tray or
  desktop keyring. `<pc>` is the PC's name. The build finds PCs over mDNS
  (`_jcontrol._udp`), and `jcontrol mcp --remote --list` lists the ones it sees. A PC
  advertises its name and fingerprint only while it is discoverable
  ([R-NET-001](../RULES.md#R-NET-001)), so it does the same while **Agent pairing** is on
  and network agents are allowed. Approve gives the agent the PC's pairing-tag secret, as
  paired PCs share theirs ([ADR-0014](0014-architecture.md)), and the agent finds the PC
  afterwards by its hourly tags and its last address, never by its name on the wire. It is
  published on each GitHub release as one more asset: a statically linked x86-64 Linux
  binary with a `.sha256` file beside it, so another project can install a pinned version
  and check it with no Rust toolchain. Other architectures may follow.
- **Version mismatch.** An agent connection exchanges hellos first, as two PCs do. If the
  protocol versions differ, both sides refuse and `jcontrol mcp --remote` says so on stderr
  and in every tool result, naming both protocol versions and both release versions, and
  which side to update. The PC logs it in the audit log as a refused connection.
- **Tools.** `list_pcs`, `list_monitors`, `list_windows`, `screenshot` (one monitor, or
  one rectangle of it, one still image, on request; never a stream), `screenshot_window`,
  `focus_window`, `mouse_move`, `mouse_click`, `mouse_drag`, `scroll`, `key_press`,
  `type_text`, `set_clipboard` and `send_file`, each naming its target PC and the monitor
  or window it acts on where it needs one. A refused call says which switch refused it. A
  network agent gets the same tools; `list_pcs` lists only the PCs it can reach.
- **Windows.** `list_windows` lists a PC's top-level application windows that are on
  screen now (not minimized, not cloaked or hidden, not JControl's own): each one's id
  (`window`), title, its program's name, whether it has the keyboard focus, and its
  rectangle as the monitor it is mostly on and that monitor's pixels, the coordinates
  `screenshot` and the pointer tools take. The id is the PC's own handle for the window:
  `HWND` on Windows, `XID` on X11, `CGWindowID` on macOS, as a 64-bit number that stays the
  same while the window exists and means nothing on another PC. It needs the target's
  **Screenshots** switch, because a title can say as much as the window shows. It works on
  Windows, on Linux under X11 and on macOS; on a Wayland desktop it is refused as not
  supported there.
- **Seeing one window.** `screenshot_window` takes the target PC and a window id from
  `list_windows`, and returns one still image of that window's own pixels, even where other
  windows cover it, as a PNG, with the window's whole rectangle as the monitor it is mostly
  on and its left, top, width and height in that monitor's pixels, so a pixel of the image
  maps to the point the pointer tools take. It needs the target's **Screenshots** switch,
  like `screenshot`. The target captures only a window that `list_windows` would list now,
  or one of those that is minimized; a minimized window fails with "window is minimized",
  and any other id fails as no such window. On Windows it uses Windows.Graphics.Capture,
  falling back to `PrintWindow` with `PW_RENDERFULLCONTENT`; on X11, the Composite
  extension. A region `screenshot` of a window's rectangle still gives the pixels on
  screen there.
- **Bringing a window forward.** `focus_window` takes the target PC and a window id from
  `list_windows`, or one of those windows that is minimized, restores it if it is
  minimized, and brings it to the front with the keyboard focus. It is an act, as a click
  is: it needs the target's **Mouse** switch, since a click on the window does the same,
  takes control of the PC like the pointer and key tools, and shows in the banner and the
  audit log. On Windows it uses `ShowWindow(SW_RESTORE)` and `SetForegroundWindow`, with
  `AttachThreadInput` and an injected Alt key press to pass the foreground lock; on X11, a
  `_NET_ACTIVE_WINDOW` request to the window manager. No tool moves, resizes or closes a
  window.
- **Where each works.** Both window tools work on Windows and on Linux under X11, and on
  macOS when its agent support lands ([ADR-0023](0023-macos-support.md)). On a Wayland
  desktop each is refused as not supported there, as `list_windows` is.
- **Clipboard.** `set_clipboard` puts text (at most 512 KiB of UTF-8) or an image (a PNG,
  at most 16 MiB, the shared clipboard's own limit) on the target PC's clipboard, for the
  agent to paste there with `key_press`. It needs the target's **Clipboard** switch. An
  image travels to the target in chunks, as a screenshot comes back. What the agent puts
  there replaces what that PC's clipboard held, and goes nowhere else: the shared
  clipboard doesn't send it on to the user's other PCs. Files on the clipboard, and
  reading a PC's clipboard, are not part of this decision.
- **Files.** `send_file` sends one file from the machine the agent runs on, named by its
  path there, to the target PC's landing folder. It needs the target's **Files** switch.
  The target checks its switches first; only then does the file travel, over the same
  transfer stream as a dragged file, landing under a safe name that never replaces a file
  already there, and showing on the target's Transfers page, where the user can cancel it,
  and on the sending PC's too when the sender is one of the user's PCs. For the PC a local
  agent runs on, the file is copied into that PC's own landing folder. The agent is told
  the folder it landed in. Folders are not sent.
- **The user always sees it and always wins.** While an agent acts on a PC, that PC shows an
  accent border, a banner naming the agent (and, for a network agent, its machine) with a
  Stop button, and a dot on the tray icon. Stop, the shortcut `Ctrl+Alt+Esc`, or any
  movement of the user's own mouse or keyboard ends the agent's control at once; held keys
  and buttons are released ([R-INPUT-001](../RULES.md#R-INPUT-001)).
- **Audit log.** Each PC appends every agent request it acted on or refused to a log in the
  user's data folder: time, agent, where it came from (the PC it runs on, or a network
  agent's machine name and address), the action and its target. It never stores screenshot
  or pasted image pixels, typed or pasted text, a sent file's name or content, or a
  window's title or program, only their size or count; a window tool's entry names no
  window, only the image size for `screenshot_window`. Entries older than 30 days are
  deleted. The MCP page shows the latest entries.
- **Unchanged:** no elevation, so no agent reaches Windows' secure desktop; nothing goes off
  the LAN from JControl itself.
- **Delivery:** agent control and network agents stay as ADR-0024 delivered them. The window
  id, `screenshot_window` and `focus_window` come next, on Windows and X11 together, through
  the `protocol` serial lane; macOS fills them with its own agent support. Their check, on a
  Windows PC and an X11 desktop: with Notepad covered by another window, `screenshot_window`
  shows Notepad's text; with Notepad minimized it fails with "window is minimized", and
  `focus_window` restores it to the front, where `type_text` types into it, while the banner
  shows; with the Mouse switch off, `focus_window` is refused naming it.

<a id="consequences"></a>
## Consequences

### Positive
- An agent can operate any of the user's PCs with no extra software on them, and no network
  port is opened for it.
- An agent on a headless server on the LAN can see and drive a PC, over the same encrypted,
  mutually authenticated link two PCs use, with nothing added on the PC but a switch.
- Another project installs the agent side as one pinned, checksummed binary, without a
  Rust toolchain.
- An agent can paste any text it can write, in any keyboard layout, or an image, and hand
  a file to any PC that allows it.
- Off by default and paired like a PC, so a PC whose user never turns it on is unchanged.
- An agent can find a window by its title and look at just that window, even while other
  windows cover it, and bring it to the front before it clicks or types there, without the
  user arranging the screen for it.

### Negative
- A screenshot handed to an agent may leave the LAN through that agent's own model provider.
  JControl can't prevent that; the pairing prompt and the MCP page say so.
- A network agent's key files are its whole proof. Anyone who reads them on its machine,
  root included, can act as it from anywhere on the LAN until the user removes it. The
  launcher binding has no equivalent across machines.
- Any program running as the same user can start `jcontrol mcp` on a PC. The pairing
  prompt, the per-agent key and the launcher binding stop casual reuse of an approved
  agent, but not a program that runs the approved client itself.
- The QUIC endpoint now accepts a second kind of peer. The ALPN id, the switch check at
  the handshake and a message set limited to agent requests keep it apart from PC
  connections, and each needs tests.
- A new agent-connection family in `jc-proto`: its hello, pairing, challenge and the
  relayed calls, through the `protocol` serial lane ([R-NET-002](../RULES.md#R-NET-002)).
  The new switch and the pinned machine identities go through the `settings-schema` lane.
- The release workflow builds and uploads one more asset with its checksum, a change to a
  maintainer-only path. The headless build must compile with no GUI, tray or keyring
  dependencies, so the `jcontrol` crate splits its desktop parts behind a feature.
- [R-SEC-001](../RULES.md#R-SEC-001) gains its first exception: two keys in `0600` files
  on a machine with no credential store. A disk image or backup of that machine carries
  them. [R-NET-003](../RULES.md#R-NET-003) is amended to say the same of agents: nothing is
  acted on from an agent whose key and machine identity aren't both approved, with a test
  for each.
- The server and the PCs must run the same protocol version before 1.0. A mismatch is
  refused with a message naming both, but the user still updates one side by hand.
- A window's title can name what the user is reading or writing. It goes to the agent's
  model provider like a screenshot, and only where the Screenshots switch already allows
  it.
- Finding the launcher needs OS calls on each platform, including a little more `unsafe` on
  Windows. A local client whose launcher can't be identified is refused, never trusted.
- `screenshot_window` shows an agent what other windows cover: a window the user keeps
  behind others is no longer out of its sight. It is the same window a region `screenshot`
  would show once it is in front, and needs the same Screenshots switch, but the user can't
  hide a window from an agent by covering it.
- `focus_window` changes which window gets the user's own keys until they click elsewhere.
  It takes control like the other acts, so the banner shows and the user's own input ends
  it, but a key the user types just after it lands in the window the agent chose.
- A window id is the PC's own handle. An id another window held may be reused by a new
  window after the first closes, so an agent that keeps an id too long may capture or focus
  a different window; the target only checks that the id names a window the agent could
  list now.
- Two more capture paths per platform, with more `unsafe`: Windows.Graphics.Capture's COM
  interop and Direct3D readback, `PrintWindow`, and Composite on X11, each behind a safe
  function and each needing a hardware run. Windows' foreground lock can still refuse
  `SetForegroundWindow` in cases the workaround doesn't cover; `focus_window` then fails
  rather than flash the taskbar and report success.
- On Windows 10, Windows.Graphics.Capture can't turn off its yellow border, so the user
  sees it flash round the window for the moment of each capture; Windows 11 lets JControl
  leave it off.
- `AgentWindow` gains a field and two actions join `AgentAction`: a `protocol` lane change,
  so a PC on an older release can't talk to one on a newer, as before 1.0 already.
- Screenshots on GNOME Wayland go through the Screenshot or ScreenCast portal, which asks
  the user's permission the first time.
