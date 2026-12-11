---
name: long-task
description: Carry a planned multi-step change to done across context resets with exuno task, with the user approving only the plan and the push. Use when the user asks for a long task by name, runs /long-task, or asks to continue a task from its .agent-work bundle, and on your own judgement when a plan is too large to finish in one session.
---

# Long task

A long task is a planned change too large to finish before the context is reset. `exuno task` keeps its state in a bundle, a folder under `.agent-work/` in the repository, so a new session can pick the work up where the last one stopped. The user approves two things: the plan and the push. Everything between them you do without asking.

Start this workflow when the user asks for it: by name, through `/long-task`, or by asking to continue a task from its bundle. You may also start it on your own judgement, for a plan you think is too large to finish in one session. When you start without being asked, tell the user in one line that you are starting a long task and why, then go on. The plan still waits for the user's approval.

Run `exuno task status` first.

- If it fails with `Unknown command: task`, the installed `exuno` is too old. Tell the user to update it, and stop.
- If it prints `no active bundles`, the repository has no task yet. That is fine for a new task.

Then pick the entry point:

- **A new task.** Go to section 1.
- **A plan the user already approved in this conversation.** Create the bundle as in section 1, step 2, write the agreed text into `spec.md` and `plan.md`, run `exuno task submit-plan` and `exuno task approve plan`, and switch to a work branch if you are on `main` or `master`. Then go to section 3. Ask for approval again only if the plan changed after the user approved it.
- **A bundle that already exists.** Go to "After a context reset".

`exuno task init` prints the path of the bundle. Pass it as `--bundle <bundle path>` on every later call, so a second bundle in the same repository is never picked by mistake. `exuno task resume-context` repeats the path on its `Task bundle:` line.

## 1. Plan inside a bundle

1. Agree with the user on what the change must do and how to tell that it is done. Ask now what you need to know. After the plan is approved you work without asking.
2. Create the bundle:

   ```
   exuno task init --slug <lowercase-words-with-hyphens> --verify "<the project's test and lint command>"
   ```

   The verify command must run without prompts. `exuno task verify` stops it after 1200 seconds unless you pass `--timeout <seconds>`. On Windows it must be one line.
3. Fill in `spec.md` in the bundle. Keep the `## Goal` heading and put the goal under it in one or two sentences: `exuno task resume-context` prints that text after a reset. Below it, list what must be true when the work is done.
4. Write `plan.md` in the bundle with one heading per task, in the order you will do them:

   ```
   ### Task 1: <title>
   ### Task 2: <title>
   ```

   Use plain numbers as task ids. Under each heading say which files change, what to test, and how to check the result. Each task must leave the verify command passing, because each one ends in its own commit.
5. Run `exuno task submit-plan`. It reads the task headings from `plan.md` and moves the bundle to `awaiting_plan_approval`.

## 2. Plan approval

1. Show the user the goal, the list of tasks, and the verify command. Say that every task ends in its own commit and that nothing is pushed without a second approval.
2. Wait for the answer. Run `exuno task approve plan` only after the user says yes.
3. If the user wants changes, edit `plan.md` and show it again. `approve plan` reads the file as it is at that moment, so you do not submit it a second time.
4. If the current branch is `main` or `master`, switch to a work branch before the first task. `exuno task checkpoint` refuses to commit on those two.

## 3. Execution loop

From here until every task is done, keep working without asking the user. When the hooks are in place, the Stop hook holds the turn open while the bundle is `executing`, and lets it end at plan approval, at push approval, and when the bundle is `blocked`.

Who builds and who reviews depends on the host:

- **The host has subagents.** Use them. One fresh subagent builds each task, and another fresh subagent reviews it, never the one that built it. You run every `exuno task` command yourself, and you decide what gets fixed.
- **The host has no subagents, or they are turned off.** Build and review each task yourself.

One round per task:

1. Run `exuno task next`. It prints the id of the task to do.
2. Note the current commit: `git rev-parse HEAD`.
3. Build the task as `plan.md` describes it, tests included. Do not commit. With subagents, give the builder the task's text from `plan.md`, what `spec.md` says about it, and this sentence word for word: `Do not commit. Leave your changes in the working tree and list every path you changed in your report.`
4. Run `exuno task verify`. It runs the bundle's verify command, prints the exit code and the path of the log under `verify/` in the bundle, and exits with the command's own code. If it fails, read the log, fix the cause, and run it again.
5. Review the change against the task and `spec.md`: read `git diff HEAD` and the new files that `git ls-files --others --exclude-standard` lists. With subagents, give the reviewer the task's text and the diff, not the builder's report and not your own conclusion. Fix what the review finds, then run `exuno task verify` again.
6. Run `exuno task done <id>`. It needs a passing verify on the working tree as it is now. After any edit since the last passing run, run verify again first.
7. Commit the task:

   ```
   exuno task checkpoint --task <id> --message "<subject in the repository's commit style>" --paths <the files and folders the task changed>
   ```

   Name files or folders, not the repository root. Nothing under `.agent-work/` is ever committed.
8. Update `handoff.md` in the bundle: the next step first, then the current state, what was tried and failed, open questions, and how to verify. A new session is shown up to its first 40 lines. Git ignores the bundle, so this edit does not undo a passing verify.

Then start the next round. The last `exuno task done` moves the bundle to `awaiting_push_approval`. Checkpoint that task as usual, then go to section 4.

## 4. Push approval

The bundle is now in `awaiting_push_approval`. `exuno task resume-context` names these steps on its `Next:` line too.

