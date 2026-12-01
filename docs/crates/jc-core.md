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

- **Owns:** the pairing store (PCs and agents), the screen layout, edge crossing, sessions with peers, the agent switches' checks, and the platform traits `InputCapture`, `InputInject`, `ScreenCapture`, `Clipboard`, `DragDrop` and `Displays`.
- **Never:** calls an OS API.
- **Depends on:** `jc-proto`, `jc-net`, `jc-discovery` and `jc-transfer` ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

`jc_core::msg` re-exports `jc-proto`'s messages, so a platform crate takes the types the traits use from `jc-core` alone.

Changing the settings file's `schema` goes through the `settings-schema` serial lane.

The settings file and the pairing store are in `src/settings/`: `Settings` loads and saves the
TOML file, migrating an older `schema` forward and refusing a newer one untouched, and holds
this PC's name, one entry per paired PC and the screen layout, from which unpairing drops
the PC. The `schema` number is `SETTINGS_SCHEMA` in
`src/settings/schema.rs`, the lane's file. Each pairing's tag secret goes through the
`SecretStore` trait, since the crate never calls an OS API: the binary hands in the store
backed by the OS credential store, and tests use `MemorySecretStore`. The platform traits are in `src/platform/`, and the platform crates implement them:
`InputCapture` reports the local mouse and keyboard, and swallows them and hides the local
pointer while the pointer is on another PC; `InputInject` plays a peer's input and keeps the
pointer shown while a peer controls this PC, so the pointer is never hidden on the PC it
is on; `Clipboard` reads and writes text and PNG
images and reports the user's copies, never its own writes; `DragDrop` names the files being
dragged and ends a drag that crossed; `Displays` reads the monitor list (`jc_proto::msg::Monitors`)
and reports changes. A platform hands events on through a `Sink`, a bounded channel whose
`push` never waits and counts what it drops when full
([R-INPUT-002](../RULES.md#R-INPUT-002)). `HeldInput` wraps an injector and releases every key
and button still held, in reverse order, when control leaves
([R-INPUT-001](../RULES.md#R-INPUT-001)). `platform::fake` holds in-memory fakes of every
trait for tests, built only for this crate's tests and with the `fakes` feature, which other
crates enable in their `[dev-dependencies]`. `ScreenCapture` comes with the agent rows.

The screen layout is in `src/layout/`: `Layout` holds every PC, this one included, as its
monitors (each at its real size in physical pixels, so portrait monitors stand tall) and one
offset placing its whole desktop, since each OS owns its own monitors' arrangement and a PC
moves only as a unit. A dragged PC snaps to the nearest edge of another PC's monitor, meeting
it along at least one pixel and overlapping no other PC. `edges` lists where monitors of two
PCs meet, with how many pixels cross; `cross` maps a pointer pushing past an edge onto the
other PC's desktop, and returns nothing where the pointer stops or the OS moves it between
its own monitors; `locate` names the monitor under a layout point for the editor's simulated
pointer. The settings file keeps the layout under `[[layout.pc]]`, in its own serde shape so
a message change never reshapes the file. The rest of the crate holds no code yet.
