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

- **Depends on (third-party):** `mdns-sd` for the daemon, `hmac` and `sha2` for the tags,
  `getrandom` for the random identity, `thiserror` for its error type.

Its modules:

- `tag`: the hourly pairing tag, the first 8 bytes of
  `HMAC-SHA256(secret, "jcontrol/discovery/tag/v1" || hour)`, with `hour` the whole hours
  since the Unix epoch and `secret` the pairing's `jc_proto::TagSecret`
  (`PairingTag::of`, `PairingTag::is_from`). Fingerprints are `jc_proto::Fingerprint`. A browser accepts the tag of the current hour or either neighbour,
  for clock skew.
- `advert`: the two advertisement forms and the TXT record (`v`, then `n` and `fp` while
  discoverable, or `t0`, `t1`, … otherwise), under a random instance and host name drawn
  afresh for each advertisement; and what a browser reads back from one, including which
  known peers a private advertisement's tags belong to.
- `window`: the discoverable window, which closes by itself after five minutes or once a PC
  pairs. The timer is here; `jc-core` opens it and reports the pairing.
- `service`: the daemon. It advertises one advertisement at a time, which the caller
  replaces on each change and at each hour's end, and browses for others. Addresses are
  reported as heard; `jc-net` checks [R-NET-001](../RULES.md#R-NET-001) before connecting.
