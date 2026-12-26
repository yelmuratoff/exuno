---
name: brand-positioning
description: "Positioning ratified 2026-12-25: 'Your agent setup, versioned with your code'; the approved lines, what to stop saying, and the evidence"
metadata:
  node_type: memory
  type: project
  modified: 2026-12-26T00:00:00.000Z
---

The maintainer chose Exuno's positioning on 2026-12-25, after asking for something broader than "sync".

- Headline: `Your agent setup, versioned with your code.`
- Subhead, as approved, used as the GitHub About: `Exuno keeps rules, skills, MCP servers and agent memory as plain files in your repo and writes them out for Claude Code, Codex, Cursor and 12 more tools, each in its own format.` The README has no subhead. Its first paragraph says the same in its own words and names all 15 tools.
- Tagline for the crate description and the first line of `exuno --help`: `Keep your AI agent setup in your repo and write it out for every coding tool.` `Cargo.toml` and `src/cli/usage.rs` each hold a copy, and two unit tests in `usage.rs` assert it.
- Social preview caption: `One commit carries the change and the rules, skills and notes your agents need.` The card, `assets/social-preview.svg`, shows one commit where source files sit beside a rule, a skill and a memory note. The maintainer picked it over two other concepts on 2026-12-25, and it replaced the card that read `One source for all your AI coding tools`. Since 2026-12-26 the README opens with the same PNG in place of the logo and the headline, by the maintainer's choice. The headline is part of the image there, so the alt text repeats it.
- The idea behind it: each capability moves something from one tool on one machine into the repository. That covers instructions, MCP servers with settings and hooks, agent memory, the state of a long task, and the publishing plugin. Sync is one of those mechanisms and stays the command name.
- Rejected headlines: `One agent setup for every tool, teammate and session` (ruler, Trail-Code, MemorySync and shared-agent-memory use the same "One X for every Y" shape) and `Agent setup as code` (says nothing about memory or tasks).
- Stop saying: `One source of truth for your AI coding rules` (at least six other repositories describe themselves this way), a tool count at the start of a sentence, `Stop copy-pasting skills`, and "sync" as the product noun.
- Memory and tasks stay out of the headline. Outside signals on 2026-12-25 were two issue authors: #3 asked for an atomic sync, #98 came from a user who had turned memory off.
- Brand colour is the logo blue `#2F81F7`. White text on it reaches 3.75:1, short of the 4.5:1 that small text needs, so the README badges use `#1F6FEB` (4.63:1). Until this pass they carried Bash green `#4EAA25` from the `shell-bash` badge of b074e7a.
- No file in the repository references the other logo files now: `assets/exuno.svg` and `assets/exuno_light.svg` (the lockup for dark and light pages, in the README header until 2026-12-26), `assets/exuno_mark.svg` (transparent, for a favicon) and `assets/exuno_icon.svg` (dark tile, for an avatar).

Compared on 2026-12-25 from their READMEs and docs: ruler (about 3.0k stars, 32 agents) overwrites a hand edit and has no check command; rulesync (about 1.8k stars, 86 rows in its tool table) has `generate --check` and opt-in `preserve*` settings, and no rollback on the pages read. Neither has shared memory in git, long tasks, or marketplace files for claude.ai and ChatGPT. Exuno has 15 tools and 21 stars, which is why the count no longer leads.

**Why:** four different one-liners were in use (README, GitHub About, `Cargo.toml`, `exuno --help`), and the main one matched competitors word for word.

**How to apply:** use these lines in docs, release notes, the social preview and any site. When the tool count changes, update "12 more" in the GitHub About and in `assets/social-preview.svg`. Then render the PNG again on macOS, because the card is set in Avenir Next and Menlo: `rsvg-convert -w 2560 -h 1280 assets/social-preview.svg -o assets/social-preview.png`. The file is twice the card's 1280 by 640 because GitHub shows a README image up to 1012 px wide, and the 1280 px render looked soft there on a high-density screen. Upload it by hand in the repository settings under Social preview, which has no API and takes a PNG under 1 MB. The card uploaded on 2026-12-25 is the 1280 by 640 render of the same picture. GitHub's docs name that size for the best display of a link preview, so it needs no new upload until the picture changes. The README loads the PNG from `main`, so it shows the new render once the change is merged. The positioning is a hypothesis: no user interviews back it yet.
