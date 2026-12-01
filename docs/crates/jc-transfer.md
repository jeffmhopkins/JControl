<!-- @doc
id = "CRATE-JC-TRANSFER"
title = "Crate jc-transfer"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-transfer`

> Chunked file streams, progress, cancel and the landing folder.

The package doc for [`crates/jc-transfer`](../../crates/jc-transfer/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-transfer/src/**"]
depends_on = ["ADR-0014"]
-->

- **Owns:** chunked file streams, progress, cancel and the landing folder.
- **Never:** touches input or the clipboard.
- **Depends on:** `jc-proto` only ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate holds no code yet beyond its root.
