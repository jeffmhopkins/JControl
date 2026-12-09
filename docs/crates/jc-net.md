<!-- @doc
id = "CRATE-JC-NET"
title = "Crate jc-net"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-net`

> QUIC connections, this PC's identity certificate and fingerprint pinning.

The package doc for [`crates/jc-net`](../../crates/jc-net/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-net/src/**"]
depends_on = ["ADR-0014"]
-->

- **Owns:** QUIC connections (`quinn` with `rustls`), this PC's identity certificate and fingerprint pinning.
- **Never:** trusts a peer it wasn't told to trust.
- **Depends on:** `jc-proto` only ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.
- **Identity** (`src/identity/`): on first run, an ECDSA P-384 key pair and a self-signed
  certificate (`rcgen`), both kept in the OS credential store (R-SEC-001) and loaded on every
  later run: Windows Credential Manager and the macOS login Keychain through `keyring-core`
  (its Windows store, and its Apple store's `keychain` module, ADR-0028), and the Secret
  Service through `secret-service` 6, since `keyring`'s Linux store still pulls in unmaintained `zbus` 5 crates.
  All three are behind the default `os-store` feature; the workspace depends on jc-net without it,
  and only `jcontrol`'s `desktop` build turns it on, so the headless `jcontrol mcp --remote`
  links no keyring client and hands `Identity::open` its own file store instead (ADR-0025).
  Without the feature `OsKeyStore` answers that the build has no credential store. A malformed stored entry is an error, never replaced, since a new
  certificate would change the PC's id. The one exception is an older P-256 identity (stored
  encoding version 1): the transport no longer accepts P-256, so it is replaced with a new
  P-384 one, and that PC's pairings have to be made again: `Identity::open` says so
(`Origin::Replaced`), and the binary then removes them. The PC's id is the SHA-256 fingerprint of the
  certificate's DER. People compare its short form: the first 4 bytes as 8 uppercase hex
  characters in two groups (`5B20 E7D1`), plus four colour squares from the next 4 bytes, each
  byte's top three bits picking one of the 8 Okabe-Ito colours, which carry names for screen
  readers. The fingerprint type is `jc_proto::Fingerprint`, the one type for it across the
  crates; jc-net computes it (`fingerprint_of`) and owns its text forms (`FingerprintExt`:
  the 64-character hex form and `ShortFingerprint`).
- **Transport** (`src/transport/`): one `quinn` endpoint per PC both listens and connects,
  with mutual TLS 1.3 (`rustls` on the `aws-lc-rs` provider) on the two self-signed
  certificates and ALPN `jcontrol`. Since both ends are JControl, `src/transport/suite.rs`
  narrows TLS to one suite. The key exchange is only the hybrid post-quantum X25519MLKEM768,
  so recorded traffic stays secret unless both X25519 and ML-KEM-768 are broken. Traffic uses
  only AES-256-GCM; QUIC's Initial packets keep AES-128-GCM, as RFC 9001 requires. rustls
  (0.23.48 on) takes that Initial suite from the provider's own list, so AES-128-GCM is listed
  and offered too, but never used for traffic: the server picks by its own order, AES-256-GCM
  first, and both verifiers refuse a handshake whose signed transcript isn't hashed with
  SHA-384, the AES-256-GCM suite's hash. Handshake
  signatures are only ECDSA P-384 with SHA-384. A peer that offers anything else fails the
  handshake. `ring` has no ML-KEM, which is why the provider is `aws-lc-rs`. Each side accepts the other only by fingerprint, never through a CA:
  a client accepts only the certificate it expects (a pinned one, or for a pairing request
  the one the discoverable PC advertised), and a server accepts a pinned client, or an
  unpinned one only while pairing requests are on. The pins come from a `Pins` trait that
  core implements over its pairing store. On each connection the client opens one ordered
  control stream and both sides exchange `Hello`s on it first; a version mismatch sends
  `HelloRefused` and closes. Right behind its hello each side sends its `Platform`, which a
  side that refused the hello never reads; `Connection::peer_platform` gives the peer's. A
  hello or platform after the handshake closes the connection. Every file transfer gets a stream of its own. A connection to an
  unpinned PC carries pairing messages and nothing else, checked against the pins at each
  message and stream, so Approve opens it up and Unpair shuts it (R-NET-003). Addresses off
  the local network are neither contacted nor accepted (R-NET-001); an interface network of
  prefix 0 is refused, since it would make every address local. `TransportError::is_unanswered`
  tells a peer that never answered (a timeout, as when a firewall drops the packets) from one
  that answered and refused. A connection says who opened
  it (`Opened`: to a paired PC, to pair, or by the peer) and whether it has closed (`is_closed`), because an unpinned peer's Approve
  or Decline counts only on one this PC opened to pair; the transport passes pairing messages
  on and core applies that rule. `Connection::export_keying_material` exports TLS keying
  material (RFC 8446 § 7.5), which both ends get alike, so two PCs can agree a secret without
  sending it.
- **Agent links** (`src/transport/agent.rs`, ADR-0025): an agent on another machine on the
  LAN connects to the same endpoint with the same suite and ALPN `jcontrol-agent`, its
  machine's certificate as the client's. `Incoming::handshake_any` tells the two apart: an
  agent link is accepted from the machine of an agent approved on this PC while it allows
  network agents (`Pins::is_agent_machine`, given this PC's own fingerprint), or from any
  machine only while `set_accepting_agent_pairing` is on, and a PC ALPN connection is
  never taken for one. Both sides exchange the frozen `AgentLinkOpen` hello on one stream
  first; a protocol mismatch is refused both ways with `TransportError::LinkMismatch`, which
  names both versions. The stream (`AgentStream`) then carries `jc-mcp`'s relay frames, and
  `AgentStream::finish` ends its side and waits for the peer to acknowledge every byte, since
  `AgentLinkHandle`, which closes the link or exports its keying material, discards what
  wasn't acknowledged. `AgentEndpoint` is the
  agent machine's client side.
