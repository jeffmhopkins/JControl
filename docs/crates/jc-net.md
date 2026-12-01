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

The crate holds no code yet beyond its root.
