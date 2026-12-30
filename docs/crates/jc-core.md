<!-- @doc
id = "CRATE-JC-CORE"
title = "Crate jc-core"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-core`

> The pairing store, screen layout, edge crossing, sessions and platform traits.

The package doc for [`crates/jc-core`](../../crates/jc-core/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-core/src/**"]
depends_on = ["ADR-0014", "ADR-0025"]
-->

- **Owns:** the pairing store (PCs and agents), the screen layout, edge crossing, sessions with peers, the agent switches' checks, the agent audit log, and the platform traits `InputCapture`, `InputInject`, `ScreenCapture`, `Clipboard`, `DragDrop` and `Displays`.
- **Never:** calls an OS API.
- **Depends on:** `jc-proto`, `jc-net`, `jc-discovery` and `jc-transfer` ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

`jc_core::msg` re-exports `jc-proto`'s messages, so a platform crate takes the types the traits use from `jc-core` alone.

Changing the settings file's `schema` goes through the `settings-schema` serial lane.

The settings file and the pairing store are in `src/settings/`: `Settings` loads and saves the
TOML file (`settings.toml` in `%APPDATA%\JControl`, `~/Library/Application Support/JControl`
on macOS, or `~/.config/jcontrol`; `src/settings/paths.rs` picks the folder by the OS's
convention, `Folders`, which the audit log's folder follows too), migrating an older `schema` forward and refusing a newer one untouched, and holds
this PC's name, one entry per paired PC and the screen layout, from which unpairing drops
the PC. A paired PC's `swap_command_ctrl` switch is on unless the user turns it off
(`set_command_ctrl_swap`), and is written to the file only when off. `Settings::transfers` (`src/settings/transfers.rs`) holds the landing folder the user
picked, written under `[transfers]` only once they pick one; `checked_landing` refuses a
relative path or one that names a file. The `schema` number is `SETTINGS_SCHEMA` in
`src/settings/schema.rs`, the lane's file. Each pairing's tag secret goes through the
`SecretStore` trait, since the crate never calls an OS API: the binary hands in the store
backed by the OS credential store, and tests use `MemorySecretStore`. Fingerprints and tag
secrets are `jc_proto::Fingerprint` and `jc_proto::TagSecret`; the file keeps a fingerprint
as 64 lowercase hex digits (`settings::fingerprint_hex`) and the credential store files a
secret under `pairing-tag:<hex>`.

The agent settings ([ADR-0025](../adr/0025-agent-window-capture-and-focus.md)) are `Settings::agents`,
in `src/settings/agents.rs`: this PC's `AgentSwitches` (allow agents, screenshots, mouse,
keyboard, clipboard, files, agents on other PCs and agents from other machines on the
network, all off on install, and the whole `[agents]` table left out
of the file while they are) and one `PairedAgent` per agent (its fingerprint, name, the
PC it runs on, and for an agent approved on this PC its `AgentLauncher`: the program that
started it, by name and Authenticode publisher on Windows, or by path; for a network agent
its `AgentMachine` instead: the machine's certificate fingerprint, name and last address),
each fingerprint at most once, and the fingerprints of removed agents (the newest
`MAX_REMOVED_AGENTS`), so a removal outlives a restart. A removed key is never paired again. `AgentSwitches::refusing` names the switch
that refuses an ability, checking allow first, then where the agent runs (`AgentOrigin`:
other PCs for an agent on another PC, the network switch for a network agent, which other
PCs never stands in for), then the ability's own switch. The pairing store reads them with
`agent_settings` and saves them with `pair_agent`, `remove_agent` and `set_agent_switches`
(the MCP page's switches). The audit log is in `src/audit/`: `AuditLog`
appends one tab-separated line per agent request acted on or refused (time, agent, source
PC, action, target, outcome, and for a network agent its machine's name and address in two
trailing fields), and one per connection refused (`connect`, `wrong_launcher`,
`wrong_machine`, or `wrong_version` for a network link whose protocol differs) to `agent-audit.log` in the user's data folder
(`%LOCALAPPDATA%\JControl`, `~/Library/Application Support/JControl` on macOS, or
`~/.local/share/jcontrol`), `0600` on Unix. An entry holds a
screenshot's or pasted image's size, the number of characters typed or put on the
clipboard, a sent file's length, how many windows were listed (`list_windows:<n>`,
ADR-0025), and a window screenshot's size (`screenshot_window:<w>x<h>`, as is
`focus_window`), never pixels, text, a file's name or content, or a window's title, program
or id. `latest` reads
the newest entries for the MCP page, and `prune` deletes those older than 30 days.
`ScreenCapture::windows` lists the windows on screen on the virtual desktop
(`DesktopWindow`), where a platform can (ADR-0025); on Wayland it is `Unsupported`, with
`NO_WINDOW_LIST`. It has no default, so a wrapper that boxes a backend must pass it through. For `list_windows`, behind the screenshots switch and taking no control,
`src/agents/windows.rs` places each on the monitor it overlaps most, cut to it, in that
monitor's pixels, keeps at most `MAX_AGENT_WINDOWS` with titles and program names cut to
`MAX_WINDOW_TEXT_LEN` bytes, and refuses a peer's list over those limits. Each
`DesktopWindow` carries the platform's own `id` (`HWND`, `XID`, `CGWindowID`), passed on as
`AgentWindow::window` (ADR-0025). `ScreenCapture::capture_window` returns one window's own
pixels (`WindowShot`, with its corner on the virtual desktop) and `focus_window` restores and
raises one; both answer `PlatformError::NoSuchWindow` for an id `windows` wouldn't list now
(nor one of those minimized), capture answers `PlatformError::Minimized` for a minimized
one, and neither has a default. `screenshot_window` is behind the screenshots switch and
`windows::locate` places its image on the monitor it overlaps most, its corner in that
monitor's pixels and possibly off it; `focus_window` is an act behind the mouse switch that
takes control like the pointer tools. A `NoSuchWindow` becomes the refusal
`AgentRefusal::NoSuchWindow`; `FakeScreen` answers window captures and records focuses for
tests.

The agent service is `AgentService` in `src/agents/`, which holds the rules and no I/O and
answers with `Output`s (messages for a peer, finished requests for `jcontrol mcp`, control
started and ended for the banner, agents changed). On the PC an agent runs on, `request`
takes a tool call: one for this PC is acted on at once, one for a connected paired PC is sent
as an `AgentRequest` and finishes when its reply arrives (a screenshot gathered from its
chunks), and `list_pcs` answers there. Every request is checked on the PC it acts on, each
time: the agent must be listed as approved on the PC the request came from, then
`AgentSwitches::refusing` decides, and a refusal names the switch. A `MonitorPoint` must lie
on the monitor it names, and these checks run before the agent takes control; text types through a US-layout table of printable ASCII, tabs and
line breaks, and a chord holds at most `MAX_CHORD_KEYS` keys. Each request acted on or
refused is appended to the audit log, and `prune_audit` prunes it from the same owner so no
append is lost to a prune. An agent acting takes control of the PC until `CONTROL_IDLE`
passes with no request; the user's own input (`user_input`, which `Ctrl+Alt+Esc` reaches as
any key) or Stop ends it at once, releasing every key and button it held through `HeldInput`,
and agents are refused with `StoppedByUser` until the user has been idle for `USER_QUIET`.
`approve_here` records an agent approved on this PC, bound to its launcher, and announces it
(without the launcher) to every connected PC,
again on each connect; it refuses a removed key (`ApproveError::Removed`, also readable as
`is_removed`), and `approve_network` does the same for a network agent, pinned to its
machine (`network_agent_seen` keeps its latest address), so `jcontrol mcp` pairs again with a fresh key and no older removal held by a
PC that was away can undo the new approval. A peer's announcement never replaces an agent
hosted here, and is ignored for a removed agent. A removal is saved in the settings and
repeated to every PC that connects; a peer's removal is recorded and passed on only for an
agent paired on the receiver, so it can't loop and a peer can't grow the list. A request a peer hasn't answered within `REPLY_TIMEOUT` fails at the next
`tick`. Agent names and failure reasons from a peer are cut to `MAX_AGENT_NAME_LEN` and
`MAX_REASON_LEN` bytes. The settings reach the service through the `AgentStore` trait, which
`PairingStore` implements (`agent_settings`, `pair_agent` and `remove_agent` save like the
rest, and `landing_folder` names the folder files land in); tests use `MemoryAgentStore`.
Clipboard and files (ADR-0019): `set_clipboard` text is written through the `AgentClipboard`
the app hands the service (`set_clipboard`), and fails without one; an image goes through
`request_image`, written at once here or sent to the peer as a `SetClipboardImage` request
and its chunks, which the target gathers (one image per peer, dropped after
`REPLY_TIMEOUT`) and writes once the last arrives, checking it is a PNG and logging its
size. `send_file` is checked like any request and answered `FileAccepted` with the target's
landing folder; the service moves no file bytes, the app sends the file.

The pairing flow and peer sessions are in `src/pairing/` and `src/session/`.
`PairingStore` holds the settings and the secret store behind one lock, saves on every
change (`set_name` renames this PC, refusing an empty name or one an advertisement can't
carry; `set_landing_folder` keeps the folder received files land in;
`set_command_ctrl_swap` a paired PC's Command and Ctrl switch), and is the transport's `Pins`, so a deleted pairing is refused at once, open
connections included. `Peers` runs on the endpoint: `set_discoverable` opens the
discoverable window and turns pairing requests on, and `tick` shuts it once its time is up
(it also shuts when a PC pairs); `ask_to_pair` connects to a discoverable PC with
`connect_to_pair`, sends this PC's name and fingerprint, and waits; the discoverable PC turns
a request into an `Event::PairRequest` prompt, which the GUI answers with `answer`. At most
`MAX_OPEN_PROMPTS` prompts are open at once, one per asking PC, and a prompt that appeared
while discoverable still pairs if approved after the window shut. `PairingStore::pair` is all
or nothing: a pairing that can't be saved is undone, so the approving PC declines, and an
asking PC that can't save tells the approver to unpair (issue #42). Only a
request counts from an unpinned PC, on a connection it opened, with the fingerprint its
connection proved, while this PC is discoverable; an Approve or Decline counts only on a
connection this PC opened to pair (issue #28). On Approve each side pins the other and both
derive the pairing's tag secret from the TLS session (`tag_secret_of`), so no secret or code
crosses the wire, and the pairing connection becomes the session. `reconnect` reaches a
paired PC at its last address, then at any advertised address whose tag is its, with the
transport checking the pin either way; when two PCs reach each other at once, both keep the
connection opened by the greater fingerprint, and a closed session is always replaced. `unpair` deletes the pairing and sends
`Unpair`, and the other PC deletes it too and refuses this one from then on.
`Event::Connected` names the platform the peer sent behind its hello. Sessions pass
every other message on as `Event::Received`. Network agents (ADR-0025) reach the same
endpoint: `take_agent_links` hands the agent wiring each agent link accepted, or each one
refused for its version (`AgentIncoming`), and `set_agent_pairing` lets an unknown machine
connect to ask to pair and names this PC in the advert while on (`Event::AgentPairing`).
The machine of an agent approved on this PC is the transport's pin for agent links
(`is_agent_machine`) while this PC allows agents and network agents, never another PC's
agents' machines, and
its tag secret (`agent_tag_secret_of`, from the link's keying material with
`AGENT_TAG_CONTEXT`) goes into the advert's tags, kept until no paired agent uses that
machine. The platform traits are in `src/platform/`, and the platform crates implement them:
`InputCapture` reports the local mouse and keyboard (the local mouse's moves as `PointerAt`,
software's as `InjectedAt`), and swallows them and hides the local pointer while the pointer
is on another PC, reporting `CaptureLost` when the system ends the swallowing by itself;
`InputInject` plays a peer's input and keeps the pointer shown while this PC is active with
peers connected, so the pointer is never hidden on the PC it
is on; `Clipboard` reads and writes text and PNG
images, and copied files as local paths (`read_files` and `write_files`, which answer
none and unsupported until a platform implements them), and reports the user's copies,
never its own writes; `DragDrop` names the files being
dragged and ends a drag that crossed; `Displays` reads the monitor list (`jc_proto::msg::Monitors`)
and reports changes. A platform hands events on through a `Sink`, a bounded channel whose
`push` never waits and counts what it drops when full
([R-INPUT-002](../RULES.md#R-INPUT-002)). `HeldInput` wraps an injector and releases every key
and button still held, in reverse order, when control leaves
([R-INPUT-001](../RULES.md#R-INPUT-001)). `platform::fake` holds in-memory fakes of every
trait for tests (`FakeCapture::lose` plays a lost capture), built only for this crate's tests and with the `fakes` feature, which other
crates enable in their `[dev-dependencies]`. `ScreenCapture` takes one still image of one monitor, as a `Screenshot` (its size and PNG bytes, whose `Debug` form shows only the size), each time it is asked and never as a stream; `platform::fake::FakeScreen` is its fake.

The screen layout is in `src/layout/`: `Layout` holds every PC, this one included, as its
monitors (each at its real size in physical pixels, so portrait monitors stand tall, with its
display scale, which the settings file doesn't keep: a loaded monitor is at 100% until its
PC reports it) and one
offset placing its whole desktop, since each OS owns its own monitors' arrangement and a PC
moves only as a unit. A dragged PC snaps to the nearest edge of another PC's monitor, meeting
it along at least one pixel and overlapping no other PC. `edges` lists where monitors of two
PCs meet, with how many pixels cross; `cross` maps a pointer pushing past an edge onto the
other PC's desktop, and returns nothing where the pointer stops or the OS moves it between
its own monitors; `locate` names the monitor under a layout point for the editor's simulated
pointer. Where each PC sits is the user's: `Layout::arranged` builds the layout every PC
builds from the same arrangement (a `Revision` and each PC's place) and the same monitor
lists, in fingerprint order. An arranged PC sits at its place, and snaps from there only when
its monitors now overlap a PC before it or meet none; a PC the arrangement doesn't place, and
every PC before the user's first edit, goes right of the ones before it, snapped.
`Layout::arrangement` gives what to share. The settings file keeps the layout under
`[[layout.pc]]`, with the arrangement's `revision` and `editor` in `[layout]`, in its own
serde shape so a message change never reshapes the file; `PairingStore::set_layout` saves
it.

Edge crossing is in `src/crossing/`: `Crossing` is each PC's state machine, with no I/O
([ADR-0032](../adr/0032-shared-pointer-joining-again.md)). It takes the local mouse and keyboard, a
peer's `Input` messages, sessions opening and closing, and layout changes, and answers with
`Effect`s in order. Every connected PC keeps the same view of which PC is active, the one
the pointer is on, and every other PC's mouse and keyboard drive it. Its `Holder` says where
this PC's own input goes: `Here` (local: this PC is active, or on its own for now) or `Away`
(swallowed and sent to the active PC, an `Up` only for a `Down` that went). The active PC
plays every peer's motion, buttons, wheel and keys, keeping the pointer's position itself
from its own mouse's `PointerAt` and the peers' motion. A peer's motion is in that PC's
pixels, at the pointer speed its user set for its screen. Onto a monitor at a lower display
scale than the peer's primary monitor it is scaled down by the two scales' ratio, the part
of a pixel left over kept for the next motion, so the pointer crosses what is on screen at
the same pace and no pixel is skipped; onto the same or a higher scale it stays a pixel for
a pixel, since scaling up would skip pixels. When the pointer pushes past an edge
where `Layout::cross` (or, for a peer's motion, `Layout::locate`) finds a connected,
unpaused peer's monitor, keys and buttons held here are released first, and that peer is
made active: `Active` goes to every connected PC with a stamp, one more than the highest
count seen, with the maker as the tie-break; a stamp counted more than 2^32 past a PC's own count is ignored, so no peer can run the counts out. A PC takes and passes on only a later stamp
than its own, so every PC ends with the same latest activation; one that gets input while
not active answers once per activation with the one it holds, and a session opening sends
`Current`, which an active or away PC acts on and one on its own only records. A PC whose
input stops going to a PC sends there the `Up` of every `Down` it sent; the active PC
releases what each peer pressed when that peer's session ends, and everything when it stops
being active ([R-INPUT-001](../RULES.md#R-INPUT-001)). `Ctrl+Alt+Esc` (`HOME_KEY`) on any
keyboard makes its PC active. A `CaptureLost` while away, a session with the active PC
ending, a layout without it, or its `Leave` (sent by an active PC that quits or pauses)
leaves this PC on its own, at home where its pointer left. After the first two, which
nobody chose, the first key or button pressed here once the active PC is connected and not
paused makes this PC active, so its devices and the other PCs' don't keep driving different
PCs; moving the mouse alone doesn't. `set_paused` pauses this PC: it
goes on its own as on a quit, every connected peer gets `Paused`, and it crosses nothing
and is made active by nobody until it resumes; an `Active` naming it is answered with
`Paused`. A peer that said it paused is never made active, and input going to it comes
home. Moves software made (`InjectedAt`) never cross, and the echoes of this PC's own moves
are remembered so they never move the pointer back, however far this PC runs ahead of them:
once more moves are waiting for their echo than it remembers, a move it doesn't recognise
is ignored until one it does comes back, or until the pointer leaves this PC, which gives up
every echo still owed. Pointer visibility (`Visibility`) is
each PC's own: hidden and swallowed while away, the OS's own rule while here, but kept shown
on the active PC while a peer is connected; no message hides or shows a pointer. While away at a peer of the other kind, one of the two a Mac
([ADR-0028](../adr/0028-macos-preview-download.md)), keys going to it swap Command (the `Win` key's
scan code) and Ctrl, left with left and right with right, unless that peer's switch is off
(`crossing::swap`; `set_peer_platform`, `set_command_ctrl_swap`). The PC typing swaps, the
PC injecting never does, and agents' keys are never swapped. A held key keeps the swap of
its first `Down` for its auto-repeat and its `Up`.

`session::input` runs it: `InputForwarding` carries out the effects on an `InputCapture` and
an `InputInject` wrapped in `HeldInput`, and keeps the visibility the platform last accepted,
trying a refused call again (swallow before hide going away, show before giving input back
coming home). `spawn` runs one on the tokio runtime: captured events cross from their `Sink`
on a thread of their own, session events come through an `InputHandle` (`event` takes the
relevant `Event`s, a session's platform included, `set_paused` the pause, and
`set_command_ctrl_swap` a peer's switch), and messages go out through an `InputLink`, which `Peers` implements on
each session's control stream. Pointer motion that is already waiting when the task gets to
it, a peer's or this PC's own, is added up and handled as one move, so a PC that fell behind
catches up at once and no movement is lost; only an unbroken run of motion is merged, so a
button or key between two moves stays between them. A merged run that pushes past an edge
with nothing beyond and comes back ends nearer that edge than it would move by move. `benches/latency.rs` (`cargo bench -p jc-core --bench
latency`) measures the latency added from capture to injection over loopback QUIC against
[PRODUCT › Performance bars](../PRODUCT.md#performance). `benches/stream.rs` (`--bench stream`)
sends a steady stream of one-pixel motion at mouse rates through two spawned forwardings,
with a slow injector or a stalling link and the injector's echoes, and fails if the
receiving pointer ends anywhere but where the mouse put it.

File drag between PCs is in `src/drag/`. `FileDrag` follows the crossing step by step and
reads the local drag through `DragDrop`. When a local event takes the pointer away while a
mouse button is held, it asks the platform for the dragged files and, if there are some,
ends the drag on this PC before the crossing's effects run, so the crossing's release of
that button drops nothing at the edge; the files go with the pointer, onto a third PC too.
The release of that button while away answers `Dropped`, and `send_dropped` starts one
transfer per file to the PC the pointer is on, each on a stream of its own through
`OpenTransfer` (a session's `Connection`), with a `TransferControl` for the Transfers page; a
folder is not sent. Escape while away, or the pointer coming home before the release, sends
nothing, so a drag that comes back leaves nothing on the other PC. `InputForwarding::with_drag` runs a
`FileDrag` inside the forwarding: each local event reaches it after the crossing has worked
out its effects and before they run, every other step tells it where the pointer is, and the
files it drops go out on a channel for the app to send. The platform's look runs within the
step, which waits for it, so a reader that blocks is wrapped by the app to keep the runtime's
other tasks going.

The shared clipboard is in `src/clipboard/`: `ClipboardSync` holds its rules and no I/O. A
local copy goes to the active peer, which the app sets as control moves; a copy made with no
active peer waits and goes once one is active, and each peer gets a copy once. A copy over
`MAX_CLIPBOARD_LEN` isn't sent. Incoming chunks are gathered per peer and applied to the
clipboard once whole, only from a PC in the pairing store
([R-NET-003](../RULES.md#R-NET-003)); text must be UTF-8 and an image a PNG. It never echoes:
a peer's copy cancels a waiting local one, and a reported change that is the copy just applied
isn't sent. `write_unshared` writes an agent's `set_clipboard` (ADR-0019) with the same
bookkeeping, so it cancels a waiting local copy and any files a peer copied that are still
landing, and is never sent on. `Outgoing::send` sends a copy's messages one frame at a time on the peer's
session; input waits behind chunks already buffered on that ordered stream, so the wiring
paces a large copy. A chunk over `CLIPBOARD_CHUNK_LEN` drops the copy.

Copied files ([ADR-0028](../adr/0028-macos-preview-download.md)) are read before
text, since a Linux file manager offers their paths as text too. The only I/O the sync
does itself is reading their sizes: folders and unreadable files are left out, and a copy
over `MAX_CLIPBOARD_FILES` files or `MAX_CLIPBOARD_FILES_LEN` bytes isn't sent. The copy
goes as a `ClipboardFiles` list of names and sizes, never paths; `take_files` hands the
app the paths to send on transfer streams after it. The receiver keeps the list
(`expects_file`), the app reports each transfer with `file_landed` or `file_failed`, and
once every file is settled the landed ones go on the clipboard (`write_files`). A newer
copy on either PC drops a list still landing, and `take_dropped_files` hands the app, once,
each file of it still on its way and the PC sending it, so the app cancels those transfers.
