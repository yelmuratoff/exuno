---
description: Carry a large multi-step task to done across context resets with an exuno task bundle; the user approves only the plan and the push
argument-hint: "[the task, or the bundle to continue]"
---

<task>
$ARGUMENTS
</task>

Use the `long-task` skill and follow it from the entry point that fits the task through the push. If the skill is not available, follow these steps:

1. **Resume or start.** If you start this without being asked, tell the user in one line that you are starting a long task and why. Run `exuno task status`. If it fails with `Unknown command: task`, tell the user to update `exuno`, and stop. If a bundle exists, run `exuno task resume-context`, read `spec.md`, `plan.md` and `handoff.md` in the bundle, and do what the `Next:` line says. If none exists, agree the goal with the user, run `exuno task init --slug <lowercase-words-with-hyphens> --verify "<the project's test and lint command>"`, fill in `spec.md` (keep its `## Goal` heading) and `plan.md` (one `### Task <number>: <title>` heading per task), and run `exuno task submit-plan`. Pass `--bundle <bundle path>`, the path `init` printed, on every later call.
2. **Plan gate.** Show the user the goal, the tasks and the verify command, and wait. After a yes, run `exuno task approve plan`. If you are on `main` or `master`, switch to a work branch.
3. **Loop until every task is done, without asking.** For each task: `exuno task next`; build it without committing; `exuno task verify`; review `git diff HEAD` and the new files `git status --short` lists against the task and fix what the review finds; `exuno task verify` again if anything changed; `exuno task done <id>`; `exuno task checkpoint --task <id> --message "<subject>" --paths <changed paths>`; then update `handoff.md` in the bundle, next step first. If the host has subagents, one fresh subagent builds each task and another fresh one reviews it, and you tell the builder: `Do not commit. Leave your changes in the working tree and list every path you changed in your report.` Without subagents, build and review each task yourself.
4. **Blocked on the user.** If only the user can unblock the work, run `exuno task block --reason "<what you need>"`, then ask. After the answer, run `exuno task resume`.
5. **Push gate.** Review everything the task changed on the branch against `spec.md` and `plan.md`, through one fresh reviewer subagent when the host has subagents, save the verdict to `final-review.md` in the bundle, and fix the findings. Run the verify command that `exuno task resume-context` prints, and checkpoint any fixes. Tell the user the branch, the commits and the passing run. On Claude Code, when `permissions.ask` in `.claude/settings.json` lists `exuno task approve push`, do not ask first: run `exuno task approve push --bundle <bundle path>`, written exactly so, and the permission prompt is the user's approval. On any other host, ask whether to push and run that command only after a yes. If the command is refused or the answer is no, stop, do not try it another way, and tell the user they can run it themselves. After the approval, push.
