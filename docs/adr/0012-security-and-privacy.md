<!-- @doc
id = "ADR-0012"
title = "Security and privacy"
kind = "adr"
status = "superseded"
tier = "maintainer"
superseded_by = "ADR-0021"
-->

# ADR-0012: Security and privacy

<!-- @generated begin adr-status -->
> **Status:** superseded by [ADR-0021](0021-updates-from-github-releases.md)
<!-- @generated end adr-status -->

> Nothing leaves the local network, everything between PCs is encrypted, and a PC acts only
> on PCs its user approved.

<a id="context"></a>
## Context
JControl moves keystrokes, clipboard contents and files between PCs, so a mistake leaks
passwords or lets another machine type into a PC. What data leaves the machine and what a
peer may do are maintainer tier ([ADR-0003](0003-decision-tiers.md)).

<a id="decision"></a>
## Decision
- **No telemetry, no internet.** The product never contacts anything outside the local
  network: no telemetry, update checks, crash reports or relays.
- **Encrypted, mutually authenticated.** Each PC has its own key pair, kept in the OS
  credential store. PCs talk over QUIC with mutual TLS, each pinning the other's certificate
  fingerprint.
- **Approve once.** A PC is found only while its user marks it discoverable. A PC that asks
  to connect is shown by name with a short fingerprint, and is trusted only after the user
  presses Approve. Trust lasts until the pairing is deleted on either PC; deleting it on one
  side makes the other refuse that PC too.
- **No elevation.** JControl runs as the signed-in user and never asks for admin rights, so
  it can't type into Windows' secure desktop.
- The rules that enforce this are [R-NET-001](../RULES.md#R-NET-001) and
  [R-NET-003](../RULES.md#R-NET-003).

<a id="consequences"></a>
## Consequences

### Positive
- A stranger on the same LAN can't inject input, read the clipboard or send files without
  the user's Approve.
- Nothing about the user reaches anyone but their own PCs.

### Negative
- Approving without checking the fingerprint trusts whoever asked at that moment; the window
  is limited to while a PC is discoverable.
- No update checks means users learn about new releases from GitHub.
