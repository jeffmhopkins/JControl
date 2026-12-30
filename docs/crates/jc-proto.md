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
  in `Message`, are frozen so any two versions can read them. Right behind its `Hello` each
  side sends `Message::Platform`: `Windows`, `Linux` (any other desktop too) or `Mac`
  (`Platform::ours`), so a Mac knows when Command and Ctrl swap
  ([ADR-0028](../adr/0028-macos-preview-download.md)). It is a message of its own so the hello stays
  frozen.
- `msg::pairing`: the request (name, fingerprint), approve, decline and unpair. They carry
  no trust by themselves ([R-NET-003](../RULES.md#R-NET-003)).
- `msg::input`: pointer motion (a relative move), buttons, the wheel (in 120ths of a notch,
  as on Windows and libei), keys by PC/AT set-1 scan code (an `E0`-prefixed key carries
  `0xE0` in the high byte), and the messages that keep every PC's view of the active PC
  ([ADR-0032](../adr/0032-shared-pointer-joining-again.md)): `Active` names the PC the pointer is on
  now, where it lands there if it crossed, and a `Stamp` (a count, then the PC that made it,
  ordered in that order) so every PC keeps the latest; `Current` shares the latest as a
  session opens; `Leave` says the active sender stops being active. Coordinates are physical
  pixels on the PC's virtual desktop, so they can be negative. `Paused` says the sender
  paused sharing (`true`) or resumed it; it goes to every peer when it changes, and to a
  peer whose session opens while the sender is paused.
- `msg::layout`: `Monitors`, the sender's monitor list, sent when a connection is up and
  again whenever it changes. Each `Monitor` has the name its user sees, its origin on the
  desktop, its width and height as turned, its `Orientation`, whether it is primary, and its display
  scale in percent (`scale_percent`: 150 at a 150% scale, 100 from a PC that can't tell);
  `Monitor::resolution` gives the panel's own resolution, and `Monitor::scale` the scale, or
  100 for a number outside 50 to 1000. `Arrangement` is where every PC
  the sender knows sits, as the user last arranged them: each `Place` (a PC and its
  desktop's origin in layout coordinates) and the `Revision` that orders arrangements, its
  number first and the editing PC's fingerprint to break a tie. It is sent when a
  connection is up, after an edit, and on to the other peers when a newer one arrives.
- `msg::clipboard`: a copy from the sender's clipboard, as a `ClipboardStart` (an id, the
  format, text, PNG or files, and the length, at most `MAX_CLIPBOARD_LEN`) followed by
  `ClipboardChunk`s of at most `CLIPBOARD_CHUNK_LEN` bytes carrying its id (a longer chunk is
  refused). Input on the same ordered control stream can go between chunks but still waits
  behind those already buffered, so the sender paces a large copy. A new start replaces a copy not yet complete. A
  chunk's `Debug` form shows its size, never its bytes. The `Files` format's bytes are an
  encoded `ClipboardFiles`: each `ClipboardFile`'s name (never a path) and length, at most
  `MAX_CLIPBOARD_FILES` files and `MAX_CLIPBOARD_FILES_LEN` bytes together
  ([ADR-0028](../adr/0028-macos-preview-download.md)); the files travel on transfer
  streams. A `ClipboardFile`'s `Debug` form shows its size, never its name.
- `msg::transfer`: the frames on a file transfer's own stream, never on the control stream.
  The sender sends a `TransferFrame::Offer` (the file's name, untrusted, and its size), then
  `Chunk`s of at most `MAX_CHUNK_LEN` bytes, or `Cancel`. The receiver answers with a
  `TransferReply`: `Accept` or `Refuse`, then `Done`, `Cancel` or `Failed`. A chunk encodes
  as its length and its raw bytes; `chunk_frame_header` and `chunk_data` frame and find
  them without copying the data.
- `msg::agent`: an AI agent's requests (ADR-0015), relayed by the PC the agent runs on to
  the paired PC it targets over their session; a request for the agent's own PC never
  crosses the wire. An `AgentRequest` carries an id, the agent's `Fingerprint` (the digest of
  its public key) and an `AgentAction`: list monitors, a screenshot of one monitor, a mouse
  move, click, drag or scroll at a `MonitorPoint` (a monitor's index and a pixel on it, as in
  its screenshot), a key chord by scan code (at most `MAX_CHORD_KEYS`), text to type (at
  most `MAX_TYPED_TEXT_LEN` bytes), and (ADR-0019) text for the clipboard (at most
  `MAX_AGENT_CLIPBOARD_LEN`), an image for the clipboard (`SetClipboardImage`, its PNG
  following in `ClipboardChunk`s, at most `MAX_CLIPBOARD_LEN`), or a file to send (its name,
  at most `MAX_AGENT_FILE_NAME_LEN` bytes, and length), (ADR-0025) `ListWindows`, and
  (ADR-0025) `ScreenshotWindow` and `FocusWindow`, each naming a window by the target's own
  64-bit id (`AgentWindow::window`: `HWND`, `XID` or `CGWindowID`). The
  target answers with one
  `AgentReply` carrying the id: done, its monitors, a `ScreenshotStart` followed by
  `ScreenshotChunk`s of at most `SCREENSHOT_CHUNK_LEN` bytes (a PNG of at most
  `MAX_SCREENSHOT_LEN`), `FileAccepted` with its landing folder (the file then goes on a
  transfer stream), `Windows` (at most `MAX_AGENT_WINDOWS` `AgentWindow`s, topmost first:
  title and program of at most `MAX_WINDOW_TEXT_LEN` bytes, focus, a rectangle on one
  monitor in its pixels, and the window's id), `WindowScreenshot` (a `ScreenshotStart` and a
  `WindowPlace`, the monitor and the image's corner in its pixels, signed, followed by the
  same `ScreenshotChunk`s), failed, or refused with an `AgentRefusal`, which names the switch
  that refused when one did, or `NoSuchWindow` for a window the target wouldn't list. `Approved` tells paired PCs about an agent approved on the sender,
  and `Removed` that one was removed; an approved network agent carries its machine
  (`ApprovedMachine`), and `AgentRefusal::NetworkOff` names the switch for agents from other
  machines on the network (ADR-0025). Typed text, screenshot chunks and a window's title and
  program show only their size in a `Debug` form.
- `msg::agent_link`: an agent link's opening (ADR-0025), frozen like `Hello`:
  `AgentLinkOpen` is `Hello` or `Refused`, each with an `AgentLinkHello` (protocol version,
  release, and the machine's name, at most `MAX_LINK_NAME_LEN` bytes, neither with a control
  character). `check` gives a
  `LinkMismatch` that names both machines, releases and protocols and which side to update.
- `ids`: the canonical ids every crate shares, re-exported at the crate root.
  `Fingerprint` is the 32-byte SHA-256 certificate digest (defined in `msg::pairing`, which
  carries it); `jc-net` computes it and owns its display form. `TagSecret` is a pairing's
  32-byte discovery-tag secret; it is never a message, and its `Debug` form never shows the
  bytes. The workspace uses these two types and no others for them.
