<!-- @doc
id = "DOCS-INDEX"
title = "Documentation"
kind = "readme"
status = "active"
review_every = "90d"
-->

# Documentation

> Where every doc is and what it is for. People using JControl start at the user guide,
> readers of the code at ARCHITECTURE.md, builders at CLAUDE.md and agents at their brief.

How these docs are checked is in [DOCS.md](DOCS.md). The project's own pitch is in the
[root README](../README.md).

<a id="start"></a>
## Start here
<!-- @section
-->

| Document | Purpose |
|---|---|
| [GETTING-STARTED.md](GETTING-STARTED.md) | For the maintainer: how the template works and how to start a project with it |
| [CLAUDE.md](../CLAUDE.md) | The builder's entry point: finding the rules for a change, the docs duty, the PR loop |
| [DOCS.md](DOCS.md) | How docs, sections, the ledger and the repo tool work |
| [USER-GUIDE.md](USER-GUIDE.md) | For people using JControl: install, pair, arrange and use it |
| [releases/](releases/README.md) | One page of release notes per release |
| [CHANGELOG.md](../CHANGELOG.md) | One paragraph per release, and what's on `main` since the last |
| [PRODUCT.md](PRODUCT.md) | What the product is, who it is for, and what it must never do |
| [ROADMAP.md](ROADMAP.md) | The milestones, each with its demo |
| [ARCHITECTURE.md](ARCHITECTURE.md) | How the product is built: components, boundaries, data model, processes |
| [crates/](crates/) | One package doc per crate: what it owns, what it never does, what it depends on |

<a id="rules"></a>
## Rules and decisions
<!-- @section
-->

| Document | Purpose |
|---|---|
| [RULES.md](RULES.md) | Every engineering rule, with its permanent ID |
| [REVIEW.md](../REVIEW.md) | How the reviewer judges a PR and posts its verdict |
| [adr/](adr/README.md) | Every decision record, with its tier and status |
| [Rust stack rules](../stacks/rust/RULES.md) | The rules for Rust changes |
| [SECURITY.md](../SECURITY.md) | How to report a vulnerability |
| [SECURITY-AGENTS.md](SECURITY-AGENTS.md) | What agents act on, whose words count as approval, secrets |
| [CONTRIBUTING.md](../CONTRIBUTING.md) | Who may contribute, and how work lands |
| [CODE_OF_CONDUCT.md](../CODE_OF_CONDUCT.md) | The standard everyone taking part follows |

<a id="runbooks"></a>
## Runbooks
<!-- @section
-->

| Document | Purpose |
|---|---|
| [bootstrap.md](runbooks/bootstrap.md) | The one-time GitHub setup, before intake |
| [waves.md](runbooks/waves.md) | Opening, syncing, cutting and landing wave branches |
| [serial-lanes.md](runbooks/serial-lanes.md) | How a PR gets the next value of a serial lane |
| [template-upgrade.md](runbooks/template-upgrade.md) | Taking a newer template version into a project |
| [hardware/](hardware/README.md) | Records of passed hardware runs, and the record format |

<a id="agents"></a>
## Agents
<!-- @section
-->

| Document | Purpose |
|---|---|
| [agents/](agents/README.md) | Every agent type, the day 0 order, the message formats and the shared state |
| [project-instructions.md](agents/project-instructions.md) | The standing permissions and the approval contract |
| [Review round template](agents/review/review-template.md) | The skeleton of a reviewer's round comment |
| [Steward skill](../.claude/skills/steward/SKILL.md) | What to do on each event on your own PR |
| [Verify-docs skill](../.claude/skills/verify-docs/SKILL.md) | How to re-read and restamp stale sections |

<a id="design"></a>
## Design and tooling
<!-- @section
-->

| Document | Purpose |
|---|---|
| [gui-decisions.md](design/gui-decisions.md) | How the window, tray menu and prompts look, as the maintainer picked them |
| [macos.md](design/macos.md) | The plan for the Mac port: what each part needs on macOS, and the M10 items |
| [Mac packaging](../packaging/macos/README.md) | How `JControl.app` is built and signed, and the signing secret |
| [template-design.md](design/template-design.md) | How the template works, and the plan for building it |
| [The repo tool](../tools/repo/README.md) | The command reference for `scripts/repo` |
| [Stack packs](../stacks/README.md) | How a language plugs in, and the steps to add a new one |
| [Rust stack pack](../stacks/rust/README.md) | The Rust commands, lint and licence config the tool reads |
