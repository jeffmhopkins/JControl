<!-- @doc
id = "CRATE-JCONTROL"
title = "Crate jcontrol"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jcontrol`

> The binary: tray icon, settings window, wiring the crates together.

The package doc for [`crates/jcontrol`](../../crates/jcontrol/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jcontrol/src/**"]
depends_on = ["ADR-0014", "ADR-0030", "ADR-0025"]
-->

- **Owns:** the binary: the tray icon, the settings window, the agent banner, wiring the crates together, the updater, and the `jcontrol mcp` subcommand, with its headless `--remote` build.
- **Never:** holds logic a test needs.
- **Depends on:** every other crate; each platform crate only on its own OS ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/main.rs`, whose `//! Docs:` line names this section.
- **Windows subsystem:** a release build is a GUI-subsystem program
  (`windows_subsystem = "windows"`), so starting it from Explorer, the Start menu, the
  installer or at sign-in opens no console window; a debug build keeps its console, for its
  logs. `jcontrol mcp` started from a terminal with nothing redirected borrows that
  terminal's console (`jc_platform_windows::console`), so `jcontrol mcp --help` and its
  messages still show there. So does `jcontrol --help`, `--version` or an argument it
  doesn't know (`src/cli.rs`), which answer and exit without starting the tray app; the
  tray app itself never borrows it, so closing a terminal it was started from doesn't end
  it. `packaging/windows/build.sh` refuses a console-subsystem `jcontrol.exe`.
- **Windows icon:** `build.rs` builds `packaging/windows/jcontrol.ico` into `jcontrol.exe` as
  its icon group resource, written as a `.res` file the MSVC linker takes, so Explorer, the
  Start menu entry, the taskbar and Settings > Apps show the app icon. The `.ico` holds
  `app_icon` (`src/tray/icon.rs`) in the light accent at the sizes Windows asks for, from 16
  to 256 pixels; a test there fails when the file and the drawing differ and says how to
  rewrite it.
