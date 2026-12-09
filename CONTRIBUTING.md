<!-- @doc
id = "CONTRIBUTING"
title = "Contributing"
kind = "guide"
status = "active"
review_every = "180d"
-->

# Contributing

> Outside pull requests are closed until the beta release; issues are welcome. How to
> report a bug, build JControl yourself, and how changes land.

<a id="closed"></a>
## Outside contributions
<!-- @section
-->

This repo does not accept outside pull requests until its beta release
([roadmap › M8](docs/ROADMAP.md#m8)). Issues are welcome: bug reports, with steps to
reproduce, and feature requests.

> [!IMPORTANT]
> Security reports go through [SECURITY.md](SECURITY.md), not issues.

<a id="issues"></a>
## Reporting a bug or asking for a feature
<!-- @section
-->

Open an [issue](https://github.com/jeffmhopkins/JControl/issues) with **New issue**, and pick a form.

- **Bug report.** Say which release you run (the **About** page shows it) or which commit
  you built, and for each PC involved its OS and, on Linux, its desktop and session (GNOME
  or KDE Plasma, Wayland or Xorg). Then what you did, what happened and what you expected.
  The [release notes](docs/releases/README.md) list the known limitations, so check there
  first.
- **Feature request.** Describe the problem before the solution. The maintainer decides
  scope and timing; [PRODUCT.md](docs/PRODUCT.md) says what JControl is for and what it
  leaves out on purpose.

<a id="build"></a>
## Building and testing it yourself
<!-- @section
-->

The [README](README.md#build) has the build. The checks every change must pass are the Rust
stack's: `cargo fmt --all --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace` and `cargo deny check`. Code that calls an OS builds only on that
OS, so a Linux machine tests everything but the Windows and Mac platform crates.

To find your way round the code, start at [ARCHITECTURE.md](docs/ARCHITECTURE.md), then the
doc for each crate in [docs/crates/](docs/crates/). The decisions behind the design are in
[docs/adr/](docs/adr/README.md), and the engineering rules in
[docs/RULES.md](docs/RULES.md) and the [Rust rules](stacks/rust/RULES.md).

<a id="how-work-lands"></a>
## How work lands
<!-- @section
-->

JControl is built by AI agents, with the maintainer making the decisions. Every change is
made by an agent session under [CLAUDE.md](CLAUDE.md), reviewed by a reviewer agent under
[REVIEW.md](REVIEW.md), and merged by GitHub auto-merge once every required check is green.
The README's [How this repo works](README.md#how) explains the process in plain words.
The rules are in [docs/RULES.md](docs/RULES.md). Everyone taking part follows the
[code of conduct](CODE_OF_CONDUCT.md).
