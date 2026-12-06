<!-- @doc
id = "CRATE-JC-MCP"
title = "Crate jc-mcp"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-mcp`

> The MCP server: its tools, the user-only local channel, agent pairing requests and the audit log.

The package doc for [`crates/jc-mcp`](../../crates/jc-mcp/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-mcp/src/**"]
depends_on = ["ADR-0014", "ADR-0017"]
-->

- **Owns:** the MCP server ([ADR-0017](../adr/0017-agent-control-in-alpha.md)): its tools, the user-only local channel `jcontrol mcp` connects to, agent pairing requests, and the audit log.
- **Never:** opens a network listener.
- **Depends on:** `jc-core` and `jc-proto` only; an agent's request for another PC goes through `jc-core`'s session with that peer ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate holds no code yet beyond its root.
