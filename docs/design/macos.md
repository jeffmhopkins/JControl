<!-- @doc
id = "DESIGN-MACOS"
title = "macOS support"
kind = "design"
status = "active"
review_every = "90d"
-->

# macOS support

> The plan for adding the Mac, proposed in ADR-0023: what each part of JControl needs on
> macOS, the M10 items with their dependencies and sizes, and what waits for the maintainer.

The maintainer accepted ADR-0023, now superseded by
[ADR-0028](../adr/0028-macos-preview-download.md). The items below are milestone M10 in
[`progress.toml`](../progress.toml) and [ROADMAP](../ROADMAP.md); the planner writes their
rows. Mac rows never hold up a Windows or Linux release.

<a id="scope"></a>
## Scope and targets
<!-- @section
depends_on = ["ADR-0028"]
-->

- **macOS 14 Sonoma and later, Apple Silicon only.** 14 is the first release with
  ScreenCaptureKit's one-shot screenshot call, and Apple's last Intel release is close, so
  an Intel build would double the testing for a shrinking set of Macs.
- **Everything Windows has:** M1 to M4 (pairing, one mouse and keyboard, the clipboard with
  files, drag and drop) and agent control over MCP (M9,
  [ADR-0025](../adr/0025-agent-window-capture-and-focus.md)).
