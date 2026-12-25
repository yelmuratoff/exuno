---
name: brand-positioning
description: "Positioning ratified 2026-12-25: \"Your agent setup, versioned with your code\"; the approved lines, what to stop saying, and the evidence"
metadata:
  node_type: memory
  type: project
  modified: 2026-12-25T00:00:00.000Z
---

The maintainer chose Exuno's positioning on 2026-12-25, after asking for something broader than "sync".

- Headline: `Your agent setup, versioned with your code.`
- Subhead and GitHub About, as approved: `Exuno keeps rules, skills, MCP servers and agent memory as plain files in your repo and writes them out for Claude Code, Codex, Cursor and 12 more tools, each in its own format.` The README uses a serial comma, so its copy adds one.
- The idea behind it: each capability moves something from one tool on one machine into the repository. That covers instructions, MCP servers with settings and hooks, agent memory, the state of a long task, and the publishing plugin. Sync is one of those mechanisms and stays the command name.
- Rejected headlines: `One agent setup for every tool, teammate and session` (ruler, Trail-Code, MemorySync and shared-agent-memory use the same "One X for every Y" shape) and `Agent setup as code` (says nothing about memory or tasks).
- Stop saying: `One source of truth for your AI coding rules` (at least six other repositories describe themselves this way), a tool count at the start of a sentence, `Stop copy-pasting skills`, and "sync" as the product noun.
- Memory and tasks stay out of the headline. Outside signals on 2026-12-25 were two issue authors: #3 asked for an atomic sync, #98 came from a user who had turned memory off.
- Brand colour is the logo blue `#2F81F7`. The README badges carried Bash green `#4EAA25` from the `shell-bash` badge of b074e7a until this pass.

Compared on 2026-12-25 from their READMEs and docs: ruler (about 3.0k stars, 32 agents) overwrites a hand edit and has no check command; rulesync (about 1.8k stars, 86 rows in its tool table) has `generate --check` and opt-in `preserve*` settings, and no rollback on the pages read. Neither has shared memory in git, long tasks, or marketplace files for claude.ai and ChatGPT. Exuno has 15 tools and 21 stars, which is why the count no longer leads.

**Why:** four different one-liners were in use (README, GitHub About, `Cargo.toml`, `exuno --help`), and the main one matched competitors word for word.

**How to apply:** use these lines in docs, release notes, the social preview and any site. When the tool count changes, update "12 more". The positioning is a hypothesis: no user interviews back it yet.
