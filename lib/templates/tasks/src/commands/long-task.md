---
description: Carry a large multi-step task to done across context resets with an exuno task bundle; the user approves only the plan and the push
argument-hint: "[the task, or the bundle to continue]"
---

<task>
$ARGUMENTS
</task>

Follow the `long-task` skill. If the skill is unavailable, use this fallback.

1. Run `exuno task status`. For an existing task use `exuno task resume-context --bundle <bundle path>` and the matching bundle's phase. Leave unrelated bundles alone. Preserve the `Next:` workflow for existing schema 1 tasks.
2. Start a new task in a trusted, clean checkout with `exuno task init --slug <slug> --verify "<project checks>"`. Pass the printed path as `--bundle <bundle path>` on every later call. Switch to the proposed feature branch. Check that both the index and working tree are clean. Run `exuno task supervise --bundle <bundle path> --host claude --budget-cents <total cents>` for Claude Code. For Codex use `--host codex --budget-cents 0` only with explicit permission for uncapped subscription use. On macOS add `--launch-agent` to `supervise` for approved recovery with the installed service. Fill in `spec.md` under `## Goal` and `plan.md` with `### Task <number>: <title>` headings, then run `exuno task submit-plan --bundle <bundle path>`.
3. Present the tasks, checks, feature branch, local commits, execution host, total budget, recovery policy and separate push approval as one plan. After the user's approval run `exuno task approve plan --bundle <bundle path>`.
4. Start or restart `exuno task run --bundle <bundle path>`. Respect the runner lock and existing allowance. Let the runner handle builders, independent reviewers, verification, fixes, checkpoints and finalization.
5. If blocked, resolve the cause before `exuno task resume --bundle <bundle path>`. When fixes ran out, the same verification failure repeated, or a builder reported a blocker, read the latest `attempt-*.md` reports and research the failure online before proposing higher limits. Leave builds, tests and edits in the checkout to the runner, and never restart the same plan in a new bundle to reset its counts. For a budget change follow the skill’s reapproval steps while blocked. A changed plan requires renewed approval. Only at `awaiting_push_approval`, inspect the final review, checks, branch, commits and clean tree. Respect any instruction to keep the result local. If `resume-context` already directs you to `publish`, use that command without repeating approval. Otherwise present the origin, branch and full revision and run `exuno task approve push --bundle <bundle path>` exactly so in Claude Code with the shipped ask rules, where the permission prompt is the user's approval. Otherwise ask the user and wait for a yes first. If refused, stop. For a supervised task run `exuno task publish --bundle <bundle path>`. It verifies the approved commit on the approved origin branch before recording `done`. Retry that command after a transient failure while approval remains valid. Only for schema 1, push the exact approved revision with `git push origin <approved-full-sha>:refs/heads/<approved-branch>`.
