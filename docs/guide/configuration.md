# Configuration

Exuno reads two kinds of config. The project config, `.ai/exuno.yaml`, says which tools are on and how the project behaves. A tool YAML says where one tool's files go and in what format. Exuno ships a tool YAML for every supported tool, and you override one only when you need something different.

## The project config: `.ai/exuno.yaml`

`init` writes this file. Projects from the AgentSync days may still have `.ai/agent_sync.yaml` or `agent_sync.yaml` in the root, which keep working until 1.0. To use a file somewhere else, set `EXUNO_CONFIG_PATH`; every command that reads the config then fails if that file is missing, without falling back to `.ai/exuno.yaml`.

Every key is optional. The ones you are most likely to touch:

```yaml
exuno_version: "0.59.2"   # the pinned engine version, written by init
outputs: committed        # or local: are generated files committed?

tools:
  enabled:
    - claude
    - cursor
```

| Key | What it controls | Where it's explained |
| --- | --- | --- |
| `tools.enabled` | Which tools sync. `exuno enable` and `disable` edit it. | [Supported tools](tools.md) |
| `exuno_version` | The engine version every machine must run | [Team setup](team-and-automation.md#pin-the-exuno-version) |
| `version_pin` | Whether a version mismatch is fatal in `local` mode | [Team setup](team-and-automation.md#pin-the-exuno-version) |
| `outputs` | `committed` or `local` | [Team setup](team-and-automation.md#committed-or-local-outputs) |
| `source.*` | Where the sources live | [Source paths](#source-paths) below |
| `shared` | Inherit content from a parent project | [Workspaces](workspaces-and-profiles.md#workspaces-nested-projects) |
| `profiles` | Extra config homes, such as work and personal | [Profiles](workspaces-and-profiles.md#profiles-separate-config-homes) |
| `skills.hide` | Personal skills this project replaces | [Skills](skills.md#hiding-a-personal-skill) |
| `base_skills` | `false` drops both built-in skills. To skip only the built-in `memory-review`, set `enabled: false` under `memory` instead | [Skills](skills.md#the-built-in-exuno-skill) |
| `memory` | A committed store for the notes agents keep between sessions | [Project memory](#project-memory) below |
| `tasks` | `enabled: true` ships the long-task skill, command and hooks to Claude Code and Codex. `limits` sets project defaults for supervised tasks, and `models` sets the model for each role | [Long tasks](tasks.md#supervised-execution) |
| `backup.retention` | `bounded` (default) or `preserve` | [Backups](backups-and-rollback.md#how-long-backups-are-kept) |
| `post_sync.skip` | Turn off a tool's `post_sync` command | [`post_sync`](#post_sync) below |
| `gitignore.update` | `false` stops Exuno from editing `.gitignore` and `.gitattributes` | [Team setup](team-and-automation.md#committed-or-local-outputs) |
| `library.mcp.path` | A default MCP catalog for `exuno mcp` | [MCP catalog](../mcp-library.md) |
| `format` | Which migrations the project has been through | [Migrating](migrating.md#the-format-revision) |

Quote any value that contains `#`. Exuno reads an unquoted value up to the first `#`, with or without a space before it, so `url: https://x.dev/#top` reads as `https://x.dev/`, while `url: "https://x.dev/#top"` keeps the whole URL. This applies to tool YAML files too.

## Source paths

By default the sources are under `.ai/src/`. To put them somewhere else, set `source.*`. Relative values are resolved from the project root, including when `EXUNO_CONFIG_PATH` points elsewhere and inside `check`'s temporary workspace.

```yaml
source:
  agents: ".ai/src/AGENTS.md"
  rules: ".ai/src/rules"
  skills: ".ai/src/skills"
  commands: ".ai/src/commands"
  subagents: ".ai/src/agents"
  tools: ".ai/src/tools"
```

`source.tools` covers both the tool YAML files and each tool's settings, hooks, and MCP folder (`<source.tools>/<tool>/settings.json`, `hooks.json`, `mcp.json`), so they always stay together.

### Sources outside the project

You can keep one source tree for several projects, for example in your home folder. Point the sources there and keep the outputs in the project:

```yaml
source:
  agents: "/home/me/agentic/.ai/AGENTS.md"
  rules: "/home/me/agentic/.ai/rules"
  skills: "/home/me/agentic/.ai/skills"
  tools: "/home/me/agentic/.ai/tools"
```

Then trust that folder from outside the repository, in your shell profile or CI environment:

```bash
export EXUNO_EXTERNAL_SOURCE_ROOTS="/home/me/agentic"   # colon-separated
```

Only the environment can grant that trust, never `exuno.yaml`. That way, syncing a repository you cloned (including the `shell-init` hook when you `cd` into it) can't read your files from wherever its config points. The rules:

- **The folder must be trusted.** A source outside the project must resolve under an absolute folder listed in `EXUNO_EXTERNAL_SOURCE_ROOTS`. Otherwise `sync` and `check` stop before writing, and `doctor` reports it.
- **Only explicit `source.*` values can point outside.** A `source.agents`, `source.rules`, `source.skills`, `source.commands`, `source.subagents`, or `source.tools` value in the selected project config may be an absolute path or a `../` path. Nothing else can widen where sources are read from: the defaults, the auto-detected `.ai/src/` and `.ai/` layouts, and values that stay inside the project all keep to the project.
- **Symlinks follow the same rule.** Before reading anything, `sync` and `check` resolve every symlink under `.ai/` and the configured sources, following chains and links to folders. A link that leads outside the project and outside the trusted folders stops the run and is named. A committed `.ai/src/rules/notes.md -> ~/secrets.md` is the case this blocks. A link to a shared tree you maintain works once that tree is trusted.
- **Some folders are always refused.** A value that resolves to `/`, your home folder, the project root, or a folder that contains the project root is rejected before anything is written. `doctor` reports it for every key except `tools`.
- **Outside sources are read-only.** Outputs stay inside the project, and `check` reads the sources in place while writing only to its temporary workspace.
- **Nothing writes into an outside tool catalog.** When `source.tools` is outside the project, `customize`, `profile add` and `remove`, `adopt`, `simplify --apply`, `enable --scaffold`, and a `disable` that would flip a legacy `enabled: true` all exit with an error before writing. Plain `enable` skips scaffolding. Edit that catalog where it lives.

## Privacy defaults

When an enabled tool uses the shipped settings, `exuno sync` writes these defaults.

| Tool | What the template turns off |
|---|---|
| [Claude Code](https://code.claude.com/docs/en/env-vars) | Usage telemetry, automatic error reports and session quality surveys. Claude keeps its usual Git context, terminal titles, prompt suggestions and subagent progress summaries. |
| [Codex](https://developers.openai.com/codex/config-reference/) | Analytics, OpenTelemetry log, metric and trace export, and logging of prompts, responses, approval reviews and streaming deltas through OpenTelemetry. |
| [Gemini CLI](https://geminicli.com/docs/reference/configuration/) | Usage statistics, telemetry and prompt logging. |
| [OpenCode](https://opencode.ai/config.json) | Automatic session sharing. Use `share: "manual"` to share a session on request. [OpenCode V2](https://opencode.ai/docs/migrate-v1/) ignores the old `experimental.openTelemetry` switch. |

Claude Code and Codex keep their manual feedback commands. Model requests can still include files the agent reads. Claude Code may send background requests for suggestions and progress summaries. Claude Code ignores `CLAUDE_CODE_ENABLE_TELEMETRY` in project settings. Check your shell and user settings for an explicit opt-in. [Zed](https://zed.dev/docs/telemetry) reads telemetry preferences globally. [Antigravity CLI](https://antigravity.google/docs/cli/reference/) stores **Enable Telemetry** in your account under `/config`.

Disabling Claude Code telemetry also [stops feature flag fetching](https://code.claude.com/docs/en/env-vars#features-that-need-feature-flag-fetching). Features that depend on it, including `/import` and MCP events, may be unavailable.

Run `exuno sync --dry-run` before upgrading your settings. In [files managed by key](how-sync-works.md), sync stops if a newly declared key would overwrite a different local value. Matching values become managed. An existing settings override replaces the entire template, so it won't pick up new defaults automatically.

To keep a local Codex exporter in a file managed by key, run `exuno customize codex settings` if you have no override. Omit `exporter` under `[otel]` from `.ai/src/tools/codex/settings.toml` before syncing. Keep credentials and authorization headers out of source control. Use `exuno sync --force` only if you intend to overwrite all conflicting settings.

For Claude Code, run `exuno diff claude settings` to compare your override with the shipped settings. If you have no override yet, run `exuno customize claude settings` to create one. Edit `.ai/src/tools/claude/settings.json`, then run `exuno sync`.

## Changing one tool: overrides

Three commands cover most changes:

- `exuno enable <tool>` turns the tool on, copies its settings and hooks into `.ai/src/tools/<tool>/` so you can edit them, and prints the path to edit. `--no-scaffold` skips the copies; `--yes` answers the confirmation without a terminal.
- `exuno add mcp <server> [--command … | --url …]` adds a server to the shared `.ai/src/mcp.json`, which every enabled tool with an MCP target receives.
- `exuno customize <tool>` creates an empty tool YAML override, `.ai/src/tools/<tool>.yaml`, where you write only the fields you want to change; `--full` copies the whole base instead. `exuno customize <tool> <resource>` makes an editable copy of the `hooks`, `mcp`, or `settings` file, for example `exuno customize cursor hooks`. Use it when one tool needs something different from the shared source, or to get a file that `enable --no-scaffold` skipped. `exuno customize <tool> mcp` works when that tool ships an MCP base.

All three write to `.ai/src/tools/<tool>/` or `.ai/src/mcp.json`. The older folders `.ai/src/hooks/`, `.ai/src/mcp/`, and `.ai/src/settings/` are still read; see [Migrating](migrating.md#from-the-010-flat-layout).

To see the result, `exuno show <tool>` prints a tool's final config and `exuno diff [tool]` shows where your overrides differ from the base. `exuno simplify` removes override fields that match the base, and `exuno resolve` walks through them interactively.

## Tool YAML

Each tool is one YAML file. The shipped ones are built into the binary; a file in `.ai/src/tools/` with the same name overrides it field by field. The file name is the tool's ID for `--only` and `--skip`. Files whose names start with `_` are ignored.

The shipped one for Claude Code, slightly shortened:

```yaml
name: "Claude Code"

targets:
  agents:
    dest: "CLAUDE.md"
  rules:
    dest: ".claude/rules"
  skills:
    dest: ".claude/skills"
  commands:
    dest: ".claude/commands"
  subagents:
    dest: ".claude/agents"
  settings:
    source: ".ai/src/settings/claude.json"
    dest: ".claude/settings.json"
  mcp:
    source: ".ai/src/mcp/claude.json"
    dest: ".mcp.json"
```

The `source:` paths under `settings` and `mcp` are the old layout. They are kept so older projects still work, and the files in `.ai/src/tools/claude/` win over them automatically, so you don't need to set them. Which tools sync is decided by `tools.enabled` in `exuno.yaml`, not by the tool YAML.

The full shape, with every optional field commented out:

```yaml
name: "Tool Name"

targets:
  agents:
    dest: ".tool/AGENTS.md"
    # source: ".ai/src/custom.md"

  rules:
    dest: ".tool/rules"
    # source: ".ai/src/my-rules"
    # extension: ".mdc"
    # header: "---\nkey: value\n---"
    # scoped_header: "---\nglobs: '{globs}'\nalwaysApply: false\n---"
    # include: "flutter-*.md"
    # exclude: "secret-*.md"
    # append_imports: true
    # merge_to_file: true
    # inline_into_agents: true

  skills:
    dest: ".tool/skills"
    # source: ".ai/src/my-skills"
    # include: "flutter*"
    # exclude: "python*"
    # inline_into_agents: true

  commands:
    dest: ".tool/commands"
    # extension: ".prompt.md"
    # format: "toml"

  subagents:
    dest: ".tool/agents"
    # extension: ".agent.md"
    # format: "toml"

  settings:
    source: ".ai/src/settings/tool.json"
    dest: ".tool/settings.json"

  mcp:
    source: ".ai/src/mcp/tool.json"
    dest: ".tool/.mcp.json"

  hooks:
    source: ".ai/src/hooks/tool.json"
    dest: ".tool/hooks.json"

  guard:
    dest: ".tool/hooks/agentsync-guard.sh"
    # profile_scoped: false

# post_sync: "npx prettier --write .tool/**/*.mdc"
```

### Fields

| Field | What it does |
| --- | --- |
| `extension` | Renames the file extension (`.mdc`, `.instructions.md`, `.agent.md`, `.prompt.md`) |
| `header` | Text added to the top of each file, usually YAML frontmatter (Cursor, Windsurf, Copilot) |
| `scoped_header` (rules) | Used instead of `header` for a rule with `paths:` frontmatter. `{globs}` becomes its globs joined by commas, `{globs_list}` a quoted YAML list (Cursor, Copilot, Windsurf, Antigravity, Kiro) |
| `include` / `exclude` | Glob filters on file names. For skills they also match a category path, so `exclude: cloudflare/*` drops a whole category. |
| `append_imports` | Adds `@rules/*` import lines to the agents file (Claude) |
| `merge_to_file` | Merges all rules into one file (Zed) |
| `prepend_agents` | Puts the `AGENTS.md` content before the merged rules (Zed) |
| `inline_into_agents` (rules) | Adds a short reference to each rule (name and title) to the agents file (Codex, Gemini, Junie, Kimi Code, MiniMax Code, OpenCode) |
| `inline_into_agents` (skills) | Adds a skill index (name and description) to the agents file (Amazon Q, Zed) |
| `inline_into_agents` (commands) | Adds a `## Commands` index (`` `/<name>` — description ``) to the agents file (Amazon Q, Zed) |
| `as_skills` (commands) | Writes each command as a generated skill at `<skills dest>/command-<name>/SKILL.md` (Codex, Kimi Code, Kiro) |
| `format` | Converts the file. `toml` for Gemini commands and Codex subagents, `amazonq_json` for Amazon Q agents, `opencode_md`, `kiro_md`, and `antigravity_md` for OpenCode, Kiro, and Antigravity agents, `opencode_json` and `codex_toml` for MCP |
| `source` (settings, MCP, hooks) | A declared source path. The canonical `.ai/src/tools/<tool>/<resource>.<ext>` beats it automatically. |
| `enabled` (on a target) | `false` turns off one output category while the rest keep syncing |
| `gitignore: false` | On any target: keeps its dest out of the managed `.gitignore` block, for output a host reads from the repository (`plugin`) |
| `frontmatter_keys` (skills, commands) | Keeps only the listed top-level frontmatter keys in each synced `SKILL.md` or command, and prints one warning per target that lists the dropped keys and how many files lost one (`plugin`) |
| `manifests` (target) | Writes each template under `.ai/src/tools/<tool>/manifests/` (or the tool's shipped set) to the same path under `dest`, filling `${key}` from `vars.<key>`. Values in a `.json` template are JSON-escaped and the result must parse. `include` / `exclude` filter template paths. The target owns only the paths the templates of the set in use map to, so `dest: "."` is safe. An output whose template leaves that set (deleted from the override folder, or missing from an override that replaces the shipped set) stays, and neither sync nor check notices it; remove it by hand (`plugin`) |
| `legacy_dest` | Where an earlier config wrote the target. Once the target moves, sync removes the files there that the manifest recorded (Windsurf, Cline) |
| `guard` | Copies the tool's write-guard script to `dest` and makes it executable. Override it at `.ai/src/tools/<tool>/guard.sh` and register it from the tool's settings (Claude). |
| `profile_scoped: false` | On any target: `exuno profile add` keeps the base `dest` instead of moving it into the profile's config home |
| `profile_supported: false` | Refuses config-home profiles for a tool that reads only project files |
| `adoptable: false` (agents) | Refuses `adopt` when the agents file can't be copied back into its source safely |
| `memory` | Where the tool keeps its own notes, for [`exuno memory`](commands.md#memory): `home` (a leading `~` is your home; any other value is relative to the project root), `home_env` (a variable that overrides it unless it points at a profile variant's home), `dirs` relative to the home, without spaces, with `{project}` as one path segment for this project's key, `project_key`, `index`, `index_max_lines`, `index_max_bytes`, and `types`. Sync never writes there (Claude, Codex) |
| `tasks` | `wiring` names the file that takes the [long task](tasks.md) hooks, `settings` or `hooks` (Claude Code, Codex); `enabled: false` leaves the tool out while `tasks.enabled` is on |
| `base` | Makes this tool a variant of another one that inherits everything else (used by profiles): your `.ai/src/tools/<base>.yaml` first, then the shipped base. A variant never inherits `name`, `base`, `profile_home`, `enabled`, `post_sync`, or a target's `dest`, `legacy_dest`, `source`, `user_dirs`, and `ownership` from your override |

[`lib/templates/tools/_TEMPLATE.yaml`](../../lib/templates/tools/_TEMPLATE.yaml) documents every option, including ones this table leaves out.

### `post_sync`

`post_sync` runs any shell command after a tool syncs, so Exuno skips it with a warning unless `EXUNO_ALLOW_POST_SYNC=true` is set in the environment. The `exuno.yaml` in the repository can't grant this, so cloning and syncing an untrusted repository never runs its command. `EXUNO_SKIP_POST_SYNC=true` or `post_sync.skip: true` in `exuno.yaml` turns it off again, and `check` always skips it.

A `post_sync` command can change anything, and changes it makes outside the tool's targets can't be undone by [rollback](backups-and-rollback.md).

## Turning off a tool or a category

To manage a tool by hand, take it out of `tools.enabled` with `exuno disable <tool>`. A legacy tool YAML may say `enabled: true` itself; set it to `false`:

```yaml
# .ai/src/tools/cursor.yaml
enabled: false
```

To skip a tool for one run, use `exuno sync --skip cursor`.

On the next sync after you turn a tool off (with `defaults.cleanup: true`, the default), Exuno removes the files its earlier syncs recorded in `.ai/.sync-manifest` for that tool, then the folders that leaves empty. It never removes a file nothing recorded, such as one you added by hand, or a file under another enabled tool's destination. A folder that still holds files sync did not write stays, and that sync says so once with `Left <path> in place`.

To keep a tool on but drop one kind of output, set that target's `enabled` to `false`. Everything else keeps syncing:

```yaml
# .ai/src/tools/claude-hub.yaml
base: claude
targets:
  rules:
    enabled: false
```

This works for every entry under `targets:`. It's handy when a `base:` variant inherits a destination that another tool should own.

## Using `AGENTS.md` for Claude Code too

Exuno already writes the root `AGENTS.md` as the instructions file for Codex, Cursor, OpenCode, Windsurf, Cline, Kiro, and MiniMax Code. Claude Code reads `AGENTS.md` in a folder that has no `CLAUDE.md`, so a project that wants one instructions file can turn Claude's off:

```yaml
# .ai/src/tools/claude.yaml
targets:
  agents:
    enabled: false
```

```bash
rm CLAUDE.md          # only if an earlier sync wrote it
exuno sync
```

Claude Code keeps everything else: `.claude/rules/`, skills, commands, subagents, settings, hooks, and MCP are separate targets.

Delete the old file as well. A `CLAUDE.md` left from an earlier sync is still read by Claude Code, and since nothing updates it, it slowly goes out of date. Sync leaves it in place in case you kept it on purpose; `exuno check` and `exuno doctor` mention it without failing until it is edited, which makes sync refuse it and `check` fail. Once it's gone, the next sync drops it from the manifest.

## Project memory

Agents keep notes between sessions, but each tool keeps them on one machine: Claude Code under `~/.claude/projects/<project>/memory/`, Codex under `~/.codex/`. A decision or a follow-up saved there never reaches a teammate, another machine, or another tool. The project store gives those notes one committed home. `exuno init` turns it on for a new project:

```yaml
memory:
  enabled: true
  dir: .ai/memory              # default
  index: MEMORY.md             # default
  types: [project, reference]  # default
```

`dir` is a folder inside the project made of letters, digits, `.`, `_`, `-` and `/`, with no `.`, `..` or `.git` part, and `index` is a plain file name in it.

With it on, every sync appends a "Project Memory" section to each tool's agents file (Zed, which has none, gets it in its merged `.rules`). The section tells the agent to read `.ai/memory/MEMORY.md` when a task starts, to save project facts there as one file per note with `name`, `description`, and `type` frontmatter, and to keep personal notes (the user's preferences, corrections to how it works) in its own memory. Claude Code also gets `@.ai/memory/MEMORY.md` at the end of `CLAUDE.md`, so it loads the index at session start. Agents write the notes and you commit `.ai/memory/` like code, so a note reaches the team through review. `adopt` leaves the generated section out of `AGENTS.md`.

Agents don't edit the index. Every sync rebuilds `.ai/memory/MEMORY.md` from the notes: one line per note, `- [name](file.md) — description`, sorted by file path, and it replaces whatever the file held before. `exuno check` reports an index that no longer matches the notes, and `sync --if-stale` treats a changed note as a reason to run.

Because the lines are sorted, two branches that each add a note usually change different lines of the index and merge without a conflict, including in a hosting service's merge button. Git still reports a conflict when both new lines sort next to each other with no existing line between them, which is likely while the store holds only a few notes; run `exuno sync` and it writes the index again from the notes on disk. Sync also keeps `.ai/memory/MEMORY.md merge=union` in a managed block of `.gitattributes`, so a local `git merge` keeps both lines even then; run `exuno sync` after it to put them back in order. GitHub's server-side merges ignore `.gitattributes`. `gitignore.update: false` leaves `.gitattributes` alone as well. In Claude Code the guard hook refuses a note whose type is in `memory.types` (`project` or `reference` by default) written to Claude's own memory of this project and names the store path to use instead; personal notes still go through. The hook works out that path on macOS and Linux; on Windows it lets these writes through.

[`exuno memory`](commands.md#memory) reads the store as the `project` row next to the tools' stores, so `memory check` holds it to `memory.types` and reports an index sync has not rebuilt, and `doctor` counts it in its Memory section. Its index has no size limit, since Claude Code loads an imported file whole. `exuno memory adopt` copies this project's notes of an accepted type from the tools' stores into it.

A tool's YAML adds its part under `targets.memory`:

| Field | What it does |
| --- | --- |
| `import` | Text added after the section. `{index}` becomes the index path relative to the agents file (Claude: `@{index}`) |
| `enabled: false` | No section and no import for this tool. Tools that write the same agents file must agree on this and on `import`, or sync stops |

## Adding a new tool

A tool Exuno doesn't ship is a YAML file in your project. Start from the closest shipped tool instead of an empty file:

```bash
exuno customize cursor --full        # copies the whole base into .ai/src/tools/cursor.yaml
cp .ai/src/tools/cursor.yaml .ai/src/tools/newtool.yaml
# edit newtool.yaml: at least name: and one target's dest:
exuno enable newtool
exuno sync --only newtool
```

Every field is documented in [`lib/templates/tools/_TEMPLATE.yaml`](../../lib/templates/tools/_TEMPLATE.yaml). A file whose name starts with `_` is never read as a tool, so you can keep a reference copy around.
