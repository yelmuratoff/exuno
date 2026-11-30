---
name: release-convention
description: "AgentSync versions breaking changes as 0.Y.0 with a ### Breaking section; the release sequence that works"
metadata:
  node_type: memory
  type: project
  originSessionId: e107cf7c-51b1-4501-95b6-fed9751a043b
  modified: 2026-11-30T06:21:00.090Z
---

Breaking changes ship as the next 0.Y.0, with the CHANGELOG section `### Breaking` first (0.39.0, 0.40.0, 0.43.0). 1.0.0 is a stability promise nobody has decided, not the slot for breaking changes. The triage doc's "cannot ship in a minor release" means that 0.Y position.

Release sequence (0.43.0, 0.44.0 on 2026-09-29): rename `## Unreleased` to `## 0.Y.0` in its own commit (`release` refuses a dirty tree and does not rename the heading) → `printf 'y\n' | agentsync release minor --no-push` (no `--yes` flag; the prompt needs stdin) → build the new engine (`cargo build --release`) and run its `upgrade-config`, commit `chore: re-pin agentsync_version to the current engine` → push main only. The Auto Tag workflow tags main's head from the pushed VERSION and dispatches Release (cargo-dist); pushing the local tag afterwards is rejected, so re-fetch it with `git fetch -f origin refs/tags/X:refs/tags/X`.

Current flow (0.49.1, 0.50.0 on 2026-11-30): the feature PR adds `## Unreleased`; a separate `release: vX.Y.Z` PR renames it to `## X.Y.Z`, bumps VERSION, Cargo.toml, Cargo.lock, `.ai/exuno.yaml` and the `exuno_version` example in `docs/guide/configuration.md`. The `.sync-manifest` is ignored and untracked since 2026-11-30 (local outputs mode), so it stays out of the release. Squash-merge it with `--match-head-commit`; Auto Tag then tags and Release publishes the archives (26 assets for 0.50.0), no local tag needed. `gh` needs the sandbox off.

PRs merge by squash (subject = PR title + `(#N)`), which also keeps over-long commit subjects out of main. Stacked PRs after a squash conflict with main: merge main into the child with `-s ours` plus the files main alone changed, never `-X ours` (it duplicated definitions). Cleaner when the squashed tree equals the parent's tip (check `git diff --quiet <parent-tip> <squash>`): `git rebase --onto origin/main <parent-tip> <child>` moves only the child's commits. Merging the parent with `--delete-branch` closes the child PR for good (#55, 2026-10-09) — retarget the child to `main` before that merge, or open a new PR after. CI (`ci.yaml`) runs only for PRs into `main`, so a stacked child gets no tests until retargeted.

Releases, merges and pushes stay the maintainer's call.
