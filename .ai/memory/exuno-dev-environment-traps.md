---
name: exuno-dev-environment-traps
description: "Sandbox and build traps in the exuno repo — gh TLS, .claude writes, stray template dirs, installed vs dev binary drift"
metadata:
  node_type: memory
  type: project
  originSessionId: 46ac5083-2ec4-4c7b-bba1-3711061fac93
  modified: 2026-11-30T05:15:32.196Z
---

Traps hit on 2026-10-08 while shipping PR #51 (.skill import/export):

- **Stray dirs under `lib/templates/` get embedded.** `include_dir!` embeds anything there, untracked or not; a leftover `lib/templates/base-src/skills/agentsync/` (only `.claude/.cc-writes`) became a phantom engine skill and failed 5 catalog/migrate tests. `include_dir!` does not notice a new or removed dir — `touch src/config/catalog.rs` forces re-embedding.
- **Baseline before blaming a change:** 3 tty tests (`init_the_wizard…`, `sync_writes_a_plain_log…`, `a_binary_run_as_agentsync…`) always fail in the Claude Code sandbox and pass in CI. On 0.55.0 (checked 2026-12-17) two task tests fail there too, on a clean `origin/main` as well: `interrupted_controller_resumes_after_the_first_commit_without_replaying_it` (`tests/task_runner.rs`) and `crash_in_post_commit_records_the_existing_commit_only_once` (`tests/task_checkpoint_recovery.rs`). Prove other failures with a clean-HEAD run; `git archive origin/main | tar -x -C "$TMPDIR/base"` plus `cargo test --manifest-path` avoids the read-only `.git/worktrees`.
- **`gh` fails in the sandbox** with TLS `OSStatus -26276`; read-only `gh` calls work with the sandbox disabled.
- **`.claude/` and `.git/config` are write-protected** for the agent; `exuno sync`, branch-config cleanup, and `rm -rf` of untracked dirs go to the user as `!` commands.
- **`cargo run -- check` vs installed `exuno check`:** the `exuno` skill is embedded in the binary, so after editing `lib/templates/base-src/skills/exuno/` the dev build reports drift the installed release does not. Trust the installed binary's `check` until a release ships the edit.
- **Check the Windows build before pushing:** the `x86_64-pc-windows-msvc` target is installed, so `cargo clippy --all-targets --target x86_64-pc-windows-msvc -- -D warnings` compiles every test without a linker. PR #53 broke Windows CI because a new portable test called a `#[cfg(unix)]` helper — invisible on macOS.
- **Unsandboxed Bash auto-syncs `~/.ai` (seen 2026-11-30).** The shell loads `~/.zshrc`, whose `agentsync shell-init zsh` hook runs the installed binary's sync of the home project and rewrites `~/.claude/rules`, skills, and profile homes (a backup lands in `~/.ai/backups/`). Inside the sandbox those writes are denied, so it only fires on a `dangerouslyDisableSandbox` call such as the pty tests; tell the user when it did.
- **`git fetch` before building on `main` (seen 2026-11-30).** Local `main` sat 10 commits behind origin while the installed binary was the newer release; a day of memory work then collided with upstream's own `exuno memory` (0.48–0.49.1) and had to be re-ported. Compare `exuno --version` with `VERSION` as a quick tell. In the sandbox, `git checkout -b <b> origin/main` fails writing upstream tracking to `.git/config` after moving the tree, leaving HEAD behind: check `git branch -vv` and `git checkout <b>` again.
- **macOS CI jobs can be cancelled with no steps** ("not acquired by Runner", capacity); `gh pr checks` shows them as `fail`. Rerun with `gh run rerun <id> --failed`.

Related: [[release-convention]].
