<!-- @doc
id = "CRATE-JC-MCP"
title = "Crate jc-mcp"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-mcp`

> The MCP server: its tools, the user-only local channel and agent pairing requests.

The package doc for [`crates/jc-mcp`](../../crates/jc-mcp/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-mcp/src/**"]
depends_on = ["ADR-0014", "ADR-0025"]
-->

- **Owns:** the MCP server ([ADR-0025](../adr/0025-agent-window-capture-and-focus.md)): its tools, the user-only local channel `jcontrol mcp` connects to, and agent pairing requests.
- **Never:** opens a network listener.
- **Depends on:** `jc-core` and `jc-proto` only; an agent's request for another PC goes through `jc-core`'s session with that peer ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

- **Layout:**
  - `src/server.rs`: the MCP server, on the official Rust SDK (`rmcp`, Apache-2.0). Fourteen
    tools: `list_pcs`, `list_monitors`, `list_windows` (ADR-0025: each window's id, title,
    program, focus, monitor and rectangle in its pixels, as JSON), `screenshot`,
    `screenshot_window` and `focus_window` (ADR-0025: a window by its id from `list_windows`;
    the first returns the window's own PNG and says where its corner lies on which monitor,
    the offset to add for the pointer tools), `mouse_move`, `mouse_click`,
    `mouse_drag`, `scroll`, `key_press`, `type_text`, and (ADR-0019) `set_clipboard` (text, or
    a base64 PNG image) and `send_file` (a full path on the agent's PC). Each but `list_pcs`
    names its PC (by name or id) and becomes one of `jc-proto`'s `AgentAction`s, or for an
    image or a file its own `Call`; pointer tools take
    pixels from the monitor's top-left corner, the pixels `screenshot` returns. A refusal or
    failure is a tool error naming the PC and the switch that refused, so the agent can tell
    its user. `screenshot` may also take a region (`x`, `y`, `width`, `height`, each
    defaulting to the monitor's edge); the target still captures the whole monitor and
    `jcontrol mcp` cuts the region out, so the wire is unchanged, and its result says the
    offset to add to a point in the region for the pointer tools.
  - `src/crop.rs`: a screenshot's region: the monitor's PNG decoded, cut down to the part of
    the region on the monitor (one wholly outside it is an error), and encoded again.
  - `src/keys.rs`: `key_press`'s key names (`ctrl+c`, `alt+f4`, `enter`) and their PC/AT
    scan codes.
  - `src/relay.rs`: the local channel's messages. `ToMain::Hello` names the agent and its
    public key, the process answers `FromMain::Challenge`, `ToMain::Proof` signs it, and
    `FromMain::Status` says where the agent stands (approved, not paired, prompt shown,
    Agent pairing off, declined, or removed: a key the user removed is never approved again, so `jcontrol mcp` deletes it, makes a new key under the same name and asks once more; or refused for its launcher: started by another program than the one it was paired from, or by one that couldn't be identified; or, for a network agent (ADR-0025), refused because this PC doesn't allow agents from other machines on the network, or because it connected from another machine than the one it was paired from). Then each `Call` (`ListPcs`, `Act` with a PC and an
    `AgentAction`, `SetClipboardImage` with the PNG, or `SendFile` with the path) gets one
    `Reply` (`FileSent` saying where a file landed). `LOCAL_VERSION` is 3. For a local agent these never leave the PC; a network agent's
    `jcontrol mcp --remote` sends them over its agent link, so a change to them bumps
    `PROTOCOL_VERSION` too. The process relays an action for a peer as `jc-proto`'s
    `AgentRequest`.
  - `src/agent_key.rs`: the agent's ECDSA P-384 key pair, one per agent name, kept in the
    OS credential store under `mcp-agent:<name>` and made on the first start. Its
    fingerprint is the SHA-256 of its public key.
  - `src/channel/`: the user-only channel: a `0600` Unix socket at
    `$XDG_RUNTIME_DIR/jcontrol-mcp.sock` on Linux, or on macOS at
    `~/Library/Application Support/JControl/jcontrol-mcp.sock`, beside the settings, in a
    folder the listener creates or tightens to `0700` first; its listener also checks each
    caller's user id. On Windows it is
    the named pipe `\\.\pipe\jcontrol-mcp-<user>` with the security descriptor
    `D:P(A;;GA;;;OW)` (its owner only), refusing remote clients; before anything is sent,
    `jcontrol mcp` checks that the pipe's server process (`GetNamedPipeServerProcessId`) runs
    as its own user, by its token's user SID, so a pipe another signed-in user made first gets
    nothing (`ChannelError::NotThisUser`). A JControl running as administrator owns its pipe
    as an administrator, at high integrity, so Windows refuses it to a `jcontrol mcp` at the
    user's normal level with access denied: that reads as `ChannelError::Elevated`, which
    tells the agent to have the user restart JControl normally, rather than as a failed
    channel (to an elevated `jcontrol mcp` it is `NotThisUser`). Frames are a `u32` length and
    a `postcard` body, at most 16 MiB and 64 KiB towards the process, for a clipboard
    image, and 64 MiB back, for a screenshot. `agent.rs` is `jcontrol mcp`'s side; `host.rs` is the process's: it checks
    the proof within 10 seconds, raises the pairing prompt only for an agent that asks to
    pair while Agent pairing is on and whose launcher is known, checks each call against
    `jc-proto`'s limits (an `Act` can't carry an image or a file, which have their own
    calls), and hands an approved agent's calls to an `AgentHost`, which the
    binary's agent wiring implements, checking the launcher too. `serve_network` serves a
    network agent the same way over its agent link's stream, naming its machine
    (`AgentMachine`: fingerprint, name, address and the link's tag secret); such an agent
    has no launcher, and the host checks its machine instead. `launcher/` finds the
    program that started a connection's `jcontrol mcp` (ADR-0019): the peer's process id
    (`SO_PEERCRED`, `LOCAL_PEEREPID` on macOS, or `GetNamedPipeClientProcessId`), a check that the peer runs this
    JControl's own executable, then its parent, passing over shells and `env` (at most four)
    and refusing a parent younger than its child, whose id was reused. Linux reads `/proc`
    and records the executable's name and path; Windows reads the process snapshot and
    records the name and the publisher of a verified Authenticode signature (WinTrust with
    cached revocation data only, so nothing leaves the PC), or the path when it is unsigned.
    macOS reads `libproc` (`proc_pidinfo` for the parent and start time, `proc_pidpath` for
    the executable, compared with symbolic links followed) and records the name and path,
    as Linux does; a parent of `launchd`, which adopts a process whose parent exited, reads
    as none. Any other OS identifies no peer, so every agent is refused.
  - `src/run.rs`: `jcontrol mcp` itself. Once the MCP client has started (its
    `notifications/initialized`, or, for a client on MCP's stateless lifecycle that never
    initializes, such as Claude Code, its first `tools/list` or `tools/call`, which names
    the client in its `_meta`; `server.rs` tells the relay once), it loads or makes
    the key for the agent's name (`--name`, else the name the client gives) and asks to pair
    once, reporting each step for the binary to print, the ask's start included; each tool
    call then opens its own connection, proves the key without asking to pair, and sends one
    call. The only state it keeps is how that ask went: a call refused as not approved adds
    it (not asked yet, still waiting, failed and why, or JControl's answer), so the agent
    can tell its user why no prompt appeared without the MCP client's log. `serve_stdio`
    serves MCP on stdio over any `Relay`; `run` is it with the local channel's relay, and
    `jcontrol mcp --remote` passes its own relay to a PC on the LAN (ADR-0025).
- **Unsafe:** on macOS, only `src/channel/launcher/macos.rs`, which declares it for itself:
  `libproc`'s calls that fill a caller's buffer. On Windows: `src/channel/windows.rs`, which makes the pipe's security
  descriptor from SDDL and passes it to the pipe, and reads the pipe server's process token
  and whether its own token is elevated, and `src/channel/launcher/windows.rs`,
  which reads the pipe client's process, its parent and its signature; the crate root
  declares it for Windows builds only.
- **Not here:** the audit log, which `jc-core` writes as the process acts on each request (M9-1, M9-2).