- **Layout:**
  - `src/ui/theme/`: direction C, "Friendly", the look every page shares: the light and
    dark palettes, Figtree and Geist Mono, the rail's line icons, the widgets pages build
    from (cards, rows, pill buttons, switches, PC avatars, fingerprints), and the per-PC
    colours. The Appearance setting (System, Light, Dark) picks the theme; System follows
    the OS.
  - `src/ui/shell/`: the settings window: the icon rail (Pairing, This PC, Layout,
    Transfers, MCP, About; once a PC is paired, Layout, Pairing, This PC, then the rest;
    on a Mac, Permissions above About), the page beside it, and the rule that it opens on
    Pairing once a PC is paired, otherwise on This PC. On a Mac the shell reads the
    permissions on the frames it draws, at most once a second and Local Network's probe every
    ten seconds, ticking the window once a second only while Permissions is on screen (not hidden to the tray or minimized)
    (`permissions::poll`); while Input
    Monitoring or Accessibility is missing the window opens on Permissions instead, the
    first reading that finds one missing brings it there, and the rail's Permissions item
    carries a red dot. The close button hides the window to the tray. On a Wayland session,
    where winit can't hide, raise or unminimize a window, `wayland.rs` runs the shell
    instead: closing drops the window, the shell runs on without one, and the tray or a
    pairing request opens a new one (also when the open one isn't in front); it quits if the
    compositor goes away while no window is open. It talks to the core only through the channels in
    `link.rs`: the core sends `ShellUpdate`s and the window answers with `ShellCommand`s,
    which pages queue on the state's outbox for the shell to send. A page not built yet
    shows a placeholder from the shell. While sharing is paused, every page opens with the
    "Sharing is paused" card (`paused.rs`, the palette's amber `warn` tokens), whose Resume
    sends `SetPaused(false)` as the tray's Resume does. On Windows a `jc-other-apps` thread
    reads the process list every 5 seconds and sends `ShellUpdate::OtherSharingApp` when
    another mouse-sharing app (Mouse Without Borders) starts or stops; while one runs, every
    page opens with a card naming it (`conflict.rs`, same `warn` tokens, no button). On a Wayland
    session, once the core reports the portal prompts, the first-start page takes the
    whole window, without the rail, while a prompt is not yet allowed; "Set up later"
    leaves a banner on This PC that reopens it.
  - `src/ui/pages/`: one module per page; `pages/mod.rs` sends each page to its module.
    `onboarding.rs` is the first-start page on a Wayland desktop, explaining GNOME's two
    portal prompts (input capture, then remote desktop) before the user asks for each.
    `this_pc.rs` holds the name, fingerprint, Appearance, the Start at sign-in switch, on
    Windows the secure-desktop helper's switch (`src/secure.rs`), and the Version row: Check for updates, then Update to <version> with What's new, then the
    download's bar, or why it failed with Try again (`src/update/`). `about.rs` is About:
    the JControl mark and name, the same Version row on the same state, and rows that open
    the repo and its releases page on GitHub in the browser, and the licence.
    `paired.rs` shows every pairing expanded, with its status, address and fingerprint,
    "Arrange in layout", and Remove behind a confirm, then the paired agents, once one is
    paired, as the MCP page lists them (`mcp::show_agent_list`, sharing that page's state and
    Remove confirm), then Nearby PCs: the Discoverable
    switch with its countdown, the discoverable PCs nearby with Connect, and the wait for the
    other PC's answer. Pairing stays open when its last pairing is removed, for those
    nearby PCs, and the tray's Make discoverable and the first-start page's Pair a PC open
    it. Once a paired PC has connected, its status line names its OS, and on a pairing of a
    Mac with a PC that isn't one its card has the "Swap Command and Ctrl" switch
    (`ShellUpdate::Keys`, `ShellCommand::SetCommandCtrlSwap`; [GUI decisions](../design/gui-decisions.md#later),
    decision 20).
    `permissions.rs` is the Mac's Permissions page (M10-13, [GUI decisions](../design/gui-decisions.md#later),
    decision 20): Input Monitoring and Accessibility, which sharing needs, then Screen
    Recording and Local Network, each with its state and "Open System Settings", and an
    amber note while a needed one is missing. It keeps the states in the window's memory;
    a press queues the pane for the shell to open through `jc-platform-macos`.
  - `src/ui/pages/layout/`: the Layout page: every monitor drawn to scale in its PC's
    colour, a drag that moves a whole PC and snaps on drop through `jc_core::layout`, the
    crossing edges drawn bold and listed with their pixels, and the simulated pointer. Each
    paired agent (`mcp::paired_agents`) is a badge in its PC's colour under the monitors of
    the PC it runs on, the badges sharing that PC's width inside the drawing, a name that
    doesn't fit ending in "…" with the full name on hover; an agent whose machine isn't in the layout, such as a network agent,
    is named on a line under the drawing. It
    keeps its state in the window's memory: the shell hands it the core's
    `ShellUpdate::Layout` with `set`, and sends a layout the user changed, from
    `take_edited`, back as `ShellCommand::Layout`. Until a monitor is known it shows the
    shell's placeholder.
  - `src/ui/pages/transfers.rs`: the Transfers page: the landing folder, and every
    transfer with its PC's colour, a progress bar with speed and time left while it runs,
    and Cancel (Show in folder once done, Retry for a cancelled or failed send). Transfers
    are seamless, so this page and the tray ring are the only places one shows. Like the
    Layout page it keeps its state in the window's memory: the core hands it the folder and
    the transfers with `set` and takes the presses with `take_actions`. Until the folder is
    known it shows the shell's placeholder. The shell turns a Change folder press into the
    OS's folder picker parented to the window (`FolderPick::over`), so on Windows it can't
    open behind it, and sends that to the core.
  - `src/ui/pages/mcp.rs`: the MCP page (ADR-0019): "Allow agents to control this PC",
    then, dimmed until it is on, the screenshot, mouse, keyboard, "Paste text", "Receive
    files" (ADR-0019) switches, then the "Where agents may connect from" card with "Agents on
    my other PCs" and "Agents from other machines on my network" (ADR-0025), the paired
    agents (a network agent "on <machine> · <address>") with Remove behind a confirm, the Agent pairing switch
    with its two-minute countdown (off once an agent pairs), and the latest log entries.
    The paired agents' line says approval keeps out other people and other PCs, not
    programs already running as the user, who can start `jcontrol mcp` as an approved
    agent.
    The screenshot switch and the agent pairing prompt both say a screenshot may leave the
    LAN through the agent's AI provider. The same module draws that prompt over the window:
    the agent's name, the PC it runs on, the program that started it (for a network agent,
    its machine and address and "Another machine on your network, not one of your PCs"), the abilities this PC allows, and its fingerprint
    with Approve or Decline, then its result. Like the Transfers page it keeps its state in
    the window's memory (`apply` and `take_actions`) and shows the shell's placeholder until
    the core sends the switches. The core names each agent's PC by fingerprint, and the
    shell gives it that PC's colour (`ShellState::colour_mcp`) before handing the update
    on; an agent asking to pair brings the window up from the tray, as a PC asking does.
  - `src/ui/banner/`: while an agent acts on this PC, an accent border round every monitor,
    drawn as four thin always-on-top strips per monitor that let clicks through, and a
    banner at the top of the first naming the agent, with `Ctrl+Alt+Esc` and Stop. The
    banner only reports Stop (`ShellCommand::StopAgent`); the core ends the agent's control.
    The core reports the monitors in physical pixels (`Controlling`), each with its DPI on
    Windows (`jc_platform_windows::monitor_dpi`), and the shell turns each into points at
    that monitor's own scale, since each overlay window is placed at the scale of the
    monitor it sits on; where a monitor's DPI isn't known (Linux), the main window's scale
    stands in. On a Wayland session (`overlays_placed`), where an
    app can't place its windows or keep them on top, there is no border and the banner is a
    small ordinary window round the same pill, placed by the desktop, as the maintainer
    chose. While an agent is in control the shell asks eframe
    to run its ui even while the window is hidden, so the banner shows from the tray too;
    on Wayland, with the settings window closed, the banner is a window of its own.
  - `src/ui/prompt/`: the approve prompt over the window, "<name> wants to connect" with
    the asking PC's fingerprint and Approve or Decline, then its result. Only a button
    answers it. A request brings the window up from the tray.
  - `src/secure.rs`: the Windows secure-desktop helper (ADR-0030), from the app's side. It
    answers the command lines `secure-service` (the service), `secure-helper` (the helper the
    service starts) and `secure install` / `secure remove` (run elevated), before the tray
    app starts, with exit code 0 or the failed step's OS error code. This PC's row
    **Control the lock screen and admin prompts** (option A of the maintainer's mockups) shows
    whether the service is installed; switching it on first shows the warning in an amber
    box with **Turn on** and **Cancel**, and **Turn on** runs `jcontrol secure install`
    through Windows' admin prompt on a thread of its own (`install::run_elevated`), with a
    spinner meanwhile; switching it off runs `secure remove` the same way. No at the prompt
    changes nothing. A helper that answers at another version shows **Update helper**.
    `platform.rs` builds paired PCs' injector with `WindowsInject::for_peers()`, which may
    use the helper, and agents' with `WindowsInject::new()`, which never does.
  - `src/update/`: one-click updates from this repo's GitHub Releases (ADR-0030), only when
    the user presses This PC's Version row or the tray's update line ("Check for updates…",
    then "Update to <version>"). `Updater` runs one check or update at a time on a thread of
    its own and the shell copies its status into `ShellState::update` every frame. A check
    asks `api.github.com` for the releases of the compiled-in repo and `pick`s the highest
    published version above the running one that has this platform's file
    (`JControl-<x.y.z>-setup.exe`, `jcontrol_<x.y.z>-1_amd64.deb`) with a `sha256:` digest
    and a download URL under the repo's `releases/download/`, passing over a newer release
    without one. What's new opens the release page only under the repo's `releases/`.
    `open_page` opens What's new and About's links with the OS's own opener (`explorer`,
    `xdg-open`), only for a page under the repo, since eframe is built without its `links`
    feature and `Context::open_url` would do nothing.
    `fetch.rs` speaks HTTPS only,
    on rustls with aws-lc-rs and the OS's root certificates (`rustls-native-certs`),
    follows redirects by hand only to GitHub's file stores, and saves to
    `%LOCALAPPDATA%\JControl\updates` or `$XDG_CACHE_HOME/jcontrol/updates` (emptied first),
    refusing and deleting a file whose size or SHA-256 differs. `install.rs` runs the
    Windows setup with `/S`, which replaces and restarts JControl with no prompt, always at
    the user's normal level (`jc-platform-windows`' `spawn_as_user`), so a JControl running
    as administrator doesn't come back elevated, where `jcontrol mcp` can't reach it; or on
    Ubuntu, only for `/usr/bin/jcontrol`, `pkexec apt-get install --no-remove` (which
    refuses to remove another package) and a restart two seconds after this process quits;
    the shell then quits.
    On macOS (ADR-0030) the file is `JControl-<x.y.z>-macos-arm64.zip`, saved to
    `~/Library/Caches/JControl/updates`, and `install.rs` swaps the bundle only for a
    JControl running from `<X>.app/Contents/MacOS/`: it unzips with `ditto` into
    `.JControl-update-<pid>` beside the app, requires the new `JControl.app` to pass
    `codesign --verify --deep --strict` against the running app's own designated
    requirement, renames the running app aside and the new one into its place (putting the
    old one back if that fails), deletes the folder, and starts the new app with `open` once
    this process has gone. Any failure, an unwritable folder included, leaves the running
    app as it was.
    It first removes any `.JControl-update-*` folder an earlier, interrupted update left
    there, and an app macOS runs translocated (never moved out of its download folder) is
    told to move to Applications first.
  - `src/wire/`: the core thread, one module per wiring row. `pairing.rs` loads the settings
    (named after the PC on first run), the identity and the credential store (an identity
    just replaced, which changed this PC's id, removes every pairing, since no peer accepts
    it any more), binds the
    endpoint, runs `jc-core`'s `Peers`, advertises and browses with `jc-discovery`, and
    reconnects to paired PCs; it turns the window's commands into `Peers` calls and its
    events into updates. Connect uses only a local IPv4 address the PC was heard on
    (R-NET-001). A failed Connect says whether the other PC never answered, which points at
    its firewall, or answered and refused, as one no longer discoverable does. On Windows and macOS the pairings' tag secrets go to Credential Manager or the
    login Keychain through `keyring-core` (`wire::pairing::os_keyring`, which `jcontrol mcp`
    shares), as `jc-net` keeps the identity. The identity is read before the runtime
    starts, and every credential store call runs on a thread of its own with no tokio
    runtime current, since zbus would otherwise build the Secret Service connection on the
    runtime whose thread is blocked in the call; the runtime has two workers, so sessions
    keep running while the core waits on the store. It starts `input.rs`, `clipboard.rs`,
    `transfer.rs` and `agents.rs` beside `Peers`, passes them every session event, and stops
    them before closing the sessions. The tray's Pause sharing (`ShellCommand::SetPaused`)
    pauses input and the clipboard and is answered with `ShellUpdate::Paused`: the input
    wiring pauses `jc-core`'s crossing, which brings any pointer home, crosses nothing out
    at an edge and tells every peer, so no peer crosses in; the clipboard stops its sends
    and drops what peers send. Pairing, discovery and transfers carry on.
    It keeps the platform each paired PC said it runs as it connected, and sends it with
    each pairing's Command and Ctrl switch as `ShellUpdate::Keys` beside every
    `ShellUpdate::Pairings`; `ShellCommand::SetCommandCtrlSwap` saves the switch
    (`PairingStore::set_command_ctrl_swap`) and hands it to the input forwarding at once.
    `input.rs` runs `jc-core`'s input forwarding on the OS backend, and keeps the monitor
    lists: this PC's goes to each peer when its session opens and to every connected peer
    when the display settings change; a peer's list is checked (at most 16 monitors, each
    with a usable size and position, names cut to 64 bytes) before it enters the layout. A
    deleted pairing takes its PC out; a closed session keeps its monitors. As the
    forwarding starts it gets each paired PC's Command and Ctrl switch from the settings, so
    a PC whose switch is off gets keys as typed from the first one. Its monitor task
    keeps `layout.rs`'s `LayoutBook`: the lists, the arrangement and the layout built from
    them. A drop on the Layout page numbers a new revision and goes to every connected
    peer; a peer's arrangement is taken only when its revision is newer, then passed on to
    the other peers, and each PC sends its own when a session opens, so PCs edited apart
    agree once they meet. Places of PCs that aren't paired are ignored, and so is a revision
    numbered past 2^48, so a peer can't push the number where later edits can't beat it. Each new layout goes
    to the forwarding, the platform backend (GNOME's capture moves its barriers with it), the settings file (with the peers' monitors, so an offline PC is
    still drawn) and the page. Until the user first moves a PC, and for a PC the
    arrangement doesn't place yet, PCs go left to right by fingerprint. If no backend is
    wired for the desktop, or capture can't start, input sharing is off, and with it the
    Layout page, and pairing still runs.
    `clipboard.rs` runs `jc-core`'s clipboard sync on the OS clipboard, on a thread of its
    own since an image's conversion can take a while. A copy goes to the active PC while
    this PC's input drives it, or, while this PC is active, to the PC that made it so: it
    follows the latest `Active`, and `Leave`, both ways, watching the ones the input wiring
    sends through the link it hands `input.rs`. A copy made before crossing goes once the
    pointer crosses. Each copy is sent from a task per
    peer one frame every 8 ms (about 8 MiB/s), so input on the same control stream waits
    behind at most one 64 KiB chunk; a newer copy replaces one still being sent. Without a
    clipboard backend, clipboard sharing is off and the rest runs. `for_agents` hands the
    agent wiring a writer for `set_clipboard`, which writes on the sync thread through
    `ClipboardSync::write_unshared`, so it is never shared on. `connect_files` joins it to
    `transfer.rs` for copied files ([ADR-0028](../adr/0028-macos-preview-download.md)):
    once a copy's list has gone out, its paced task hands the files to the transfer wiring,
    and each file a peer sent is reported back once it has landed or failed, so the landed
    files of a peer's copy go on the clipboard once all are settled. A newer local copy
    cancels this PC's copied files still being sent, to every peer, and any newer copy on
    this PC, local or a peer's, cancels the files of a peer's copy still arriving (#149),
    through `cancel_incoming`. Pausing cancels the
    copied files still being sent and keeps landed ones off the clipboard.
    `transfer.rs` sends and receives files. The forwarding hands it the files a drag
    dropped on a peer, and it sends each on its own stream of that peer's session; while a
    session is open it accepts the peer's transfer streams and lands each file, with no
    prompt, in the landing folder: the one saved in the settings, or else
    `Downloads/JControl`. Every transfer is one row on the Transfers page,
    sent as a whole list when one starts or ends and every 250 ms while any runs; Cancel
    stops it on both PCs, Retry sends a cancelled or failed file again, Show in folder opens
    its folder (on Windows with the file selected), and Change folder opens the OS's own
    folder picker (`rfd`: the common item dialog on Windows, the desktop portal's
    FileChooser on Linux) that the shell made in front of the window (or, without one, its
    own), on a thread of its own, so quitting never waits for the dialog; it saves the
    folder picked and lands every transfer that starts after it there. `for_agents` hands
    the agent wiring a sender for `send_file`: a file for a peer goes as a dropped file does,
    one row on the page, and one for this PC is copied into the landing folder; the agent
    hears once it has arrived, or why not. `for_clipboard` hands the clipboard wiring a
    sender for a copy's files, each one row as a dropped file is; a newer copy to the same
    peer cancels the rows of the one before still running, and `cancel_all` cancels them all;
    `cancel_incoming` cancels the received rows that match a dropped copy's files by sender,
    offered name and length, one row each, oldest first. From then on it hears of every received file (sender, offered name, length, where it
    landed or `None`). On
    Windows the drag reader's look, which can take 150 ms, runs with `block_in_place`, so
    the sessions move to the runtime's other worker while the forwarding waits, and so
    does X11's, which can take as long; macOS's reads the drag pasteboard (M10-11); on
    GNOME Wayland a drag can't be read (M5-4), so it crosses as a plain pointer.
    `linux.rs` wires GNOME Wayland. Input capture is the InputCapture portal; injection
    and the clipboard share one RemoteDesktop session. On a first run neither starts until
    the user presses the first-start page's button for it (`ShellCommand::AskPortal`); once
    the RemoteDesktop restore token is in the credential store, both start with the core
    and the page hears only how they ended (`ShellUpdate::Portals`). The backends the core
    gets at start pass calls on once their portal runs; until then injection and clipboard
    writes answer `NotRunning` and capture reports nothing. `ashpd`'s one session-bus
    connection is opened with no tokio runtime current, so zbus drives it for the life of
    the process. On each new layout the input wiring hands it the crossing edges, and the
    capture puts barriers only there; an unchanged list isn't sent again, and while the
    pointer is away the move waits until it comes home, since moving barriers ends a
    capture (issue #61). A drag whose release a capture swallowed is cancelled with an
    Escape tapped through the injector on a thread of its own (M5-8). Absolute moves use
    GNOME's stage factor, read when injection starts and at each monitor read. On KDE
    Plasma (`XDG_CURRENT_DESKTOP` names KDE) the same wiring runs, but the monitors and that
    factor come from `jc-platform-linux`'s `PlasmaDisplays`, KWin's Wayland outputs (each
    monitor read asks the monitor list's own instance for the factor), and the
    capture plans barriers by KWin's whole-edge rule; every other desktop keeps GNOME's path.
    `x11.rs` wires an X11 session: XInput2 capture and XTest injection over two
    connections from `jc-platform-linux`'s `X11Input`, RandR monitors and the `CLIPBOARD`
    selection, each on its own connection to `$DISPLAY`, and the drag reader
    (`X11DragDrop`, an XDND drop window) for `transfer.rs`. Nothing prompts, so all start with
    the core; the capture sees every edge itself, so a new layout needs nothing, and the
    pointer's visibility goes through one X client, which the X server undoes when
    JControl exits.
    `agents.rs` runs agent control (ADR-0019): `jc-core`'s agent service on a thread of its
    own, with this OS's injector, screen capture and monitor list from `platform::agents`
    (on Windows `jc-platform-windows`' injector and GDI screenshots; on GNOME Wayland the
    RemoteDesktop session input sharing uses and the Screenshot portal, with GNOME's idle time,
    or on KDE Plasma KWin's monitors and idle notifications; on X11 an XTest injector,
    `GetImage` screenshots and RandR monitors of its own; without a desktop session none, so
    the PC can host an agent and relay its calls but refuses to act on itself, naming why). It listens on
    `jc-mcp`'s local channel, which only the signed-in user can open: the OS user account is
    the trust boundary, so any program the user runs can reach it, and an agent acts only
    once this PC's user paired its key and only as far as the target PC's own switches
    allow. Each `jcontrol mcp` is served by `jc-mcp`'s `serve`, which checks the agent's key;
    an ask to pair raises the agent prompt while the MCP page's Agent pairing is on (two
    minutes, ended by one approval, which declines any other open ask). Before serving a
    connection it finds the program that started that `jcontrol mcp`
    (`jc_mcp::channel::launcher`, off the runtime since it blocks): the prompt shows it as
    "Started by …", approving binds the agent to it, and a later connection from that agent
    whose launcher differs or can't be found is refused and logged as a refused connection.
    A connection refused because its launcher couldn't be found, or one that ended in an
    error, is also noted with its reason and time in `agent-connections.log` beside the
    audit log (started over at 256 KiB), since the Windows window has no stderr.
    An agent paired here before launchers were recorded counts as not paired, so it pairs
    again. Network agents (ADR-0025) come over `Peers::take_agent_links` instead and are
    served by `serve_network`: they need "Agents from other machines on my network" (else
    `NetworkOff`, and turning it off closes every open link), must connect from the machine
    they were approved from (else refused and logged as `wrong_machine`), and are named
    "<agent> on <machine>" on the banner. When a serve ends, the link stays open up to 2
    seconds for the agent to acknowledge the last frame (`serve_link`), so a refused agent
    reads why (`Removed`, `PairingOff`, `NetworkOff`…) rather than a broken link. Approving one keeps the link's tag secret for the
    advert, and Agent pairing lets unknown machines in only while that switch is on. A tool call names
    its PC by name or by the id `list_pcs` gives; `list_pcs` lists this PC, the connected
    paired PCs, and the others as offline. Calls for this PC are acted on at once; others go
    over that PC's session, every peer message from one sending task so a screenshot's
    chunks stay in order. The page's switches are saved through the pairing store, its list
    shows when each agent last acted here (from the audit log), and its log shows the
    latest entries (a window list as "Listed <n> windows on <PC>", a window's screenshot as
    "Screenshot of a window on <PC>" and a focus as "Brought a window to the front on <PC>",
    never their titles) in the PC's time zone (`jiff`), re-read at most once a second; entries
    past the log's retention are pruned hourly. While an agent is in control the window
    shows the banner and border and the Windows tray the dot. The capture's relay passes
    each local event to `agents::user_input`, which never waits (R-INPUT-002): a key, a
    button, the wheel or a swallowed motion ends the agent's control at once, as does a
    pointer position, unless it matches (within 2 pixels, for up to a second) a position
    the agent's own injector just moved the pointer to, since Windows reports where an
    injected move left the pointer. A paired PC's user's input
    arriving here ends it too. On Wayland the capture reports nothing while the pointer
    is here, so the desktop's idle time stands in for it: input more than the clock's echo
    (40 ms on GNOME, 90 ms on KDE Plasma)
    after the agent's own last injected input (the injector stamps each) is the user's.
    Idle time knows only the latest input, so before each press or move the agent's injector
    waits out that echo, reads the clock, and refuses to go on when the user came in between
    (releases never wait); the user is hidden for at most one echo however fast the agent
    acts, and typing runs at about 20 keys a second on GNOME. Between calls a watcher thread reads the
    clock every 100 ms while an agent is in control. Either way the user's input ends the
    control, and so does a read that fails. Quitting ends any agent's control first, releasing what it
    holds (R-INPUT-001). `pairing.rs` hands it the clipboard wiring's writer and the
    transfer wiring's sender (ADR-0019): `set_clipboard`'s image goes through
    `request_image`, and `send_file` reads the file's length here, asks the target, and once
    it accepts hands the path to the transfer wiring, answering the agent on a thread of its
    own when the file has arrived: its full path for this PC, else the target's folder.
  - `src/platform.rs`: which backend of `jc-core`'s platform traits this build hands the
    core, each boxed so the wiring takes one type: `jc-platform-windows` on Windows (input,
    monitors and the clipboard); on Linux, GNOME Wayland's through `wire/linux.rs`, picked
    at start from `XDG_SESSION_TYPE` (or `WAYLAND_DISPLAY`); on X11, through `wire/x11.rs`,
    when `XDG_SESSION_TYPE` is `x11` or, failing Wayland, `DISPLAY` is set (`startx` leaves
    the type `tty`). Wayland is decided only by `wire/linux.rs`, so the first-start page and
    the backends always agree. With neither, input and clipboard sharing are off and pairing
    still runs. `agents` picks what agents act through the same way, with
    `wire/linux.rs`'s `agents` on Wayland (GNOME or KDE Plasma) and `wire/x11.rs`'s on X11.
    On macOS it is `jc-platform-macos` for input (the event tap, posted events and the
    display list), the general pasteboard and agents (posted events and ScreenCaptureKit),
    each asking macOS for its own permission when used. `event_loop_builder` starts the
    window's event loop on macOS as an accessory app (winit's activation policy), so
    JControl has no Dock icon or app menu and lives in the menu bar, whether or not it runs
    from the app bundle whose `LSUIElement` says the same.
  - `src/autostart/`: Start at sign-in, per user and with no admin rights: the value
    `JControl` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` on Windows,
    through `windows-registry`, and `jcontrol.desktop` in the XDG autostart folder on Linux.
    The entry is the setting, and runs the program with `--autostart`, so the shell starts
    the window hidden in the tray, showing it only when no tray icon came up. It is on by default:
    `main.rs` applies the default once at start, and a marker file in the config folder keeps
    a later run from turning it back on after the user turned it off. Each later start that
    finds the entry on but running another path rewrites it to run this program, so moving
    or installing JControl doesn't leave it pointing at the old copy. A build under a Cargo
    target folder (a `target` folder beside a `Cargo.toml`, or any folder with Cargo's
    `CACHEDIR.TAG`) never writes the entry or the marker, and the switch refuses to turn it
    on there. Off on Linux keeps the file with `Hidden=true`, so it also hides a system-wide
    autostart file of the same name; on, when a system-wide entry in `XDG_CONFIG_DIRS`
    already runs this program, is no user file at all, so the package's entry isn't masked.
    On Windows a Task Manager "Disabled" reads as off, and turning the switch on clears it.
    On macOS the entry is a LaunchAgent, `~/Library/LaunchAgents/io.github.jeffmhopkins.jcontrol.plist`,
    written from the `packaging/macos/` template with this program's path (XML-escaped) and
    `--autostart`; off removes the file, so no stale LaunchAgent stays. launchd loads it at
    the next sign-in; it isn't loaded when written, since its `RunAtLoad` would start a second
    JControl beside the running one. The file handling (`src/autostart/macos.rs`) builds and
    is tested on every OS.
  - `src/tray/`: the tray icon. A left click opens the window and a right click shows the
    menu, built from one OS-neutral model. Windows and macOS use `tray-icon` (on a Mac an
    `NSStatusItem` in the menu bar, drawn as on Windows); Linux uses `src/linux/`. Where there is no tray area, closing the window quits. While a transfer
    runs, `progress.rs` draws the mark inside a progress ring over all running transfers'
    bytes; the Transfers page publishes it and each backend redraws the icon when the ring
    moves a step. While an agent is in control, `agent.rs` adds an accent dot at
    the icon's top right, cut out of the mark by a clear ring: the agent wiring publishes
    it and both trays redraw with it; the Linux tray draws it in the dark theme's accent,
    as on its ring. While an agent is in control the Linux menu starts with "Stop agent"
    (`TrayAction::StopAgent`, which the shell sends as `ShellCommand::StopAgent`), since a
    Wayland desktop can't keep the banner on top. When a copy of files is too large to share
    (`SyncError::FilesTooLarge`), the clipboard wiring tells the shell
    (`ShellUpdate::FilesTooLarge`, through `on_files_too_large`), and both menus show a
    greyed line under the status, "Copied files over 2 GiB weren't sent. Drag them
    instead.", which the tooltip repeats, until the next copy (#148, [GUI decisions](../design/gui-decisions.md#later),
    decision 13).
  - `src/linux/`: Linux desktop integration. The tray is a StatusNotifierItem with a
    dbusmenu menu, served over `zbus` 6 by this crate, because `tray-icon`'s Linux backend
    pulls in `ksni` (Unlicense) and `zbus` 5, which `cargo deny` refuses. GNOME shows it
    through the AppIndicator extension, which Ubuntu ships on. `secrets.rs` is the Secret
    Service store behind `jc-core`'s `SecretStore`, on `secret-service` 6 as in `jc-net`
    (issue #24); the pairing wiring hands it to the pairing store.
  - `src/mcp_cmd.rs`: `jcontrol mcp [--name <agent name>]`, the MCP server an agent's MCP
    client starts ([ADR-0025](../adr/0025-agent-window-capture-and-focus.md)). `main.rs` runs it
    before anything else, with no window, tray or autostart. It runs `jc-mcp`'s server on
    stdio with the OS credential store for the agent's key (the Secret Service store behind
    `OffRuntime` on Linux, Credential Manager on Windows, the login Keychain on macOS), and writes to stderr only, since
    stdout carries MCP: whether the agent is paired, and on the first start its short
    fingerprint and colour squares' names, to compare with the pairing prompt. On Windows
    an MCP client's pipes are kept; with none, it writes to the console of the terminal
    that started it. It also reads `--remote <pc>` and `--remote --list`, which it hands to
    `src/remote/`.
  - `src/remote/`: `jcontrol mcp --remote`, an agent on another machine on the LAN
    ([ADR-0025](../adr/0025-agent-window-capture-and-focus.md)), Unix only. `keys.rs` keeps the machine
    identity (`machine.key`, `jc-net`'s `KeyStore`) and each agent's key (one file per agent
    name, `jc-core`'s `SecretStore`, so `jc_mcp::agent_key` makes and loads it as on a PC) in
    `$JCONTROL_KEY_DIR`, or `$XDG_CONFIG_HOME/jcontrol/` (`~/.config/jcontrol/`). It makes
    the folder `0700` and each file `0600`, written to a temporary file and renamed, and
    refuses to start while the folder or any `*.key` file in it is open to another user or
    is a link, naming it and the mode it needs ([R-SEC-001](../RULES.md#R-SEC-001)'s one
    exception). `pins.rs` is the paired PC's record in that folder, a `*.key` file too since
    it holds the pairing-tag secret (the maintainer's decision on #193): its name,
    fingerprint, tag secret and last address. `relay.rs` is the `jc_mcp` `Relay` served on stdio
    (`jc_mcp::run::serve_stdio`): like the local relay it asks to pair once the MCP client
    starts, then opens one link per call. Each link is a `jc-net` `AgentEndpoint` connection
    authenticated by the machine identity, accepting only the pinned PC fingerprint (at a
    first pairing, the one the named PC advertises), over which `jc-mcp`'s
    `AgentConnection` proves the agent key. It tries the address that worked last, then
    listens for the PC's tags. On the link where the user approves it, it derives the tag
    secret from that link (`TAG_SECRET_LABEL`, `AGENT_TAG_CONTEXT`) and pins the PC; a
    `Removed` answer forgets the pin and asks again with a new key. A protocol mismatch is
    reported with `LinkMismatch`'s text, naming both sides' releases and protocols and which
    to update. A paired PC that answers and refuses this machine at the handshake (its
    network agents switch or Allow off, or the agent removed) is said so, with no retry. Its
    log lines name the agent's and the PC's short fingerprints and squares; the machine name
    in its hello is the hostname without control characters. `find.rs` listens for `_jcontrol._udp` adverts with `jc-discovery`: `--list`
    prints each discoverable PC's name, short fingerprint, colour squares and addresses; a
    first pairing finds the PC by its name, and a paired PC by its hourly tags.
  - **The `desktop` feature**, on by default, is everything but `src/cli.rs`,
    `src/mcp_cmd.rs`'s argument reading and `src/remote/`: the tray, the settings window, the
    wiring, the updater, the local `jcontrol mcp`, and the OS credential stores (it turns on
    `jc-net`'s `os-store`). `cargo build -p jcontrol --no-default-features` is the headless
    build: no display, tray or keyring libraries, so it links statically for
    `x86_64-unknown-linux-musl`. Run with no arguments it prints its usage and exits 2, and
    `jcontrol mcp` without `--remote` says it only relays to a PC on the network.
  - `assets/fonts/`: Figtree and Geist Mono, OFL-1.1, each with its licence.

<a id="package"></a>
## Ubuntu package
<!-- @section
covers = ["packaging/linux/**"]
depends_on = ["ADR-0029", "ADR-0016"]
-->

The `.deb` is built with [`cargo-deb`](https://github.com/kornelski/cargo-deb):
`packaging/linux/build.sh` on Ubuntu runs `cargo deb -p jcontrol --locked`, from
`[package.metadata.deb]` in the crate's `Cargo.toml`, once `packaging/notices/check.sh` has
passed (below). It is unsigned and goes out only as a GitHub Releases asset
([ADR-0029](../adr/0029-mac-release-file-preview.md)). `packaging/linux/` holds what it
installs besides the binary:

- `jcontrol.desktop` → `/usr/share/applications/`: the launcher entry. Its name matches the
  window's Wayland app id, `jcontrol`, so the dock shows the right icon.
- `jcontrol-autostart.desktop` → `/etc/xdg/autostart/jcontrol.desktop`: starts
  `jcontrol --autostart` at every user's sign-in, the same command as the per-user entry
  `src/autostart/` writes. The two share a file name, so the user's
  `~/.config/autostart/jcontrol.desktop` wins: once This PC's switch turns start at sign-in
  off, that entry's `Hidden=true` hides the system one too. While it is on, the packaged
  binary removes a user entry rather than repeat the system one.
- `jcontrol.svg` → `/usr/share/icons/hicolor/scalable/apps/`: the window icon drawn as a
  vector, the same geometry and accent as `app_icon` in `src/tray/icon.rs`.
- `copyright` → `/usr/share/doc/jcontrol/copyright`: JControl's dual licence and the
  bundled fonts' OFL-1.1 notices, with the licence texts installed beside it
  ([ADR-0016](../adr/0016-bundled-font-licences.md)), and the notice of AWS-LC, the TLS
  crypto library built into the binary. Its full text, `packaging/licences/AWS-LC.txt`, goes
  to `/usr/share/doc/jcontrol/licences/`, and the Windows installer carries it too.

`packaging/notices/THIRD-PARTY-NOTICES.txt` → `/usr/share/doc/jcontrol/`: the copyright
notices and licence texts of every other crate built into the binary, which the MIT, BSD and
ISC licences ask a binary to carry. The Windows installer puts it in its `licences` folder.
`packaging/notices/generate.sh` writes it from `Cargo.lock` with cargo-about (pinned in the
script; MIT OR Apache-2.0, as [ADR-0011](../adr/0011-licence-and-dependency-licences.md)
allows), for both targets, and lists in it the crates it covers. `check.sh` recomputes that
list with `cargo tree` alone and fails when the two differ or the file is missing, so after a
dependency change both package builds stop until the file is regenerated and committed.

The windowing libraries (EGL, GL, Wayland, X11, xkbcommon) are loaded at run time, so
`dpkg-shlibdeps` can't find them; `depends` lists them by hand. The tray's AppIndicator
extension, the Secret Service keyring and the desktop portal are `recommends`: Ubuntu ships
all three.
