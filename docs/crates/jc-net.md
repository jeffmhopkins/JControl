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
- **Identity** (`src/identity/`): on first run, an ECDSA P-256 key pair and a self-signed
  certificate (`rcgen`), both kept in the OS credential store (R-SEC-001) and loaded on every
  later run: Windows Credential Manager through `keyring-core`, and the Secret Service through
  `secret-service` 6, since `keyring`'s Linux store still pulls in unmaintained `zbus` 5 crates. A malformed stored entry is an error, never replaced, since a new
  certificate would change the PC's id. The PC's id is the SHA-256 fingerprint of the
  certificate's DER. People compare its short form: the first 4 bytes as 8 uppercase hex
  characters in two groups (`5B20 E7D1`), plus four colour squares from the next 4 bytes, each
  byte's top three bits picking one of the 8 Okabe-Ito colours, which carry names for screen
  readers. The fingerprint type is `jc_proto::Fingerprint`, the one type for it across the
  crates; jc-net computes it (`fingerprint_of`) and owns its text forms (`FingerprintExt`:
  the 64-character hex form and `ShortFingerprint`).
- **Transport** (`src/transport/`): one `quinn` endpoint per PC both listens and connects,
  with mutual TLS 1.3 (`rustls` on the `ring` provider) on the two self-signed certificates
  and ALPN `jcontrol`. Each side accepts the other only by fingerprint, never through a CA:
  a client accepts only the certificate it expects (a pinned one, or for a pairing request
  the one the discoverable PC advertised), and a server accepts a pinned client, or an
  unpinned one only while pairing requests are on. The pins come from a `Pins` trait that
  core implements over its pairing store. On each connection the client opens one ordered
  control stream and both sides exchange `Hello`s on it first; a version mismatch sends
  `HelloRefused` and closes. Every file transfer gets a stream of its own. A connection to an
  unpinned PC carries pairing messages and nothing else, checked against the pins at each
  message and stream, so Approve opens it up and Unpair shuts it (R-NET-003). Addresses off
  the local network are neither contacted nor accepted (R-NET-001); an interface network of
  prefix 0 is refused, since it would make every address local. A connection says who opened
  it (`Opened`: to a paired PC, to pair, or by the peer) and whether it has closed (`is_closed`), because an unpinned peer's Approve
  or Decline counts only on one this PC opened to pair; the transport passes pairing messages
  on and core applies that rule. `Connection::export_keying_material` exports TLS keying
  material (RFC 8446 § 7.5), which both ends get alike, so two PCs can agree a secret without
  sending it.
