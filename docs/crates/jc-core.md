<!-- @doc
id = "CRATE-JC-CORE"
title = "Crate jc-core"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-core`

> The pairing store, screen layout, edge crossing, sessions and platform traits.

The package doc for [`crates/jc-core`](../../crates/jc-core/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-core/src/**"]
depends_on = ["ADR-0014", "ADR-0015"]
-->

- **Owns:** the pairing store (PCs and agents), the screen layout, edge crossing, sessions with peers, the agent switches' checks, and the platform traits `InputCapture`, `InputInject`, `ScreenCapture`, `Clipboard` and `DragDrop`.
- **Never:** calls an OS API.
- **Depends on:** `jc-proto`, `jc-net`, `jc-discovery` and `jc-transfer` ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

Changing the settings file's `schema` goes through the `settings-schema` serial lane.

The settings file and the pairing store are in `src/settings/`: `Settings` loads and saves the
TOML file, migrating an older `schema` forward and refusing a newer one untouched, and holds
this PC's name and one entry per paired PC. The `schema` number is `SETTINGS_SCHEMA` in
`src/settings/schema.rs`, the lane's file. Each pairing's tag secret goes through the
`SecretStore` trait, since the crate never calls an OS API: the binary hands in the store
backed by the OS credential store, and tests use `MemorySecretStore`. The rest of the crate
holds no code yet.
