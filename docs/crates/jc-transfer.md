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

It works on any pair of async byte streams, and holds no network code: the app hands it the
two halves of a `jc-net` transfer stream, which `jc-net` opens only between paired PCs
([R-NET-003](../RULES.md#R-NET-003)). Its tests and bench use `jc-net` on loopback, as a
dev-dependency only.

- `send_file`: sends one file on one stream, as the `msg::transfer` frames of `jc-proto`:
  the offer (name and size), then chunks of at most `MAX_CHUNK_LEN` bytes. A blocking
  thread reads the file ahead of the network. Returns once the receiver says the file has
  landed.
- `IncomingTransfer`: reads the offer, then `land`s the file or `refuse`s it. A blocking
  thread writes the chunks behind the network and syncs the file before it takes its name.
  More or fewer bytes than offered, a frame out of place, or anything but the end of the
  stream after the last byte, fails the transfer.
- `TransferControl`: progress (bytes done of the total) and cancel, shared by the task that
  runs a transfer and the UI that shows it. Either side can cancel and tells the other, even
  while waiting on a stalled peer or a slow disk; a cancel after the last chunk has gone has
  no effect.
- `Landing`: the landing folder, `Downloads\JControl` on Windows, `~/Downloads/JControl` on
  macOS, and `~/Downloads/JControl` on Linux (`XDG_DOWNLOAD_DIR` when `user-dirs.dirs` sets
  it). A file is written as
  `<name>.jcpart` and renamed once whole; neither name ever replaces a file, each taking the
  first free `name (n).ext`. A transfer that doesn't finish deletes its `.jcpart` file.
  `Landing::copy_in` lands a local file the same way, with no stream, for an agent's
  `send_file` to its own PC (ADR-0019).
- `safe_name`: the offered name made safe on both OSes: its last path component only, with
  control characters, direction controls (which could fake an extension) and the characters
  Windows forbids replaced by `_`, no trailing dots or spaces, a `_` before a Windows device
  name (`CON`, `CONIN$`, `COM1`, `COM¹`, …), and at most 255 bytes, keeping a short
  extension.
- `benches/throughput`: loopback throughput against a raw stream on the same connection
  (`cargo bench -p jc-transfer`), for the bar in
  [PRODUCT › Performance bars](../PRODUCT.md#performance).
