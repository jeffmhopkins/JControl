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
  readers.
