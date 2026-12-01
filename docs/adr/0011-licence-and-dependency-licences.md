<!-- @doc
id = "ADR-0011"
title = "Licence and dependency licences"
kind = "adr"
status = "accepted"
tier = "maintainer"
-->

# ADR-0011: Licence and dependency licences

<!-- @generated begin adr-status -->
> **Status:** accepted
<!-- @generated end adr-status -->

> JControl is dual-licensed MIT OR Apache-2.0, and accepts only permissive dependency
> licences.

<a id="context"></a>
## Context
The maintainer chose MIT or Apache, at the user's option, which is the Rust ecosystem's
default. The dependency licence list in `stacks/rust/deny.toml` is the maintainer's
([ADR-0003](0003-decision-tiers.md)).

<a id="decision"></a>
## Decision
- JControl is licensed under MIT OR Apache-2.0, at the user's option, with the maintainer as
  copyright holder in `LICENSE-MIT`.
- Dependencies may use only these licences: MIT, Apache-2.0, Apache-2.0 WITH LLVM-exception,
  BSD-2-Clause, BSD-3-Clause, ISC, Zlib and Unicode-3.0, the list `stacks/rust/deny.toml`
  already holds. Any other licence, copyleft included, needs a new maintainer decision.

<a id="consequences"></a>
## Consequences

### Positive
- Anyone can reuse the code, and `cargo deny` enforces the list in CI (`deps`).

### Negative
- A crate under MPL-2.0 or a copyleft licence can't be used without asking first, which may
  rule out some platform bindings.
