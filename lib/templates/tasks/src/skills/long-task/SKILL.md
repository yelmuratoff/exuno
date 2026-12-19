---
name: long-task
description: Large implementation plans, unattended execution and recovery across context resets with exuno task. Use by default when the work may span sessions, for "доведи до конца сам", a large approved migration, /long-task or resuming an .agent-work task bundle. Skip planning-only requests, standalone fixes and explicit inline execution.
---

# Long task

Run a large change through a supervised bundle. The user approves the plan and later the push. If you are a worker or reviewer assigned a single step by the runner, do only the assigned work and return your report. Leave orchestration to the parent.

Start with `exuno task status`. For an existing task follow **Recovery** below. For a new task check that `exuno task --help` lists `supervise`, `run` and `publish`. If either is missing, report that this installation needs an update. Keep the approved work intact. Never silently substitute manual execution.

## 1. Plan inside a bundle

1. Confirm the goal and acceptance tests. Work in a trusted, clean checkout with a commit. Isolate unrelated edits in a separate worktree. The runner commits all task changes outside its ignored bundle.
2. Run `exuno task init --slug <slug> --verify "<project checks>"`. Choose noninteractive checks that finish within the verification timeout (3600 seconds by default). Pass the exact directory printed by `init` as `--bundle <bundle path>` on every later call.
3. Switch to the proposed feature branch. Check that both the index and working tree are clean. Run `exuno task supervise --bundle <bundle path> --host claude --budget-cents <total cents>` for Claude Code. For Codex use `--host codex --budget-cents 0` only with explicit permission for uncapped subscription use. On macOS add `--launch-agent` to `supervise` for approved recovery with the installed service. When `exuno task --help` lists `--builder-model`, choose a model for each role in the same call. Without these options every call runs on the host's default model, usually the one the user's sessions run on. Follow the user's model choices first. When `.ai/exuno.yaml` sets `tasks.models`, those models apply on their own and a flag overrides them, so pass only the roles the user wants changed. Otherwise pass `--builder-model` and `--reviewer-model` with the host's mid-tier model when the plan will give each task complete instructions, and leave `--final-review-model` unset so the whole-branch review stays on the default model. Keep the default for tasks that need design decisions or debugging. The value `default` returns a role to the host's default model. When `exuno task --help` lists `--web-research` and the tasks depend on outside libraries, tools or APIs, propose `--web-research on`. Builders can then search for an error, the official documentation and issue trackers instead of retrying blind. Reviewers stay offline. Leave it off when the user does not want details of the code to reach a search engine. Only the CLI writes `state.json` and `journal.jsonl`.
4. Put the goal under `## Goal` in `spec.md` and describe the acceptance criteria. Prepare `plan.md` with `### Task 1: <title>`, `### Task 2: <title>` and so on. Put shared requirements in `spec.md` or before the first task heading. Each task needs its own files, checks and a passing project gate. Name the tasks it depends on so the builder and reviewer can look them up in the full plan. Choose commit-ready titles. Budget two calls per task plus a final review. Reserve room for retries and fixes. Use `supervise` to set `--max-calls` for the bundle (default 500), `--max-fixes` (15) and `--max-restarts` (5) per task and final review. Set timeouts in seconds with `--verify-timeout` and `--agent-timeout` (default 1200 for an agent call).
5. Run `exuno task submit-plan --bundle <bundle path>`.

## 2. Plan approval

Present one plan for approval. Include the goal, tasks, verification command, feature branch, one local commit per task, independent reviews, execution host, the model for each role, builder web research, total budget, limits and recovery policy. Include the separate push approval. Choose the supported host that fits the user's spending limits. A Claude run needs a positive dollar cap. A Codex run needs explicit permission to use a subscription without a dollar cap. Include automatic recovery with `--launch-agent` on macOS when the user has authorized it and the recovery service is installed.

Use prior approval when it covers the same plan and its costs. Ask only about missing authority or a changed plan. After approval, run `exuno task approve plan --bundle <bundle path>`.

## 3. Supervised execution

After approval run `exuno task run --bundle <bundle path>` immediately. The runner uses the approved host, branch, allowance and recovery setting. Respect host permissions. If Codex reports untrusted hooks, leave trust decisions to the user in `/hooks`.

An enrolled task can start through the recovery service as soon as approval is recorded. If the checkout is busy, monitor the active run. The runner dispatches a fresh builder and an independent reviewer per task. It owns verification, fixes, checkpoints and the final branch review. During `executing` and `finalizing`, monitor the active process and read the journal if it reports an error. When the host can run a command in the background and report its exit, start `run` that way and wait for the exit instead of polling `status`. Never fill in review evidence, make commits for the runner, or take over a task because it looks small. Leave builds, tests and edits in the checkout to the runner, also while the task is blocked: a change made outside it stops the next run with `tree changed outside the worker`. Continue until the runner reports a waiting phase. Check the phase even when the last child exited successfully.

## 4. Push approval

