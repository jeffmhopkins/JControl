<!-- @doc
id = "CRATE-JC-DISCOVERY"
title = "Crate jc-discovery"
kind = "normative"
status = "active"
review_every = "90d"
-->

# Crate `jc-discovery`

> mDNS-SD advertising and browsing for `_jcontrol._udp`.

The package doc for [`crates/jc-discovery`](../../crates/jc-discovery/). [ARCHITECTURE › Components](../ARCHITECTURE.md#components)
summarizes it.

<a id="overview"></a>
## Overview
<!-- @section
covers = ["crates/jc-discovery/src/**"]
depends_on = ["ADR-0014"]
-->

- **Owns:** mDNS-SD advertising and browsing (`_jcontrol._udp`): name and fingerprint only while discoverable, hourly pairing tags otherwise.
- **Never:** connects to anything.
- **Depends on:** `jc-proto` only ([ARCHITECTURE › Boundaries](../ARCHITECTURE.md#boundaries)).
- **Root:** `src/lib.rs`, whose `//! Docs:` line names this section.

The crate holds no code yet beyond its root.
