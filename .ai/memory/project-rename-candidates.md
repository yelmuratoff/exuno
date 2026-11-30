---
name: project-rename-candidates
description: "agentsync → exuno rename SHIPPED in 0.45.0 (2026-10-07, PR #46); what stays legacy until 1.0; rejected names"
metadata:
  node_type: memory
  type: project
  originSessionId: 1febbf78-3aff-4f55-9be1-6fad42193e25
  modified: 2026-10-07T19:40:17.196Z
---

The CLI is **exuno** since 0.45.0 (released 2026-10-07, squash PR #46 → 95b1395; repo yelmuratoff/exuno, renamed from agent_sync, GitHub redirects the old URL).

- Old names stay readable until 1.0: `agentsync` command (install.sh link; a binary run as `agentsync` names itself so in `version`, the migration notice and update banner), `AGENTSYNC_*`, `.ai/agent_sync.yaml`, `agentsync_version`, `metadata.agentsync-*`, AGENTSYNC hook blocks. Every release until 1.0 must also publish `agentsync-<target>` archives (`legacy-assets.yml`, cargo-dist post-announce job) — verified on 0.45.0, and a real 0.44.2 `agentsync update` reached 0.45.0 through the redirects.
- Kept legacy on purpose until 1.0: `.claude/hooks/agentsync-guard.sh`, `.opencode/plugins/agentsync.ts` (`AgentSyncHooks`), `.agentsync-stage.*`, `.agentsync-mcp-use.lock`, virtual roots `/<agentsync>`.
- Key constraint: an installed old `agentsync update` accepts the downloaded binary only if `version` prints `agentsync v…` (`names::invoked_as`).
- 0.45.1 (PR #47): migrate warns, right after moving the config, that releases before 0.45.0 cannot read `.ai/exuno.yaml` — a 0.44 teammate otherwise just gets "run agentsync enable". Tests that put a stub on PATH must use `common::path_without_installed_engine()`, or an installed exuno shadows the stub.
- 0.45.2 (2026-10-08, PR #50): #48 migrate's follow-up hints use the invoked name (`--help` deliberately still says exuno everywhere); #49 setup-hooks rewrites older AGENTSYNC blocks in `.git/hooks` even under a foreign `core.hooksPath` (the user's `~/.config/git/hooks` dispatcher delegates to `.git/hooks`), in every hook name, creating none. The user's home `~/.ai` project is migrated to exuno (1788f59, pushed).
- Known small gaps left for later: leftovers scan reads `.git/hooks` only; never verified: fresh install via the old raw install.sh URL (curl was denied in session).
- 1.0 task: drop the fallbacks and legacy assets, rename guard/plugin paths with a migrate step.
- Rejected names (2026-10-06): harness-sync, dotai, rulecast, ruleport, agentrc, agentcast, agentweave, ruleloom, airc, onesrc, tessera, aiprism, mimeo, tutti, heddle, headwater, mainspring, regula, origo; user rejected Kazakh names (wants English/Latin).

**Why:** the rename touches config keys, env vars, install paths, and release assets that installed users depend on.

**How to apply:** keep publishing legacy assets and reading old names on every release before 1.0; releases, merges and pushes stay the maintainer's call ([[release-convention]]).