1. Confirm the whole-branch final review in `final-review.md` with specific evidence about the changed files, the passing verification and the checkpoints. For an older schema 1 bundle complete the legacy steps below first. Only proceed from `awaiting_push_approval`.
2. Inspect the branch, commits, diff and clean working tree. Show the user the destination, branch, full revision and verification result. Redact credentials. Respect an explicit instruction to leave the work local.
3. If `resume-context` directs you to `publish`, go straight to step 4. Otherwise, in Claude Code with the shipped ask rules, run `exuno task approve push --bundle <bundle path>` exactly as written. The permission prompt supplies the approval. Otherwise ask for push approval and wait for a yes before running that command. A refusal leaves the bundle waiting. Never retry by another spelling or ask twice.
4. For a supervised task run `exuno task publish --bundle <bundle path>`. It verifies the approved commit on the approved origin branch before recording `done`. Retry that command after a transient failure while approval remains valid. Only for schema 1, push the exact approved revision with `git push origin <approved-full-sha>:refs/heads/<approved-branch>`. If the branch or checked content changes, stop and recheck it before seeking fresh approval. Report the pushed branch and commit.

## Recovery

- Use the exact bundle for this session. Ignore a hook pointer to unrelated work. If the identity is unclear, inspect `exuno task status`, the goals and branch before choosing. Never guess from recency.
- Run `exuno task resume-context --bundle <bundle path>`. Read the phase, `Next:`, spec, plan and available reports. Respect the user's existing constraints. Leave terminal bundles alone.
- For an active supervised run, reconnect to the process if possible. If it has stopped and the runner already started once, run `exuno task run --bundle <bundle path>` with its existing allowance. A busy lock means another controller may be working. Never start a second writer or reset the budget. If the first launch has yet to happen, follow section 3.
- For `blocked`, read the reason. Resolve recoverable issues yourself. If only the user can help, ask. Run `exuno task resume --bundle <bundle path>` only after resolving the blocker. When fixes or restarts ran out, verification failed the same way three times, or a builder reported a blocker, read the latest `attempt-*.md` reports and the verification log in the bundle, then research the failure before you propose anything. Search for the exact error message, the official documentation, the issue tracker and the changelog of the version in use, with a research skill when the host has one. Revise the plan or the task's instructions around a documented fix or an alternative approach. When the cause lies in the environment, such as a missing tool, permission or service, change the verification or the environment with the user rather than the code. Split a task whose fixes keep turning up new findings. Raise a limit only when the evidence shows the approach is right and needs more attempts. When builder web research is off, offer `--web-research on`. For an exhausted allowance, keep the task blocked and propose the revised limit or budget. When a role keeps failing on a cheaper model, propose another model for it or `default`. Repeat `supervise` with the same host, branch and recovery setting and the revised terms, then obtain fresh plan approval before `approve plan` and `run`. The runner accounts for prior spending and reported overruns before making additional funds available.
- A changed plan requires approval of the revision before continuing. Review the revised task list even if its numbers stayed the same. An explicit cancellation permits `exuno task abandon --bundle <bundle path> --reason "<user's request>"`. Never abandon to clear a push gate, and never abandon to restart the same plan in a new bundle, which resets the fix and restart counts without changing the approach.
- For `awaiting_push_approval`, follow section 4. A plan change or a block never approves a push.

## Legacy bundles only

Use these steps only for a pre-existing `schema_version: 1` bundle. Use its original workflow and pass the exact bundle on each call. If the task is still planning, skip `supervise`, submit the plan and wait for approval before execution. Read `handoff.md` and `progress.md` when present. Follow `Next:` to checkpoint an already finished task before taking another one. Skip completed tasks.

One round per task:

1. Run `exuno task next`. It prints the id of the task to do.
2. Note the current commit: `git rev-parse HEAD`.
3. Build the task as `plan.md` describes it, tests included. Do not commit. With subagents, give the builder the task's text from `plan.md`, what `spec.md` says about it, and this sentence word for word: `Do not commit. Leave your changes in the working tree and list every path you changed in your report.`
4. Run `exuno task verify`. It runs the bundle's verify command, prints the exit code and the path of the log under `verify/` in the bundle, and exits with the command's own code. If it fails, read the log, fix the cause, and run it again. When the same failure survives two fixes, search for the exact error, the official documentation and the issue tracker before the next attempt, and try a documented alternative instead of repeating the approach.
5. Review the change against the task and `spec.md`: read `git diff HEAD` and the new files that `git ls-files --others --exclude-standard` lists. With subagents, give the reviewer the task's text and the diff, not the builder's report and not your own conclusion. Fix what the review finds, then run `exuno task verify` again.
6. Run `exuno task done <id>`. It needs a passing verify on the working tree as it is now. After any edit since the last passing run, run verify again first.
7. Commit the task:

   ```
   exuno task checkpoint --task <id> --message "<subject in the repository's commit style>" --paths <the files and folders the task changed>
   ```

   Name files or folders, not the repository root. Nothing under `.agent-work/` is ever committed.
8. Update `handoff.md` in the bundle: the next step first, then the current state, what was tried and failed, open questions, and how to verify. A new session is shown up to its first 40 lines. Git ignores the bundle, so this edit does not undo a passing verify.

After the last task reaches `awaiting_push_approval`, finish these steps before section 4.

1. Run the whole-branch final review: read everything the task changed on this branch against `spec.md` and `plan.md`, through one fresh reviewer subagent when the host has subagents and yourself when it has none, save the verdict and the findings to `final-review.md` in the bundle as soon as the review ends, then fix the findings.
2. Run the verify command yourself. `exuno task verify` exits 3 in this phase. `exuno task resume-context` prints the command, and `state.json` in the bundle holds it as `verify_command`. Read that file, never write it.
3. If the fixes changed files, commit them with `exuno task checkpoint --task <id of the last task> --message "<subject>" --paths <the changed paths>`.

If only the user can unblock a legacy task, run `exuno task block --bundle <bundle path> --reason "<need>"` before asking. Resume after their answer.
