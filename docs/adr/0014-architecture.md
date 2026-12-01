<!-- @doc
id = "ADR-0014"
title = "Architecture: one process per PC over QUIC"
kind = "adr"
status = "accepted"
tier = "agent"
-->

# ADR-0014: Architecture: one process per PC over QUIC

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

> One Rust workspace; one user-session process per PC; QUIC with pinned certificates between
> PCs; mDNS-SD discovery; platform code behind traits in its own crates.

<a id="context"></a>
## Context
JControl needs low-latency input next to bulk file transfer on the same link, discovery
without configuration, and three very different input stacks: Windows hooks, the Wayland
portals with libei, and X11. Most of the logic should build and test on any OS.

<a id="decision"></a>
## Decision
- **Workspace:** the crates in [ARCHITECTURE › Components](../ARCHITECTURE.md#components),
  with platform code only in `jc-platform-windows` and `jc-platform-linux`, behind traits
  `jc-core` defines.
- **Transport:** QUIC (`quinn` with `rustls`). One ordered stream for control and input, one
  stream per file transfer, so a large file never holds up a keystroke. Mutual TLS with
  self-signed certificates (`rcgen`), pinned by fingerprint after Approve.
- **Discovery:** mDNS-SD (`mdns-sd`), service `_jcontrol._udp`, in two forms:
  - **while discoverable**, the PC advertises its name, fingerprint and port, so an unpaired
    PC can list it ([ADR-0012](0012-security-and-privacy.md));
  - **otherwise**, it advertises only a random instance name, its port and one short tag per
    pairing: an HMAC of the current hour under a secret the two PCs agreed when they paired.
    No name or fingerprint is sent, and only a paired PC, holding the secret, recognises a
    tag. The tags change every hour, so they can't be used to track a PC over time.
- **Reconnecting:** a paired PC first tries the address it last reached its peer on, then
  looks for its peer's tag, then connects and checks the pinned certificate as always.
- **Encoding:** `serde` with `postcard`, behind `PROTOCOL_VERSION`, changed through the
  `protocol` serial lane.
- **Linux on GNOME Wayland:** the InputCapture and RemoteDesktop portals (`ashpd`), with libei
  (`reis`) for capture and injection, and the portal clipboard. X11 later through XInput2 and
  XTest.
- **Windows:** low-level hooks for capture, `SendInput` for injection, the clipboard listener
  API, and OLE drag and drop.
- **Process:** one process in the user's session, a `tokio` runtime for the network, a
  dedicated input thread, `egui` for the settings window and `tray-icon` for the tray.
- **Settings:** TOML in the user's config folder with a `schema` number, changed through the
  `settings-schema` serial lane; the private key in the OS credential store (`keyring`).

<a id="consequences"></a>
## Consequences

### Positive
- Everything but the platform crates and the binary tests on Linux CI.
- QUIC gives encryption, multiplexing and congestion control without a custom protocol.

### Negative
- The portal path on GNOME asks the user to allow input capture and remote control at
  first start; the onboarding has to explain it.
- QUIC over UDP can be blocked by a strict firewall; Windows will ask to allow it on first
  run.