1. Run the whole-branch final review: read everything the task changed on this branch against `spec.md` and `plan.md`, through one fresh reviewer subagent when the host has subagents and yourself when it has none, save the verdict and the findings to `final-review.md` in the bundle as soon as the review ends, then fix the findings.
2. Run the verify command yourself. `exuno task verify` exits 3 in this phase. `exuno task resume-context` prints the command, and `state.json` in the bundle holds it as `verify_command`. Read that file, never write it.
3. If the fixes changed files, commit them with `exuno task checkpoint --task <id of the last task> --message "<subject>" --paths <the changed paths>`.
4. Check that `git status --short` lists nothing you still mean to commit.
5. Tell the user the branch, the commits, and the passing verify run.
6. Get the user's approval. How depends on the host:
   - **Claude Code, when `permissions.ask` in the project's or the user's `.claude/settings.json` lists `exuno task approve push`.** Those rules come with `tasks.enabled`. Do not ask in the conversation. Run `exuno task approve push --bundle <bundle path>` through the shell tool. Claude Code asks the user to allow the command, and the answer to that prompt is the approval. Write the command exactly so, starting with the words `exuno task approve push`: no path in front of `exuno`, no variable, no wrapper. The rule reads the command as text and does not see another spelling.
   - **Codex, any other host, and Claude Code without those rules.** Ask the user in the conversation whether to push, and wait. Run `exuno task approve push --bundle <bundle path>` only after a yes.
7. If the command was refused, or the user said no, stop here. Do not run it again, in another spelling or by any other route. Leave the bundle in `awaiting_push_approval`, tell the user that the task waits for the push approval and that they can run `exuno task approve push` themselves, and do what they ask instead.
8. After the approval, push the branch and report what was pushed. The bundle stays under `.agent-work/`, which git ignores.

Run `exuno task abandon --reason "<why>"` only when the user says to drop the task.

## After a context reset

A session that starts, resumes, or has its context compacted gets a note from the SessionStart hook: the state of the task, or one line that names the active task.

1. Run `exuno task resume-context`. It prints the bundle path, the goal, the phase, the current task, the last verify run, up to the first 40 lines of `handoff.md`, and a `Next:` line.
2. Read `spec.md`, `plan.md` and `handoff.md` in the bundle.
3. Do what the `Next:` line says, and carry on from the matching section above.

The note after a compaction opens with "If this session was working on the task below". If this session was doing something else, leave the task alone.

## Blocked on the user

When only the user can unblock the work (a missing secret, a decision the plan did not settle, access you do not have):

1. Run `exuno task block --reason "<what you need>"`. Do this before you ask, so the Stop hook lets the turn end.
2. Ask the user.
3. After the answer, run `exuno task resume` and carry on.

Do not block for something you can find out yourself.

## Changing the plan

`plan.md` is approved as a whole. If it changes after approval, the next command exits 3 with `plan.md changed since approval; ask the user to approve it again`, and the bundle is back in `awaiting_plan_approval`. Show the user what changed and why, once, and run `exuno task approve plan` after a yes. Tasks that are done stay done. If no task is left afterwards, the bundle goes straight to `awaiting_push_approval`.

## Exit codes

| Code | Meaning | What to do |
| --- | --- | --- |
| 1 | Internal error, or `state.json` cannot be read | Stop and show the user the message. Do not repair `state.json` by hand. |
| 2 | Usage error | Fix the command line. `exuno task --help` lists every command. |
| 3 | The command does not fit the phase | Run `exuno task resume-context` and follow its `Next:` line. If `checkpoint` refused `main`, `master` or a detached HEAD, switch to a work branch and run it again. |
| 4 | The lock is busy, or the state changed under the command | Another `exuno task` call was running. Run the command again. |
| 5 | Proof missing | `done` found no passing verify for the working tree as it is, or `verify` saw the tree change while it ran. Run `exuno task verify` again, then `done`. |
| 6 | No bundle found | Pass `--bundle <bundle path>`, or start a task with section 1. |

`exuno task verify` exits with the verify command's own code, and with 124 when the command ran longer than the timeout. For a slow suite pass `--timeout <seconds>`.

## When the hooks are not in place

The three hooks come with `tasks.enabled: true` in `exuno.yaml` and an `exuno sync`, for Claude Code and Codex. Codex runs them only after the user has reviewed and trusted them with `/hooks`, and until then it skips them without an error. On another host, before that sync, or before that trust, the workflow still works, with these differences:

- Nothing brings the task back after a reset. Run `exuno task resume-context` at the start of every session.
- Nothing asks for a handoff note when the context fills up. Update `handoff.md` after every `done`.
- Nothing holds the turn open. Before you end a turn, run `exuno task status`. If the phase is `executing`, keep going.
- Nothing checks a push. Do not run `git push` before `exuno task approve push`.
- Nothing asks the user about `exuno task approve push`. Ask in the conversation and wait for a yes before you run it, as section 4, step 6 says for a host without the ask rules.

## Gotchas

- Only `exuno task` writes `state.json` and `journal.jsonl`. Read them if you need to. Never edit them.
- A commit made outside `checkpoint`, by a subagent or by habit, leaves `checkpoint` with nothing to commit: it records the current commit and makes none of its own. If that happened, run `git reset --soft <the commit you noted in step 2>`. The changes come back as uncommitted and `checkpoint` can commit them. If `exuno task done` then reports that proof is missing, run `exuno task verify` again.
- While a task is executing, waits for push approval, or waits for a changed plan to be approved again, the PreToolUse hook answers a `git push`: Claude Code asks the user, Codex refuses the command. `git -C <repository> push` counts too, and so does a task blocked in one of those phases: neither `block` nor a plan change approves a push. Do not try the push again in another form. Finish section 4 instead.
- On Codex the hook also refuses a command that only mentions a push, such as `echo "git push"` or a commit message with those words. Reword the command.
- When the context is nearly full, the Stop hook asks you to update `handoff.md`. Do it and carry on. It does not end the task.
