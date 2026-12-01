<!-- @doc
id = "CRATE-JC-PROTO"
title = "Crate jc-proto"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-proto`

> The wire messages, their encoding and `PROTOCOL_VERSION`.

The package doc for [`crates/jc-proto`](../../crates/jc-proto/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-proto/src/**"]
depends_on = ["ADR-0014"]
-->

- **Owns:** the wire messages, their `postcard` encoding and `PROTOCOL_VERSION`.
- **Never:** does I/O.
- **Depends on:** no workspace crate ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

Changing a message bumps `PROTOCOL_VERSION` through the `protocol` serial lane ([R-NET-002](../RULES.md#R-NET-002)).

The crate holds no code yet beyond its root.
