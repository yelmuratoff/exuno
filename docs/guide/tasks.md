# Long tasks

A long task is a planned change that takes an agent more than one context window: many steps, tests after each one, a commit per step, and a push at the end. `exuno task` keeps the state of such a task in a bundle, a folder under `.agent-work/` in your repository, so a new session picks the work up where the last one stopped. The workflow calls for your approval of the plan and the push. In Codex, the agent can record push approval without your consent. If the task enters `blocked`, check `exuno task status` for the reason. Increasing the budget or changing the plan requires another plan approval.

The feature is off by default. Turned on, `exuno sync` gives Claude Code and Codex a skill, a command and three hooks that make the agent follow the workflow. The `exuno task` command itself works without them; see the [command reference](commands.md#task).

## Turning it on

Add this to `.ai/exuno.yaml` and run `exuno sync`:

```yaml
tasks:
  enabled: true
```

Sync then ships:

| | Claude Code | Codex |
| --- | --- | --- |
| The `long-task` skill | `.claude/skills/long-task/` | `.agents/skills/long-task/` |
| The `long-task` command | `.claude/commands/long-task.md` | `.agents/skills/command-long-task/` |
| Three hooks | in `.claude/settings.json` | in `.codex/hooks.json` |
| Ask rules for `exuno task approve push` | in `.claude/settings.json` | none |

No other tool gets any of it. Nothing is copied into `.ai/src/`.

The hooks and the ask rules join what your settings or hooks source already holds: your own hooks and rules stay, in front of the shipped ones. For that the source must be plain JSON. When it has comments, sync stops and names the file that source feeds.

Codex needs one more step from you. It loads a project's hooks only in a project you trust, and it skips a hook until you have reviewed and trusted it. After the first sync with the feature on, and after any exuno update that changes a hook entry, open `/hooks` in Codex and trust the three hooks. Until then Codex skips them without an error.

The ask rules are for Claude Code only, for its `Bash` and its `PowerShell` tool. Codex has an experimental rule file of its own, `.codex/rules/*.rules`, that can prompt before a command. Exuno does not write it.

If you run exuno in your home folder to manage your personal config, the same key puts the hooks and the ask rules into the `.claude/settings.json` and `.codex/hooks.json` of your home folder, so they run in every repository you open. They say nothing and change nothing in a repository without a task. The skill and the command become personal ones.

To turn the feature off, set `enabled: false` or delete the block, and run `exuno sync`. The skill, the command, the hooks and the ask rules are removed, and the two files are back to what a project without the key gets. Bundles under `.agent-work/` are yours and stay. One exception: in a settings file owned by key, which is what a personal config has, sync owns `hooks.PreToolUse`, `hooks.SessionStart`, `hooks.Stop` and `permissions.ask` while the feature is on, and values the app wrote under those four keys while the feature was on are not restored. Keep your own hooks and ask rules in the settings source.

## Running a task

In Claude Code type `/long-task` and say what you want done. In Codex, ask the agent to use the `long-task` skill. The agent then:

1. Creates a bundle with `exuno task init`, selects the [execution host, budget and recovery settings](#supervised-execution), and writes `spec.md` and `plan.md` with one `### Task <number>: <title>` heading per step.
2. Shows you the plan and waits. This is the first approval.
3. Starts `exuno task run` on a clean feature branch. The runner assigns a builder and a separate reviewer to each task, runs the agreed checks and commits each completed step.
4. Checks the final branch review, verification results and commits, then follows the host-specific push instructions below.

Put shared requirements in `spec.md` or before the first task in `plan.md`. Name any dependencies in the task that needs them. Each builder and reviewer gets the full spec, the plan introduction, the assigned task and the path to the full plan. Plain text after the last task heading belongs to that task.

If a non-task heading appears at or above the preceding task's heading level, the runner sends the full plan to everyone. Final review and fixes from that review always use the full plan.

How you give the second approval depends on the host:

- **Claude Code.** The agent does not ask in the conversation. It runs `exuno task approve push`, and Claude Code asks you to allow that command. Allow it to let the push go. Deny it and the branch stays local. Claude Code asks about a command that matches an ask rule in every permission mode, `bypassPermissions` and `auto` included, and before any allow rule. In `dontAsk` mode it denies the command instead. A refusal leaves the branch local.
- **Codex.** The skill instructs the agent to ask in the conversation and wait for a yes. Codex provides no separate confirmation here. An agent with shell access and Git credentials can run both `exuno task approve push` and `exuno task publish` without your consent. If you require independent authorization, withhold write credentials from the agent and publish from a separate trusted environment.

For supervised tasks, `exuno task approve push` binds the approval to the reviewed SHA, feature branch and origin. The agent runs `exuno task publish --bundle DIR` to push and confirm the remote revision. If confirmation fails, the task stays open. Retry `publish` with the same approval after restoring access. A change to the target requires fresh approval.

After a new session, a resume or a compaction, the agent is given the state of the task and carries on. `exuno task status` shows where a task stands at any time. To pick a task up yourself in a fresh session, say "continue the task" or run `/long-task` again.

The agent may also start a long task on its own, when it judges a plan too large to finish in one session. It tells you so in one line, and the plan still waits for your approval.

## Supervised execution

Start in a trusted repository with a clean feature branch and at least one commit. Use a separate working tree for unrelated edits. The runner commits all changes made during a task outside the ignored bundle directory. The verification command and Git hooks execute with your account's permissions. Review them before approving the plan.

Use the directory printed by `exuno task init` as `DIR`. On a clean feature branch run `exuno task supervise --bundle DIR --host claude --budget-cents 500` before submitting the plan. This selects schema 2 for this bundle. Older bundles retain their original workflow. Include the host, budget and recovery choice in the plan approval.

After approval, `exuno task run --bundle DIR` starts a run with a total allowance of five US dollars. Each call reserves its share before launch. A missing cost report consumes that reservation. Codex requires `--host codex --budget-cents 0` and explicit permission to use a subscription without a dollar limit. Zero does not mean free. Each unfinished task needs at least two calls, plus one final review for the branch. A revised plan reopens completed tasks whose scope changed. Approval checks the remaining call allowance. Use `task supervise` to set limits for one bundle. Both hosts use the same defaults.

| Option | Default | Scope |
| --- | ---: | --- |
| `--max-calls` | 500 | All agent calls in the bundle, including retries and fixes |
| `--max-fixes` | 15 | Fixes per task, with a separate allowance for final review |
| `--max-restarts` | 5 | Restarts per task, with a separate allowance for final review |
| `--verify-timeout` | 3600 | Seconds per supervised verification |
| `--agent-timeout` | 1200 | Seconds per agent call |

To set defaults for new bundles, add `limits` under `tasks` in the project's `.ai/exuno.yaml`. For example, this project allows 300 calls and up to 30 minutes per agent call.

```yaml
tasks:
  limits:
    max_calls: 300
    max_fixes: 15
    max_restarts: 5
    verify_timeout: 3600
    agent_timeout: 1800
```

The first `task supervise` reads the project settings. Command flags override them. Exuno stores the resulting limits in the bundle and shows them at plan submission. Changing the project file later leaves those limits in place, including during automatic recovery.

Use whole numbers. Set fixes or restarts to zero to disable them. Call limits and timeouts must be positive. For example, to cap a Codex bundle at 300 calls and allow 10 fixes per task, run `exuno task supervise --bundle DIR --host codex --budget-cents 0 --max-calls 300 --max-fixes 10`.

While a supervised task awaits plan approval or is blocked during execution or final review, repeat `supervise` with the same host, budget, branch and recovery setting and the limits you want to change. Omitted limits keep their values. Check `exuno task resume-context --bundle DIR` and obtain fresh plan approval. Changing limits preserves spending and step counters. Existing bundles without stored limits use the defaults on their next run.

By default every agent call runs on the host's own default model, usually the one your sessions use. To run a role on a different model, name it in `supervise`.

| Option | Role |
| --- | --- |
| `--builder-model` | Builds each task and applies fixes, including fixes after the final review |
| `--reviewer-model` | Reviews each task |
| `--final-review-model` | Reviews the whole branch in `finalizing` |

The name goes to the host unchanged, as `claude --model` or `codex exec --model`, so use a name that host accepts. Without project defaults, a role you leave out of the first `supervise` stays on the host default. For example, `exuno task supervise --bundle DIR --host claude --budget-cents 500 --builder-model sonnet --reviewer-model sonnet` builds and reviews each task on Sonnet and leaves the final review on the default model. A cheaper model can need more calls for the same task, so keep room in `--max-calls` and `--max-fixes`.

Project defaults go under `tasks.models` with the keys `builder`, `reviewer` and `final_review`. They follow the same rules as limits. The first `supervise` reads them, flags override them, the bundle stores the result, and the plan summary shows it. Changing a model later needs the same repeat of `supervise` and a fresh plan approval. In that repeat a role you leave out keeps its model. To return a role to the host default, pass `default` as its model, for example `--reviewer-model default`. The same value under `tasks.models` leaves that role on the host default.

```yaml
tasks:
  models:
    builder: sonnet
    reviewer: sonnet
```

Agent calls have no web access by default. Pass `--web-research on` to `supervise` to let builders search and read the web: Claude gets `WebSearch` and `WebFetch`, and Codex gets live web search while its commands stay offline. The builder's instructions then tell it to look up an error it cannot explain from the repository in the official documentation, the issue tracker and the changelog, and to list the pages it relied on in its report. Reviewers stay offline. Search queries and fetched addresses leave your machine and can describe your code, so turn this on only where that is acceptable. A page the builder reads can also try to steer it. The offline review of each task and your push approval still stand between such a change and the branch you publish. The setting is part of plan approval. In a repeat of `supervise` it keeps its value unless you pass `--web-research off` or `on`.

Each fix tells the builder its number, the fix limit and which `attempt-*.md` reports belong to its task, so a fresh session can see what failed before and change the approach instead of repeating it.

The runner also stops a step whose fixes keep failing the same way. It compares each failed verification with the previous one by the error and failure lines of the log and the lines next to them, up to a blank line or another test's status line, ignoring line numbers, dates, times, durations and counts but not numbers inside names such as `test_parse[2]` or `login-2.spec.ts`. After the first repeat the builder is told that its last approach did not work, and the third identical failure blocks the task with the failing line in the reason. From the fourth fix on, and after a repeat, the builder runs on the `--final-review-model`, or on the host default when that role has no model. A builder can also stop the step itself: a report that starts with the line `BLOCKED` says the work cannot be finished by changing the repository, for example because the environment lacks a tool, a permission or a service, and the runner blocks the task with the builder's reason instead of sending another fix. Fixes that fail in different ways still run until `--max-fixes`. When you raise that limit afterwards, the next run starts with a builder that gets the last failure or review findings, and a run without a higher limit stops again before any agent call.

When a reviewer asks for changes, the next review of that task gets the earlier findings. It approves once they are resolved and the fixes broke nothing, and it raises a new finding only for a regression from the fixes or for a defect that breaks the acceptance criteria. Other defects are left to the final review, which reads the whole branch again.

Each task has a builder and a separate reviewer. The runner verifies the working tree and requires the reviewer to cite a changed path and a concrete observation. Inspect this evidence when assessing the review. In `finalizing` another reviewer checks the entire branch. The runner stops at `awaiting_push_approval` and never pushes. A change to the checked files invalidates approval. Inspect `journal.jsonl`, the attempt reports and `final-review.md` inside the bundle.

On macOS, adding `--launch-agent` to `supervise` makes plan approval register this job in `~/.exuno/task-runs`. A user LaunchAgent must invoke `exuno task recover` periodically. Registration alone does not install a service. Recovery only considers enrolled, approved, active jobs. It skips a busy working tree and waits for a surviving child to exit. If a run stops for user input, inspect the reason before running `exuno task resume --bundle DIR`. To restart a foreground run, use `exuno task run --bundle DIR` with its existing budget. The `com.exuno.task-recovery` service requests a local notification when recovered work blocks or needs push approval. For an exhausted budget, repeat `supervise` while blocked with a higher total and otherwise identical settings. Obtain fresh plan approval. Enrolled jobs can restart immediately. Earlier spending and reported overruns count against the new total. Keep the registry private. It contains paths, verification commands, approval fingerprints, session IDs and remaining allowances.

## What the hooks do

All three run `exuno task hook claude` or `exuno task hook codex`. On macOS, a home-folder sync puts `$HOME/.local/bin` first on the hook's search path so apps launched from the Dock can find a user installation. Project hooks inherit the host's search path. The command reads the hook's input, answers for that host, and exits 0 whatever it finds.

| Hook | When it runs | What it does |
| --- | --- | --- |
| SessionStart | A session starts, resumes, is cleared, is compacted, or is forked | Hands the agent the state of the active task, or one line that names it |
| PreToolUse | Before a shell command (`Bash` and `PowerShell` on Claude Code, `Bash` on Codex) | Looks for a `git push`. While a task is executing, waits for push approval, or waits for you to approve a changed plan, both hosts refuse direct pushes for supervised tasks. For legacy bundles Claude Code asks and Codex refuses. A task blocked in one of those phases keeps the check until it is resumed and finished, or abandoned |
| Stop | The agent is about to end its turn | Holds the owning session during execution and finalization for up to three stops without a state change. On Claude Code it lets the session wait for a background agent, `exuno task verify` or `exuno task run`, and holds only once while another background command runs. It releases at either approval and while blocked. Supervised children return directly to the runner |

With no bundle in the repository, the hooks say nothing and change nothing.

## Your own skill or command

A skill or a command named `long-task` in your own source (`.ai/src/skills/`, `.ai/src/commands/`) ships instead of the built-in one, to every tool as your other skills and commands do. The hooks stay the same. `exuno task resume-context` sends the agent to "section 4, step 1" of the skill for the final review, so keep that step where it is if you write your own.

## Per tool

Which file takes the hooks is set in the tool's YAML:

```yaml
targets:
  tasks:
    wiring: settings   # or: hooks
```

Claude Code ships with `settings`, Codex with `hooks`. A tool without the key gets nothing. To leave one tool out while the feature is on, put this in `.ai/src/tools/<tool>.yaml`:

```yaml
targets:
  tasks:
    enabled: false
```

With the feature on, sync stops with a message that names the tool when `wiring` has another value, when it is set on a tool exuno ships no task hooks for, or when it is `settings` on a tool whose settings file is composed with its MCP servers.

`exuno adopt` refuses `.claude/settings.json` and `.codex/hooks.json` while the feature is on, because copying the live file back would copy the task hooks into your source. Edit the source instead. When you have no source of your own yet, the refusal names the `exuno customize` command that creates one. In a settings file owned by key, adopt copies changed keys back as before and refuses only when the change is under `hooks.PreToolUse`, `hooks.SessionStart`, `hooks.Stop` or `permissions.ask`. After you turn the feature off, adopt keeps refusing the two files until a sync has taken the hooks out.

## Every machine needs a current exuno

The hooks call `exuno` by name, so every machine that opens the project in Claude Code or Codex needs an `exuno` with the `task` command on `PATH`. `exuno task --help` shows whether yours has it.

- With an older `exuno`, each hook fails with `Unknown command: task`.
- With no `exuno` on `PATH`, the shell reports that the command was not found.

Claude Code shows a "hook failed" notice with the hook's error and lets the call go on. So nothing is blocked there, and nothing works either: no state after a reset, no push check, no hold at the end of a turn. Codex's documentation does not say what Codex does with a hook that fails this way.

Update or install `exuno` to fix it. To stop the errors for everyone until then, set `tasks.enabled: false` and sync. If your project commits its outputs, this is a new requirement for teammates who never ran `exuno` themselves.

## Known limits

- The gates are advice to the agent, not a lock. They act on what the agent runs through the host's shell tool.
- The push check reads the command line as text. These real pushes get through it: `git --git-dir <dir> push` and `git --work-tree <dir> push`; `git -c user.name="A B" push` (a quote inside a `-c` value); `git $FLAGS push`; a shell alias; a backslash line break between `git` and `push`; a `-C` value with a backslash-escaped space, or partly quoted with a space inside the quotes; a push that runs in another directory through `cd`, `env -C` or a subshell when the session's own repository has no bundle; `git subtree push`; `GIT` or `Git` in another case.
- On Codex a command that only mentions a push, such as `echo "git push"` or a commit message with those words, is refused while the push check is on, and has to be reworded. On Claude Code it costs one confirmation.
- In a `-C` value, a UNC path written with backslashes and a path like `\dir` without a drive are read as relative to the session's directory.
- Windows: when `verify` times out, `taskkill /T` can leave behind a process that had already lost its parent, or one a batch chain starts during the kill. No warning is printed.
- Windows: `cmd` cannot start in a UNC working directory and falls back to the Windows directory, so `verify` for a repository on a UNC path does not run in the repository.
- Windows: a verify command of more than one line is refused.
- A commit that succeeds just before a failed write of `state.json` is recorded on the task only when the command is run again.
- An ask rule reads the command as text. The shipped rules match a command that starts with `exuno task` and goes on to `approve push`, which is how the skill tells the agent to write it. Claude Code does not ask when the same command is written another way, such as with a full path to the binary.
- On Codex no prompt from the host stands behind the push approval. The agent asks in the conversation, and nothing checks that it did.
- Codex skips the three hooks until you have trusted them with `/hooks`. A hook entry that changes in an exuno update needs your trust again.
- A tool that shares a skills folder with Codex sees the skill and the command there. Antigravity uses `.agents/skills` too.
- `exuno skills list` shows your project's own skills and does not list `long-task`.
- The hooks and ask rules are joined by whole entry. If your source holds a shipped hook group in a changed form, with another `timeout` or with a hook of your own inside it, the shipped group is added again and the host can run `exuno task hook` twice for that event. Keep your own hooks in groups of their own.
- With the feature on, sync writes the settings or hooks file with sorted keys and two-space indent, so the first sync after you turn it on can show a large diff in that file. Turning it off brings back the copy of your source, unless `skills.hide` also writes to that file or the file is owned by key.
- A tool whose YAML sets `targets.skills.source` reads its skills from that folder only and does not get the built-in `long-task` skill.
