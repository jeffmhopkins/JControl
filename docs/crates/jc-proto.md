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

- `codec`: `postcard` encode and decode, and the frame for a stream: a little-endian `u32`
  body length, then the body, at most `MAX_FRAME_LEN` bytes. A decode refuses trailing
  bytes and an oversized header before the body arrives.
- `msg`: `Message`, the envelope every control-stream frame carries, with one variant per
  message family. `postcard` encodes a variant by position, so new variants go at the end.
- `msg::hello`: `Hello` and `HelloRefused` open every connection. Each side sends its
  `PROTOCOL_VERSION`; a side that doesn't speak the other's answers `HelloRefused`, and
  both show a message naming the two versions. Both messages, and their positions 0 and 1
  in `Message`, are frozen so any two versions can read them.
- `msg::pairing`: the request (name, fingerprint), approve, decline and unpair. They carry
  no trust by themselves ([R-NET-003](../RULES.md#R-NET-003)).
- `Fingerprint`: the 32-byte SHA-256 certificate digest, re-exported at the crate root. It is
  the one fingerprint type the workspace uses; `jc-net` computes it and owns its display form.
