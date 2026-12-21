<!-- @doc
id = "ARCH"
title = "Architecture"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Architecture

> How JControl is built: components, boundaries, data model, processes and layout, each
> summarizing the package sections it depends on.

How JControl is built. Intake wrote the skeleton from
[ADR-0014](adr/0014-architecture.md); builders fill each section as the code lands. Sections
here summarize the package sections they depend on and cover no code
([DOCS › Sections](DOCS.md#sections)).

> [!IMPORTANT]
> Structural changes need an ADR ([R-ARCH-001](RULES.md#R-ARCH-001)).

<a id="components"></a>
## Components
<!-- @section
depends_on = ["CRATE-JC-PROTO#overview", "CRATE-JC-NET#overview", "CRATE-JC-DISCOVERY#overview", "CRATE-JC-TRANSFER#overview", "CRATE-JC-CORE#overview", "CRATE-JC-MCP#overview", "CRATE-JC-PLATFORM-WINDOWS#overview", "CRATE-JC-PLATFORM-LINUX#overview", "CRATE-JC-PLATFORM-MACOS#overview", "CRATE-JCONTROL#overview"]
-->

One Rust workspace. Each crate owns one thing:

| Crate | Owns | Never |
|---|---|---|
| `jc-proto` | the wire messages, their encoding and `PROTOCOL_VERSION` | does I/O |
| `jc-net` | QUIC connections, with PCs and with agents on other machines ([ADR-0025](adr/0025-agent-window-capture-and-focus.md)), this PC's identity certificate, fingerprint pinning | trusts a peer it wasn't told to trust |
| `jc-discovery` | mDNS-SD advertising and browsing (`_jcontrol._udp`): name and fingerprint only while discoverable or pairing a network agent, hourly pairing tags otherwise | connects to anything |
| `jc-transfer` | chunked file streams, progress, cancel, the landing folder | touches input or the clipboard |
| `jc-core` | the pairing store (PCs and agents), the screen layout, edge crossing, sessions with peers, the agent switches' checks, the agent audit log, and the platform traits | calls an OS API |
| `jc-mcp` | the MCP server ([ADR-0025](adr/0025-agent-window-capture-and-focus.md)): its tools, the user-only local channel `jcontrol mcp` connects to, and agent pairing requests | opens a network listener |
| `jc-platform-windows` | input hooks and injection, screen capture, clipboard, drag and the monitor list on Windows, and the opt-in secure-desktop helper's service, helper and pipe ([ADR-0030](adr/0030-secure-desktop-helper.md)) | holds session state |
| `jc-platform-linux` | the same on Linux: portals and libei on Wayland, XInput2, XTest and XGetImage on X11 | holds session state |
| `jc-platform-macos` | the same on macOS ([ADR-0028](adr/0028-macos-preview-download.md)): Core Graphics displays, the key map, event-tap input capture, the pasteboard clipboard, input injection, ScreenCaptureKit screenshots and the window list, a drag leaving the screen read from the drag pasteboard, and the permissions JControl needs | holds session state |
| `jcontrol` | the binary: tray icon (the menu bar on a Mac), settings window, the agent banner, wiring the crates together, the one-click updater ([ADR-0030](adr/0030-secure-desktop-helper.md)), and the `jcontrol mcp` subcommand, with its headless `jcontrol mcp --remote` build for an agent's machine on the LAN (`desktop` feature off, [ADR-0025](adr/0025-agent-window-capture-and-focus.md)) | holds logic a test needs |

<a id="boundaries"></a>
## Boundaries
<!-- @section
-->

- `jc-proto` depends on no workspace crate. `jc-net`, `jc-discovery` and `jc-transfer` depend
  only on `jc-proto`.
- `jc-core` depends on those four, and defines the traits the platforms implement:
  `InputCapture`, `InputInject`, `ScreenCapture`, `Clipboard`, `DragDrop` and `Displays`.
- `jc-mcp` depends only on `jc-core` and `jc-proto`. An agent's request for another PC goes
  through `jc-core`'s session with that peer, never a connection of its own.
- Each platform crate depends only on `jc-core`'s traits and its OS bindings, and its code
  that calls the OS is built only for its OS (`jc-platform-macos` builds its plain functions,
  the key map, monitor geometry and clipboard conversions, everywhere, so Linux CI tests
  them).
- Only `jcontrol` depends on a platform crate. So everything but the platform crates and the
  binary builds and tests on any OS in CI.
- A change to a message in `jc-proto` bumps `PROTOCOL_VERSION`, through the `protocol` serial
  lane ([R-NET-002](RULES.md#R-NET-002)).

<a id="data-model"></a>
## Data model
<!-- @section
-->

- **Identity:** an ECDSA P-384 key pair and self-signed certificate made on first run. The private key
  lives in the OS credential store ([R-SEC-001](RULES.md#R-SEC-001)): Windows Credential
  Manager, the Secret Service on Linux, or the login Keychain on macOS. A PC's id is its certificate's fingerprint.
- **Settings file:** TOML in the user's config folder (`%APPDATA%\JControl`,
  `~/.config/jcontrol`, or `~/Library/Application Support/JControl` on macOS), with a `schema` number: this PC's name, the screen layout, one
  entry per paired PC (fingerprint, name, last address, place in the layout), and the
  landing folder once the user picks one (until then, `Downloads/JControl`). Each
  pairing's tag secret is in the OS credential store with the identity key. A newer `schema` is migrated
  forward on load, never back. Changing it goes through the `settings-schema` serial lane.
- **Agents** ([ADR-0025](adr/0025-agent-window-capture-and-focus.md)): the settings file holds the
  agent switches (allow agents, screenshots, mouse, keyboard, clipboard, files, agents on
  other PCs) and one
  entry per paired agent (fingerprint, name, the PC it runs on). Each agent's private key is
  in the credential store of the PC it runs on. Adding these goes through the
  `settings-schema` lane, and the relayed agent messages through the `protocol` lane.
- **Audit log:** an append-only file in the user's data folder, one line per agent request
  acted on or refused, without screenshot or image pixels, typed or pasted text, or a sent
  file's name or content; entries older than 30 days
  are deleted.
- **On the wire:** messages from `jc-proto`, encoded with `postcard`. Both sides send their
  `PROTOCOL_VERSION` when they connect and refuse a version they don't speak, with a message
  that names both.

<a id="processes"></a>
## Process model
<!-- @section
-->

- One long-running process per PC, running in the user's session, started at sign-in, with
  no admin rights ([PRODUCT › Never-rules](PRODUCT.md#never)). The one exception, on Windows
  and only if the user turns it on, is the secure-desktop helper: a `SYSTEM` service in
  `Program Files` that starts one helper process in the console session to inject what the
  user's JControl hands it over a local pipe while the lock screen, a UAC prompt or an
  elevated window has input ([ADR-0030](adr/0030-secure-desktop-helper.md)).
- A `tokio` runtime runs networking, discovery and transfers. Input capture runs on its own
  OS thread (on Windows, the thread with the low-level hooks' message loop), and hands
  events to the runtime through a bounded channel; nothing on that thread blocks on the
  network ([R-INPUT-002](RULES.md#R-INPUT-002)).
- Between two paired PCs: one QUIC connection, with mutual TLS 1.3 on pinned certificates,
  narrowed to one traffic suite: the hybrid post-quantum X25519MLKEM768 key exchange, AES-256-GCM
  and ECDSA P-384 signatures, on `rustls` with the `aws-lc-rs` provider
  ([jc-net](crates/jc-net.md#overview)). One
  ordered stream carries control and input; each file transfer has its own stream, so a big
  file never delays a keystroke.
- The settings window (`egui`) opens from the tray icon and talks to the core through
  channels, never by locking its state. On macOS its event loop runs on the main thread, as
  AppKit requires, as an accessory app with no Dock icon.
- An agent's MCP client may start `jcontrol mcp`, a short-lived second process that speaks
  MCP on stdio and relays to the one JControl process over a channel only the signed-in user
  can open: a named pipe with a current-user ACL on Windows, a `0600` socket under
  `$XDG_RUNTIME_DIR` on Linux. It holds no state; the main process stays the only one that
  acts.

<a id="repo-layout"></a>
## Repository layout
<!-- @section
-->

- `Cargo.toml`: the workspace. Its members are `crates/*`; it holds the shared package
  fields, the workspace crates as `[workspace.dependencies]`, and the stack's lint table
  ([Rust stack › Lints](../stacks/rust/README.md#lints)). `Cargo.lock` is committed.
- `rust-toolchain.toml`: the pinned toolchain; `deny.toml`, `clippy.toml` and `rustfmt.toml`:
  the stack's dependency, lint and format config.
- `crates/<name>/`: one directory per crate in [Components](#components), each with a
  `Cargo.toml` that takes its package fields and lints from the workspace, and a `src/lib.rs`
  (`src/main.rs` for `jcontrol`) whose `//! Docs:` line names its package doc.
- `docs/crates/<name>.md`: one package doc per crate, whose sections cover that crate's
  `src/`.
- `packaging/windows/`: the Windows installer, an NSIS script (`jcontrol.nsi`) that
  `build.sh` builds from a release `jcontrol.exe`: a short wizard (welcome, progress, finish
  with "Start JControl"), per-user, to
  `%LOCALAPPDATA%\Programs\JControl`, with a Start menu entry and an uninstaller that also
  removes the `HKCU` Run value named `JControl`. Its one admin prompt, skipped once a rule
  named `JControl` exists, adds an inbound UDP Windows Firewall rule for `jcontrol.exe` on
  private and domain networks and removes any Block rules for it. `jcontrol.ico` is the app
  icon, which the installer and uninstaller show and `crates/jcontrol/build.rs` builds into
  `jcontrol.exe`.
- `packaging/linux/`: the `.deb`'s desktop entries, icon and copyright, built by `build.sh`
  through `cargo deb`. `packaging/macos/`: the `Info.plist` and LaunchAgent templates and
  the scripts that make, sign and zip `JControl.app`
  ([Mac packaging](../packaging/macos/README.md)). `packaging/notices/`: the third-party
  licence notices every package ships, and the scripts that generate and check them.
- `tools/repo/`: the repo tool, from the template; not part of the product, and excluded from
  the workspace.
