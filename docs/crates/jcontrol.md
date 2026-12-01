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
depends_on = ["ADR-0014", "ADR-0015"]
-->

- **Owns:** the binary: the tray icon, the settings window, the agent banner, wiring the crates together, and the `jcontrol mcp` subcommand.
- **Never:** holds logic a test needs.
- **Depends on:** every other crate; each platform crate only on its own OS ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/main.rs`, whose `//! Docs:` line names this section.

The crate holds no code yet beyond its root.