- **No paid Apple account.** A self-signed certificate keeps the app's signature the same
  across versions; downloads are not notarized ([signing](#signing)).
- **Released as a preview until tested on a Mac.** Code merges when it builds and passes
  unit tests on the hosted runner. Releases offer the Mac file as an untested preview until
  the M10 demo passes on a real Mac.

<a id="platform"></a>
## What each part needs on macOS
<!-- @section
depends_on = ["ARCH#boundaries", "ARCH#processes"]
-->

A new crate, `jc-platform-macos`, implements `jc-core`'s traits, as the Windows and Linux
crates do. The shared crates change in one place only: the hello names the sender's
platform, so a Mac knows when to swap Command and Ctrl.

| Area | macOS API | Permission or prompt | Notes |
|---|---|---|---|
| Displays | `CGGetActiveDisplayList`, `CGDisplayBounds` | none | Global coordinates in points, top-left origin; Retina scale per display |
| Input capture | `CGEventTap` on its own thread with a `CFRunLoop` | Input Monitoring to listen; Accessibility to swallow events while another PC has control | Park and hide the cursor at the edge. Secure Event Input (a focused password field) hides keys from the tap, as Windows' secure desktop does |
| Input injection | `CGEventPost` with a private `CGEventSource` | Accessibility | Scan codes (set 1) map to and from `kVK_*` key codes; click counts for double clicks; pixel and line scrolling |
| Command and Ctrl | in `jc-core`, from the peer's platform in the hello | none | `protocol` lane for the hello, `settings-schema` lane for the per-PC switch |
| Clipboard | `NSPasteboard.general`, polled on `changeCount` | none | Text, PNG and TIFF images, and `public.file-url` lists for files on the clipboard ([ADR-0028](../adr/0028-macos-preview-download.md)) |
| Drag and drop | the drag pasteboard (`NSPasteboardNameDrag`), read while the left button is held, to see a drag leave; a posted Escape cancels it at its source | Accessibility, to post Escape | M10-11's spike found this way with no window at the edge ([Risks](#risks)) |
| Screenshots | ScreenCaptureKit, `SCScreenshotManager` | Screen Recording; macOS asks again from time to time | Whole monitor and region, for agents |
| `list_windows` | `CGWindowListCopyWindowInfo` | Screen Recording, for titles | Same tool as Windows and X11 |
| Menu bar and windows | `tray-icon` (an `NSStatusItem`), `eframe` | none | AppKit runs on the main thread, so the process starts its event loop there and runs the core on `tokio` threads. `LSUIElement` hides the Dock icon. The agent banner floats above full-screen apps |
| Start at sign-in | a LaunchAgent plist in `~/Library/LaunchAgents` | macOS notes a new background item | Works for any signature, unlike `SMAppService` |
| Keys | the login Keychain, through `keyring-core`'s Apple store | none while the signature stays the same | Identity key and each pairing's tag secret, as on Windows |
| Files | `~/Library/Application Support/JControl`, landing in `~/Downloads/JControl` | none | |
| LAN discovery | mDNS-SD next to the system's `mDNSResponder` | Local Network, from `NSLocalNetworkUsageDescription` and `NSBonjourServices` (`_jcontrol._udp`) in `Info.plist` | The application firewall, when on, asks once to accept incoming connections |
| MCP channel | the existing Unix socket (`0600`), in a folder only the user can open | none | Binding an agent to its launcher reads the parent process through `libproc` |
| Updates | [ADR-0030](../adr/0030-secure-desktop-helper.md)'s check and digest, then swap the `.app` and relaunch | none | Refuse a bundle whose signature isn't the running app's |
| Packaging | an `.app` bundle in a `.zip`, signed with the self-signed certificate | Gatekeeper's "Open Anyway", once per download | [ADR-0029](../adr/0029-mac-release-file-preview.md); built by `packaging/macos/build.sh` |

<a id="signing"></a>
## Signing and notarization
<!-- @section
depends_on = ["ADR-0028", "ADR-0029"]
-->

Apple Silicon runs only signed code, and macOS keeps every permission grant (Input
Monitoring, Accessibility, Screen Recording) and the Keychain's trust against the app's
signature. Three ways to sign:

| | Ad-hoc | Self-signed certificate (chosen) | Developer ID, notarized |
|---|---|---|---|
| Cost and accounts | none | none | the paid Apple Developer Program and an Apple account |
| First launch of a download | blocked until "Open Anyway" in Privacy & Security | the same | opens normally |
| Permissions after an update | asked again every update | kept | kept |
| What CI holds | nothing | the certificate's key, as a release secret | the Developer ID key and a notary credential |

The self-signed route keeps "nothing paid" ([ADR-0029](../adr/0029-mac-release-file-preview.md)) and
makes updates quiet. Its cost is
one "Open Anyway" per download, and a lost key means every Mac user grants the permissions
again. The M10-3 spike confirmed on the hosted runner that two builds signed this way share
one designated requirement: the bundle id and the certificate's own hash
(`certificate leaf = H"..."`). So the certificate, not just its key, must never change: it
is made once with a long life and kept with its key in a secret of the `release-macos`
environment, which only `main` can read. Its `test-macos` test keeps checking this.
`packaging/macos/build.sh` builds, signs, verifies and zips the app from the `Info.plist`
template, and its [runbook](../../packaging/macos/README.md#secret) has the maintainer's steps
for the secret. Switching to Developer ID later is one
new ADR and a packaging change; the code is the same.

<a id="ci"></a>
## CI and testing
<!-- @section
depends_on = ["ADR-0004"]
-->

- GitHub's standard hosted runners, macOS included, are free and unmetered for a public
  repo like this one. The Free plan runs at most five macOS jobs at once, out of 20 jobs in
  all, and a macOS job is slower than a Linux one.
- So the `test-macos` check runs after review, like the Windows job in `after-review.yml`
  ([ADR-0004](../adr/0004-ci-drafts-platform-pins.md)), not on every push: build, clippy and
  the workspace's tests for `aarch64-apple-darwin`. Adding it changes
  `.github/workflows/`, a maintainer-only path.
- The Mac SDK isn't available to Linux runners, so a Mac row can't cross-check on Linux the
  way Windows rows use `--target x86_64-pc-windows-msvc`. Builders rely on the `test-macos`
  check.
- Hosted runners can't grant Input Monitoring, Accessibility or Screen Recording, so the
  platform code's tests there use `jc-core`'s fakes and pure functions (key maps, coordinate
  conversion, pasteboard formats). Nothing that needs a real tap, posted event or capture
  is claimed as tested until it runs on a Mac.
- There is no Mac among the maintainer's PCs. The device session can't test macOS until one
  is added.

<a id="items"></a>
## Items
<!-- @section
depends_on = ["AGENT-PLANNER#the-row"]
-->

Milestone **M10: macOS**. Demo: the M1 to M4 demos pass between a Mac and a Windows PC, and
between a Mac and the Ubuntu PC, in both directions; then the M9 demo with the agent on the
Mac. Sizes are S, M or L as in the planner's rows. "Mac" in the last column means the item
needs a run on a real Mac.

| id | Item | Deps | Size | Lanes, paths to watch | Mac |
|---|---|---|---|---|---|
| M10-1 | Scope docs follow ADR-0023: PRODUCT, ROADMAP's M10, `progress.toml` items | ADR-0023 | S | this plan's PR | no |
| M10-2 | `macos` check in `after-review.yml` on `macos-latest`: build, clippy, test | M10-1 | S | maintainer `/approve` | no |
| M10-3 | Spike on the runner: self-signed certificate, stable designated requirement over two builds, LaunchAgent, `Info.plist` keys | M10-2 | S | `crates/jc-platform-macos/tests/spike_signing.rs` | no |
| M10-4 | `jc-platform-macos` crate, its package doc, `Displays`, and the scan code to `kVK_*` key map | M10-2 | M | `Cargo.toml` (shared append) | no |
| M10-5 | Keychain store and macOS folders for settings and the landing folder | M10-2 | S | `jc-net` identity store, `jc-core` settings paths | no |
| M10-6 | Hello carries the platform; Command and Ctrl swap with a per-PC switch in `jc-core` | M10-1 | M | `protocol`, `settings-schema` | no |
| M10-7 | Input capture: event tap thread, swallow while remote, cursor park, Secure Event Input | M10-4 | L | `capture/` | yes |
| M10-8 | Input injection: posted keys, buttons, click counts, scrolling | M10-4 | L | `inject/` | yes |
| M10-9 | Clipboard: text, images and file lists on the pasteboard | M10-4 | M | `clipboard/` | yes |
| M10-10 | Screenshots and `list_windows` through ScreenCaptureKit | M10-4 | M | `screen/` | yes |
| M10-11 | Drag and drop off the edge, after a spike | M10-7 | L | `drag/` | yes |
| M10-12 | Menu bar app: main-thread event loop, `tray-icon`, `eframe`, agent banner, `platform.rs` wiring | M10-4, M10-5 | M | `crates/jcontrol/src/platform.rs` (hot spot) | yes |
| M10-13 | Permissions page and the Command and Ctrl switch in settings, after mockups | M10-6, M10-12 | M | GUI: mockups to the maintainer | yes |
| M10-14 | Start at sign-in with a LaunchAgent | M10-3, M10-12 | S | `autostart/` | yes |
| M10-15 | MCP on macOS: socket folder and binding to the launcher through `libproc` | M10-12 | S | `jc-mcp` channel | yes |
| M10-16 | Packaging: ADR superseding ADR-0013, `.app` bundle, signing, `.zip`, release job | M10-3, M10-12 | M | maintainer `/approve` (`release.yml`), signing secret | no |
| M10-17 | One-click update on macOS: ADR superseding ADR-0021, swap and relaunch | M10-16 | M | `crates/jcontrol/src/update/` | yes |
| M10-18 | Hardware run: M1 to M4 demos, Mac with Windows and with Ubuntu | M10-7 to M10-14, M10-16 | — | maintainer's Mac | yes |
| M10-19 | Hardware run: M9 demo with the agent on the Mac | M10-10, M10-15, M10-18 | — | maintainer's Mac | yes |
| M10-20 | User guide's Mac section, release notes, first release with a Mac file | M10-17, M10-18 | S | release on the maintainer's word | no |

<a id="order"></a>
## Order and critical path
<!-- @section
-->

1. M10-1, with ADR-0023 (done).
2. M10-2, M10-6.
3. M10-3, M10-4, M10-5.
4. M10-7, M10-8, M10-9, M10-10, M10-12.
5. M10-11, M10-13, M10-14, M10-15, M10-16.
6. M10-17, then M10-18 on a Mac, then M10-19 and M10-20.

Critical path: M10-1, M10-2, M10-4, M10-7, M10-11, M10-18, M10-20. Everything
up to M10-17 can merge without a Mac, so the code can be ready while the hardware question
is open. Releases carry the Mac download before M10-18, as an untested preview
([ADR-0028](../adr/0028-macos-preview-download.md)); M10-18 is the gate for dropping the
preview label. Mac rows launch only when Windows and Linux
rows don't fill the six slots, so they never slow a Windows or Linux release.

<a id="maintainer"></a>
## What only the maintainer can do
<!-- @section
depends_on = ["ADR-0003"]
-->

Already done: ADR-0026 (M10-16), ADR-0027 (M10-17), ADR-0028 and ADR-0029 accepted, and the workflow changes
for `test-macos` (M10-2) and the Mac release job (M10-16) approved, and the Permissions
page picked from the mockups (M10-13). Still the maintainer's:

- Make the self-signed certificate and store it as the `release-macos` secret, by the
  [Mac packaging runbook](../../packaging/macos/README.md#secret); no agent makes or sees
  the key. Until it exists, a release run with the Mac download on fails at the Mac job.
- A Mac with Apple Silicon and macOS 14 or later, the maintainer's or a volunteer's, for
  M10-18 and M10-19. Buying one is spending, so it is the maintainer's call; without one,
  the Mac download stays an untested preview.
- Should notarization be wanted later: joining the paid Apple Developer Program is a paid
  service and an account, so it needs the maintainer's own words and a new ADR.

<a id="risks"></a>
## Risks
<!-- @section
-->

- **Drag off the edge (M10-11).** AppKit tells only the destination window about a drag, so
  seeing one leave the screen needs a window at the edge that the drag enters. Spike before
  building, and ship the rest without it if it fails, as files on the clipboard still move
  files. The spike found a way with no window: the drag pasteboard, which any app may read
  ([jc-platform-macos › Drag](../crates/jc-platform-macos.md#overview)); a real drag is
  checked at M10-18.
- **Permission friction.** Three permissions by hand, plus Local Network and "Open Anyway",
  before JControl works. The permissions page (M10-13) is what makes it bearable.
- **Screen Recording reminders.** macOS asks again from time to time whether an app may
  keep recording the screen; agent screenshots stop until the user answers.
- **Main-thread rule.** AppKit needs the main thread, where the Windows and Linux builds run
  other work today. M10-12 changes `platform.rs`, a hot spot other platform rows also
  touch, so it runs alone there.
- **No Mac.** The longer the code waits for hardware, the more the untested Mac paths drift
  from the shared crates. The hosted runner's tests catch build breaks, not behaviour.
