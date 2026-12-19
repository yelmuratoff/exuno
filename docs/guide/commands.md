# Command reference

```
exuno <command> [options]
```

Every command prints its own options and examples with `exuno <command> --help`. This page lists them all and covers the ones that need more than a line.

## All commands

| Command | Alias | What it does |
| --- | --- | --- |
| `init [dir]` | | Set up `.ai/` with starter templates, adopt existing tool config, run the first sync |
| `sync` | | Write every enabled tool's files (`--only`, `--skip`, `--profile`, `--dry-run`, `--force`, `--if-stale`, `--quiet`, `--json`, `--workspace`) |
| `check` | | Exit 0 if outputs match the source, 1 if not |
| `rollback [backup-id]` | | Restore the latest or a chosen backup (`--list`, `--dry-run`, `--force`, `--yes`) |
| `enable <tools…>` | | Turn tools on and copy their settings and hooks into `.ai/src/tools/` for editing (`--scaffold`, `--no-scaffold`, `--yes`) |
| `disable <tools…>` | | Turn tools off |
| `list` | `ls` | Show tools and their status |
| `add <kind> <name>` | | Create a `rule`, `skill`, `command`, `subagent`, or `mcp` server |
| `adopt <file>` | | Copy a hand edit in a generated file back into `.ai/src/` (`--all` for every edited file, `--dry-run`, `--yes`) |
| `customize <tool> [resource]` | | Create an override for one tool; `resource` is `tool`, `hooks`, `mcp`, or `settings` (`--full` copies the whole base, `--yes`) |
| `show <tool> [resource]` | | Print a tool's final config, after overrides (`--base` for the shipped one) |
| `diff [tool] [resource]` | | Show your overrides next to the defaults |
| `simplify [tool]` | | Remove override fields that match the defaults (`--apply`, `--yes`) |
| `resolve [tool]` | | Reconcile overrides with the defaults interactively |
| `refresh` | | Bring new shipped templates into `.ai/src/` with a three-way diff (`--only`, `--include-agents-md`, `--include-deleted`, `--review`, `--status`, `--dry-run`, `--yes`) |
| `dedupe` | | Remove source files that duplicate a parent `.ai/src/`, interactively (`--against <path>`, `--workspace`, `--yes`) |
| `migrate` | | Upgrade an older project, or print a prompt that helps an AI do it |
| `profile <cmd>` | | Manage config-home profiles: `add <name>` (`--tools`, `--adopt`), `list`, `remove <name>` (`--yes`) |
| `doctor` | | Check the setup; report drift, config warnings, cross-project notes, and how many `memory check` findings this project's agent memory holds |
| `skills list\|show\|check\|catalog` | | Inspect the project's skills and their `SKILL.md` metadata, or a skill catalog (`--profile <name>`, `--include`, `--exclude`) |
| `memory list\|check\|review\|promote\|adopt` | | Read and check the notes coding agents keep for themselves across tools and config homes, print a review brief for an agent, turn a note into a rule, or copy project notes into the [project store](configuration.md#project-memory) (`--all`, `--stale-days <n>`, `--json`, `--rule <name>`, `--dry-run`) |
| `task <cmd>` | | Carry a planned agent task across context resets: `init`, `status`, `supervise`, `run`, `recover`, `publish`, `submit-plan`, `approve plan\|push`, `next`, `verify`, `done`, `checkpoint`, `block`, `resume`, `abandon`, `resume-context`, `hook claude\|codex` (`--bundle`, `--cwd`, `--json`) |
| `mcp list\|show\|validate\|render\|use` | | Read a local MCP catalog and prepare a per-tool source, without running any server |
| `generate [context]` | `gen` | Print a prompt that drafts `.ai/src/` for your project |
| `setup-hooks` | | Install the git hooks the project's `outputs:` mode needs (`--pre-commit` in `local` mode) |
| `shell-init [zsh\|bash]` | | Print a shell hook that syncs a project when you `cd` into it |
| `export` | | Bundle `.ai/src/` and the config as `.tar.gz` or `.zip`; `--skill <name>` packages one skill (`--output`, `--dry-run`) |
| `import <src>` | | Bring in config or skills from a git remote (any ref or folder), an archive, or a folder (`--ref`, also `-b`/`--branch`) |
| `update [version]` | | Replace the binary with the latest release, or a given one (`--strict` fails when upstream changed a field you override) |
| `upgrade-config` | | Move `exuno_version` in `exuno.yaml` to the installed version |
| `release [major\|minor\|patch]` | | Bump the version, tag, and push (for maintainers; `--no-push`) |
| `version` | `-v`, `--version` | Print the version |
| `help` | `-h` | Show help |

## `init`

```bash
exuno init                              # wizard in a terminal; detection and defaults elsewhere
exuno init --tools claude,cursor        # these tools
exuno init --yes                        # accept every default
exuno init --dry-run                    # preview
```

| Option | What it does |
| --- | --- |
| `--tools <csv>` | Turn on these tools. Combined with auto-detection unless you pass `--no-detect`. |
| `--content <csv>` | What to create: `agents` (the `AGENTS.md` file), `rules`, `skills`, `commands`, `subagents` (the `agents/` folder). Default: all |
| `--no-detect` | Don't detect tools from existing folders (`.claude/`, `.cursor/`, `CLAUDE.md`, ...) |
| `--outputs <mode>` | `committed` (what `init` writes by default) or `local`; see [Team setup](team-and-automation.md#committed-or-local-outputs) |
| `--existing <action>` | `adopt` (default) copies existing tool config into `.ai/src/`; `replace` regenerates from the shipped templates |
| `--ci github` | Write a GitHub workflow that runs `exuno check`. An existing workflow is kept. |
| `--no-sync` | Skip the first sync |
| `--no-templates` | Create the folders without the shipped starter files |
| `-y`, `--yes` | Skip every prompt |
| `--dry-run` | Show what would be created |

Only the settings, hooks, and MCP files you opt into get copied into `.ai/src/`; the rest come from the shipped defaults at sync time. When `.ai/src/` already exists, `init` skips.

## `sync`

```bash
exuno sync                        # all enabled tools
exuno sync --only claude,cursor   # only these
exuno sync --skip gemini          # all but these
exuno sync --profile hub          # personal tools plus the named profile
exuno sync --dry-run              # preview, write nothing
exuno sync --force                # overwrite edited files and remove hand-added files in generated folders
exuno sync --if-stale             # do nothing unless the source changed since the last sync
exuno sync --workspace            # every .ai/ below the current folder, deepest first
exuno sync --quiet                # only warnings, errors, and the closing [DONE] line
exuno sync --json                 # one JSON summary on stdout after a successful run
```

The log goes to stderr, so `exuno sync --json > out.json` captures only the summary, and `2>&1` merges the log back in. The JSON object is the stable interface for scripts. Its fields are `dry_run`, `synced`, `total`, `skipped`, `written`, `preserved`, and `backup`; new fields may be added, but existing ones won't change. The human-readable log may change between releases.

What a sync does, step by step, is in [How sync works](how-sync-works.md).

## `rollback`

```bash
exuno rollback --list             # list backups
exuno rollback --dry-run          # preview restoring the latest one
exuno rollback <backup-id> --yes  # restore one without asking
```

See [Backups and rollback](backups-and-rollback.md) for when it refuses and how to override that.

## `add`

```bash
exuno add rule testing
exuno add skill deploy
exuno add skill slivers --category flutter/ui
exuno add mcp linear --url https://mcp.linear.app/sse
exuno add mcp github --command npx --args "-y @github/mcp-server"
```

`add mcp` writes to the shared `.ai/src/mcp.json`. It also takes `--env K=V[,K=V...]` for the server's environment. `--force` overwrites an existing file or server entry. Run `exuno sync` afterwards.

## `generate` and `migrate`

```bash
exuno generate                    # print a prompt
exuno generate | pbcopy           # copy it on macOS (xclip on Linux)
exuno generate "React + Next.js"  # with context about your stack
exuno migrate                     # print an upgrade prompt and copy it
```

`generate` is like `claude /init`, except Exuno only prints the prompt. Paste it into any chat AI (Claude, ChatGPT, Gemini), and the AI writes the `.ai/src/` files for your stack and conventions: `AGENTS.md`, rules, skills, commands, agents, and settings.

`migrate` prints a prompt for upgrading an older project; with `--legacy` and `--apply` it runs the migration steps itself. See [Migrating](migrating.md).

## `import` and `export`

```bash
exuno export                                  # ./exuno-bundle.tar.gz
exuno export -o my-config.zip                 # a ZIP
exuno export --skill my-skill                 # ./my-skill.skill, for Claude's skill upload
exuno import https://github.com/user/repo     # also user/repo, git@host:org/repo.git
exuno import https://github.com/user/repo/tree/v2/packages/app
exuno import exuno-bundle.tar.gz --dry-run
exuno import my-skill.skill
```

`import` reads a git remote (`--ref` and `--path` pick the branch and folder; private repositories use your git credentials), an archive (`.tar.gz`, `.tar`, `.tar.xz`, `.tar.bz2`, `.zip`), a skill package, or a folder. `--only rules,skills` limits what it brings in.

An imported skill replaces the project's copy entirely. If the source brings MCP servers, tool config, or skill scripts, `import` lists them under `Runs commands:` and asks before writing them; without a terminal, pass `--force`. It keeps your `exuno.yaml` unless you pass `--config`. An import that changes files is backed up first, so `exuno rollback` undoes it.

## `mcp`

`exuno mcp list`, `show`, `validate`, and `render` read JSON manifests from a local catalog you pick with `--library DIR`:

- `list` prints IDs and titles.
- `show` prints a manifest exactly as stored.
- `validate` checks one entry or the whole catalog.
- `render <id>[@variant]` prints the chosen connection as Exuno MCP source JSON.
- `use <id>[@variant] --tool SLUG` previews a per-tool source. `--apply` writes it, and `--merge --apply` adds one server to an existing per-tool file. Replacing an existing ID needs `--replace <id>`.

None of these start a server or contact an endpoint, and `use` doesn't run `sync` for you. The manifest format and the optional `library.mcp.path` setting are described in the [MCP catalog](../mcp-library.md) page. The opt-in [pilot catalog](../../catalog/mcp/README.md) has entries for Microsoft Learn, Context7, and Octocode, with their requirements and sources.

## `skills`

`exuno skills list`, `show`, and `check` inspect the project's skills; see [Skills](skills.md#inspecting-skills). `exuno skills catalog list` and `show --catalog FILE` read a catalog of external skills you maintain by hand; `--source ALIAS=LOCAL_REPO` reads metadata from a pinned commit in a local git repository. They don't fetch, install, run, or verify anything. See [skill cards](../skill-cards.md) and the [pinned example](../examples/skill-cards/pilot/catalog.tsv).

## `memory`

Coding agents keep notes for themselves between sessions, and each tool hides them in its own config home. `exuno memory list` prints them as one table: tool, project, name, type, last modified, description, and path. It reads the stores the `memory:` block of each tool's YAML declares. Claude Code and Codex ship with one, and a profile variant such as `claude-hub` is read in its own config home. Run from a profile's session, where `CLAUDE_CONFIG_DIR` points at that home, the base tool still reads its own `~/.claude`. For any other tool, add a `memory:` block to `.ai/src/tools/<tool>.yaml`; the options are in [`_TEMPLATE.yaml`](../../lib/templates/tools/_TEMPLATE.yaml).

When the project has [project memory](configuration.md#project-memory) on, its committed store, `.ai/memory/` by default, is one more row with the tool name `project`, and `check` and `review` cover it too.

By default you get this project's store plus the stores every project shares. `--all` reads every project's store. Run it from the project root, the folder that holds `.ai/`. Outside a project, including inside `.ai/` itself, it reads only the shipped tools, misses the profile homes and tools your `.ai/src/tools/` adds, and says so on stderr with the folder to run from.

`exuno memory check` reports problems that make a tool skip or misread a note: an index longer than the tool loads, a note the index doesn't list, an index link to a missing note, a note the index lists more than once, and a `type` outside the tool's list. It also flags what a note says that has stopped being true or safe: a path in inline code under your home that no longer exists, and a line shaped like a credential (reported by line number, never printed). The project store's index is built by `exuno sync`, so instead of the index checks it reports an index that no longer matches the notes. In the project store, a `[[name]]` link to a note the store doesn't hold is reported, since other tools and teammates can't follow it; a tool's own store keeps such links, as Claude Code uses them for notes not written yet. A note that copies another note, or copies a file in `.ai/src/`, is reported too; this compares text, so a lesson retold in other words is left to the review skill. With `--all` it also points out a note name found in several projects, which may belong in one shared rule in `.ai/src/`. `--stale-days <n>` adds notes last modified more than `n` days ago. It exits 1 when it reports anything.

Both commands only read. `--json` prints one JSON value on stdout for scripts.

Whether two notes contradict each other, or a note is no longer true, takes reading them, so Exuno leaves that to the agent. The built-in [`memory-review` skill](skills.md#the-built-in-exuno-skill) walks an agent through it and changes nothing without your approval. `exuno memory review` prints the same reviewer brief followed by this run's stores, findings, and notes, for an agent without skills or a scheduled `exuno memory review --all | claude -p`. Pipe it rather than pass it as an argument: the output grows with every note, and Linux caps one argument at 128 KiB. A review reads every note and checks what it can, so it costs far more than `check`: one store of 42 notes took a reviewer about five minutes.

`exuno memory promote <note> --rule <name>` writes `.ai/src/rules/<name>.md` from the note's body, for a lesson every project should follow. It refuses a name `exuno add` would refuse, an existing rule, a file that isn't a note in a store it reads, and a folder that isn't an exuno project. It never edits the note, because Exuno writes only inside the project: replace the note with a pointer to the rule yourself, then run `exuno sync`. `--dry-run` prints the rule instead of writing it.

`exuno memory adopt` copies this project's notes from each tool's store into the [project store](configuration.md#project-memory), `.ai/memory/` by default, when `memory.types` accepts their type. It leaves the index alone: run `exuno sync` afterwards to list the new notes. A note the store already holds is skipped; one whose name the store holds with other text stays out, for you to merge. Notes of other types stay with the tool. Like `promote`, it never edits a tool's store: once `.ai/memory/` is committed, delete the copies it lists so the agent does not load each note twice. `--dry-run` prints the plan. `doctor` says when there is something to adopt.

## `task`

`exuno task` carries a planned change across context resets. It keeps the state in a bundle, `.agent-work/<bundle>/` in the repository, and moves the task through its phases only by these commands: `planning`, `awaiting_plan_approval`, `executing`, `finalizing` (supervised tasks only), `awaiting_push_approval` and `done`, with `blocked` and `abandoned` beside them. An agent runs the commands; you approve the plan and the push. [Long tasks](tasks.md) describes the workflow and the opt-in that ships the skill, the command and the hooks.

| Command | What it does |
| --- | --- |
| `task init --slug <slug> --verify <command>` | Creates a bundle with a starter `spec.md` and `plan.md`, and prints its path. The slug is lowercase letters, digits and single hyphens |
| `task supervise --bundle <dir> --host claude\|codex --budget-cents <n> [--launch-agent] [--max-calls N] [--max-fixes N] [--max-restarts N] [--verify-timeout SECONDS] [--agent-timeout SECONDS] [--builder-model NAME] [--reviewer-model NAME] [--final-review-model NAME] [--web-research on\|off]` | Sets the [execution limits](tasks.md#supervised-execution), the model for each role, builder web research and the budget. Changes require plan approval |
| `task run --bundle <dir>` | Runs the approved plan on a clean feature branch. Uses the host and total budget set before plan approval. See [supervised execution](tasks.md#supervised-execution) |
| `task recover` | Resumes eligible jobs registered for recovery by this user on this machine |
| `task status` | Prints where the task stands |
| `task submit-plan` | Reads the `### Task <id>: <title>` headings from `plan.md` and waits for approval. In a supervised task each title becomes a checkpoint commit subject, so `submit-plan` and `approve plan` run the repository's `commit-msg` hook on every unfinished title and refuse a plan whose titles it rejects |
| `task approve plan` / `task approve push` | Records your approval of the plan, or of the push |
| `task publish --bundle <dir>` | Sends a supervised task’s approved revision to its approved origin branch and checks the remote before marking the task done |
| `task next` | Marks the next task in progress and prints its id |
| `task verify [--timeout <seconds>]` | Runs the bundle's verify command, keeps its log in the bundle, and exits with its status. The default timeout is 3600 seconds |
| `task done <task-id>` | Marks a task done. Needs a passing `verify` on the unchanged working tree |
| `task checkpoint --task <id> --message <subject> --paths <path>...` | Commits the named paths for a done task. Refuses on `main` and `master` |
| `task checkpoint --task <id> --message <subject>` | Gives a blocked supervised task's checkpoint a new subject after the `commit-msg` hook refused the old one. The hook must accept the new subject. `resume`, then `run`, commits the reviewed changes under it |
| `task block --reason <text>` / `task resume` | Parks a task that waits for you, and takes it up again |
| `task abandon --reason <text>` | Ends a task without a push |
| `task resume-context` | Prints what a new session needs: the bundle, the goal, the phase, the last verify run, the head of `handoff.md`, and the next step |
| `task hook claude` / `task hook codex` | Reads a host's hook input on stdin and prints that host's answer. Always exits 0 |

`--bundle <dir>` picks the bundle (default: the newest active one), `--cwd <dir>` says where to look for the repository, and `--json` prints one JSON value on stdout. Exit codes: 0 success, 1 internal error, unreadable `state.json` or a `run` that stopped on a limit (fixes, restarts, calls or budget), a repeated failure or a builder's `BLOCKED`, 2 usage error, 3 the command does not fit the phase, 4 lock busy or stale state, 5 proof missing, 6 no bundle found, 124 `verify` timed out. `exuno task --help` lists the rest.
