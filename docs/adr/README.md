<!-- @doc
id = "ADR-INDEX"
title = "Architecture decision records"
kind = "readme"
status = "active"
review_every = "180d"
-->

# Architecture decision records

> The index of every decision record, with its tier and status, generated from the ADRs
> themselves.

Every decision recorded in `docs/adr/`. The table is generated from each ADR's `@doc` block
by `scripts/repo docs generate` ([DOCS › Generated blocks](../DOCS.md#generated)). New ADRs
start from [`TEMPLATE.md`](TEMPLATE.md) and take the next free number on the PR's base.
That is the only numbering rule. Two open PRs can pick the same number: the PR that merges
the base after the other landed sees `scripts/repo docs check` fail on the duplicate id, and
takes the next free number again. A project starts with the template's ADRs, 0001 up to the
template's highest number, and numbers its own from the next free one. A template ADR added
later comes over in a template upgrade under the project's next free number, so in a project
the numbers alone don't say which ADRs came from the template
([template-upgrade runbook](../runbooks/template-upgrade.md#what)). The tier rules are in
[ADR-0003](0003-decision-tiers.md).

<!-- @generated begin adr-index -->
| ADR | Title | Tier | Status |
|---|---|---|---|
| [ADR-0001](0001-docs-as-checked-graph.md) | Documentation as a checked graph | agent | superseded by ADR-0008 |
| [ADR-0002](0002-review-gate-and-governance.md) | Review gate and governance | maintainer | accepted |
| [ADR-0003](0003-decision-tiers.md) | Decision tiers | maintainer | accepted |
| [ADR-0004](0004-ci-drafts-platform-pins.md) | CI: drafts skip, platform jobs after review, SHA pins | agent | accepted |
| [ADR-0005](0005-waves-and-serial-lanes.md) | Wave branches and serial lanes | agent | superseded by ADR-0007 |
| [ADR-0006](0006-separate-agent-identities.md) | Separate GitHub identities for agents and the gate | maintainer | proposed |
| [ADR-0007](0007-swarm-operating-model.md) | Swarm operating model at scale | agent | accepted |
| [ADR-0008](0008-docs-graph-v2.md) | Documentation as a checked graph, v2 | agent | accepted |
| [ADR-0009](0009-review-gate-v2.md) | Review gate and governance, v2 | maintainer | proposed |
| [ADR-0010](0010-product-scope-and-platforms.md) | Product scope and platforms | maintainer | superseded by ADR-0020 |
| [ADR-0011](0011-licence-and-dependency-licences.md) | Licence and dependency licences | maintainer | accepted |
| [ADR-0012](0012-security-and-privacy.md) | Security and privacy | maintainer | superseded by ADR-0021 |
| [ADR-0013](0013-distribution-and-compatibility.md) | Distribution and compatibility | maintainer | superseded by ADR-0026 |
| [ADR-0014](0014-architecture.md) | Architecture: one process per PC over QUIC | agent | accepted |
| [ADR-0015](0015-agent-control-over-mcp.md) | Agent control over MCP | maintainer | superseded by ADR-0017 |
| [ADR-0016](0016-bundled-font-licences.md) | Bundled font licences | maintainer | accepted |
| [ADR-0017](0017-agent-control-in-alpha.md) | Agent control over MCP, in the alpha | maintainer | superseded by ADR-0018 |
| [ADR-0018](0018-agents-bound-to-launcher.md) | Agent control over MCP: agents bound to their launcher | maintainer | superseded by ADR-0019 |
| [ADR-0019](0019-agent-clipboard-and-files.md) | Agent control over MCP: clipboard and files | maintainer | superseded by ADR-0022 |
| [ADR-0020](0020-files-on-the-shared-clipboard.md) | Product scope: files on the shared clipboard | maintainer | superseded by ADR-0023 |
| [ADR-0021](0021-updates-from-github-releases.md) | Security and privacy: updates from the repo's releases | maintainer | superseded by ADR-0027 |
| [ADR-0022](0022-agent-regions-and-windows.md) | Agent control over MCP: regions and windows | maintainer | superseded by ADR-0024 |
| [ADR-0023](0023-macos-support.md) | Product scope and platforms: macOS | maintainer | superseded by ADR-0028 |
| [ADR-0024](0024-network-agents.md) | Agent control over MCP: agents on other machines on the LAN | maintainer | superseded by ADR-0025 |
| [ADR-0025](0025-agent-window-capture-and-focus.md) | Agent control over MCP: window capture and focus | maintainer | accepted |
| [ADR-0026](0026-mac-release-file.md) | Distribution and compatibility: the Mac release file | maintainer | superseded by ADR-0029 |
| [ADR-0027](0027-mac-updates.md) | Security and privacy: updates from the repo's releases, macOS | maintainer | superseded by ADR-0030 |
| [ADR-0028](0028-macos-preview-download.md) | Product scope and platforms: macOS, with a preview download | maintainer | accepted |
| [ADR-0029](0029-mac-release-file-preview.md) | Distribution and compatibility: the Mac release file, as a preview | maintainer | accepted |
| [ADR-0030](0030-secure-desktop-helper.md) | Security and privacy: the Windows secure-desktop helper | maintainer | accepted |
| [ADR-0031](0031-one-shared-pointer.md) | One shared pointer: every PC's input drives the active PC | agent | superseded by ADR-0032 |
| [ADR-0032](0032-shared-pointer-joining-again.md) | One shared pointer: a PC sent home by itself joins again at a press | agent | accepted |
<!-- @generated end adr-index -->
