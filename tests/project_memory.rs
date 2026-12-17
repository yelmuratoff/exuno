//! The project memory store `memory:` in `exuno.yaml` turns on: the section
//! and import `sync` writes into agents files, `.gitattributes`, `adopt`
//! keeping the section out of the source, the store as `exuno memory` and
//! `doctor` read it, and `exuno memory adopt` copying notes into it.

mod common;

use std::path::{Path, PathBuf};

use common::{MEMORY_ON as INIT_BLOCK, Project};
use predicates::prelude::*;

/// A project as `init` leaves it, which turns memory on.
fn memory_project(tools: &[&str]) -> Project {
    let project = Project::seeded(&[]);
    if !tools.is_empty() {
        project.enable_tools(tools);
    }
    assert!(project.read(".ai/exuno.yaml").contains(INIT_BLOCK));
    project
}

/// `memory_project` with the `memory:` block `init` wrote replaced by `block`.
fn configured(tools: &[&str], block: &str) -> Project {
    let project = memory_project(tools);
    let config = project.read(".ai/exuno.yaml").replace(INIT_BLOCK, block);
    project.write(".ai/exuno.yaml", &config);
    project
}

const OFF: &str = "memory:\n  enabled: false\n";

/// A home directory with nothing of the developer's in it.
fn home(project: &Project) -> PathBuf {
    let home = project.join(".test-home");
    std::fs::create_dir_all(&home).unwrap();
    home
}

/// Where Claude Code keeps its memory of `project` under `home`.
fn claude_store(project: &Project, home: &Path) -> PathBuf {
    let slug: String = common::canonical_engine_path(project.path())
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    home.join(".claude/projects").join(slug).join("memory")
}

fn note(kind: &str, description: &str) -> String {
    format!("---\nname: n\ndescription: {description}\nmetadata:\n  type: {kind}\n---\n\nBody\n")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn sync_points_every_agents_file_at_the_store_and_claude_imports_its_index() {
    let project = memory_project(&["claude", "codex"]);
    project.exuno().arg("sync").assert().success();

    let claude = project.read("CLAUDE.md");
    assert!(claude.contains("\n## Project Memory\n"), "{claude}");
    assert!(claude.contains("`.ai/memory/MEMORY.md`"), "{claude}");
    assert!(claude.ends_with("\n\n@.ai/memory/MEMORY.md\n"), "{claude}");

    let agents = project.read("AGENTS.md");
    assert!(agents.contains("\n## Project Memory\n"), "{agents}");
    assert!(!agents.contains("@.ai/memory"), "{agents}");

    project.exuno().arg("check").assert().success();
    project.exuno().arg("sync").assert().success();
    assert_eq!(project.read("CLAUDE.md"), claude);
}

/// `git` in the project with the harness's identity and no global config.
fn git_ok(project: &Project, args: &[&str]) -> bool {
    let absent = std::env::temp_dir().join("agentsync-tests-absent-gitconfig");
    std::process::Command::new("git")
        .args(args)
        .current_dir(project.path())
        .env("GIT_CONFIG_GLOBAL", &absent)
        .env("GIT_CONFIG_SYSTEM", &absent)
        .output()
        .unwrap()
        .status
        .success()
}

#[test]
fn sync_marks_the_index_for_union_merges_so_parallel_notes_never_conflict() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    assert!(
        project
            .read(".gitattributes")
            .contains("\n.ai/memory/MEMORY.md merge=union\n")
    );

    project.write(".ai/memory/MEMORY.md", "# Index\n");
    project.git(&["add", "-A"]);
    project.git(&["commit", "-qm", "base"]);
    project.git(&["checkout", "-qb", "other"]);
    project.append(".ai/memory/MEMORY.md", "- [B](b.md)\n");
    project.git(&["commit", "-qam", "b"]);
    project.git(&["checkout", "-q", "-"]);
    project.append(".ai/memory/MEMORY.md", "- [A](a.md)\n");
    project.git(&["commit", "-qam", "a"]);

    assert!(git_ok(&project, &["merge", "-q", "--no-edit", "other"]));
    let index = project.read(".ai/memory/MEMORY.md");
    assert!(
        index.contains("- [A](a.md)\n") && index.contains("- [B](b.md)\n"),
        "{index}"
    );
}

const INDEX: &str = ".ai/memory/MEMORY.md";
const INDEX_HEADER: &str = "<!-- exuno sync builds this file from each note's frontmatter. Edit the notes, not this file. -->\n";

/// The index sync writes for `lines`.
fn built_index(lines: &[&str]) -> String {
    let mut text = INDEX_HEADER.to_string();
    for line in lines {
        text.push_str(line);
        text.push('\n');
    }
    text
}

/// A memory project with no `.gitattributes`, so git merges the index the
/// way a hosting service's server-side merge does, without `merge=union`.
fn project_without_union() -> Project {
    let project = memory_project(&["claude"]);
    let config = project.read(".ai/exuno.yaml").replace(
        "gitignore:\n  update: true\n",
        "gitignore:\n  update: false\n",
    );
    project.write(".ai/exuno.yaml", &config);
    project
}

/// Writes `note` on a new branch `branch` off the current one, syncs, and
/// commits, then returns to the branch it started on.
fn note_on_branch(project: &Project, branch: &str, rel: &str, description: &str) {
    project.git(&["checkout", "-qb", branch]);
    project.write(rel, &note("project", description));
    project.exuno().arg("sync").assert().success();
    project.git(&["add", "-A"]);
    project.git(&["commit", "-qm", branch]);
    project.git(&["checkout", "-q", "-"]);
}

#[test]
fn sync_builds_the_index_from_each_notes_frontmatter_in_byte_order() {
    let project = memory_project(&["claude"]);
    project.write(".ai/memory/zeta.md", &note("project", "last"));
    project.write(
        ".ai/memory/alpha.md",
        "---\ndescription: |\n  no name,\n  two lines\ntype: project\n---\n",
    );
    project.write(
        ".ai/memory/sub/deep.md",
        "---\nname: deep\ntype: reference\n---\n",
    );
    project.write(INDEX, "- [Hand](hand.md) — added by an agent\n");

    project
        .exuno()
        .arg("sync")
        .assert()
        .success()
        .stderr(predicate::str::contains("Rebuilding .ai/memory/MEMORY.md"));
    assert_eq!(
        project.read(INDEX),
        built_index(&[
            "- [alpha](alpha.md) — no name, two lines",
            "- [deep](sub/deep.md)",
            "- [n](zeta.md) — last",
        ])
    );
    project.exuno().arg("check").assert().success();
}

#[test]
fn notes_added_on_parallel_branches_merge_without_union_once_sync_sorts_the_index() {
    let project = project_without_union();
    project.write(".ai/memory/b.md", &note("project", "b"));
    project.write(".ai/memory/d.md", &note("project", "d"));
    project.exuno().arg("sync").assert().success();
    project.git(&["add", "-A"]);
    project.git(&["commit", "-qm", "base"]);

    note_on_branch(&project, "first", ".ai/memory/a.md", "a");
    note_on_branch(&project, "last", ".ai/memory/z.md", "z");
    project.git(&["merge", "-q", "--no-edit", "first"]);

    assert!(!project.exists(".gitattributes"));
    assert!(git_ok(&project, &["merge", "-q", "--no-edit", "last"]));
    assert_eq!(
        project.read(INDEX),
        built_index(&[
            "- [n](a.md) — a",
            "- [n](b.md) — b",
            "- [n](d.md) — d",
            "- [n](z.md) — z",
        ])
    );
    project.exuno().arg("check").assert().success();
}

#[test]
fn sync_resolves_a_conflicted_index_from_the_notes() {
    let project = project_without_union();
    project.write(".ai/memory/b.md", &note("project", "b"));
    project.write(".ai/memory/e.md", &note("project", "e"));
    project.exuno().arg("sync").assert().success();
    project.git(&["add", "-A"]);
    project.git(&["commit", "-qm", "base"]);

    note_on_branch(&project, "c", ".ai/memory/c.md", "c");
    note_on_branch(&project, "d", ".ai/memory/d.md", "d");
    project.git(&["merge", "-q", "--no-edit", "c"]);
    assert!(!git_ok(&project, &["merge", "-q", "--no-edit", "d"]));
    assert!(project.read(INDEX).contains("<<<<<<<"));

    project.exuno().arg("sync").assert().success();
    assert_eq!(
        project.read(INDEX),
        built_index(&[
            "- [n](b.md) — b",
            "- [n](c.md) — c",
            "- [n](d.md) — d",
            "- [n](e.md) — e",
        ])
    );
}

#[test]
fn if_stale_rebuilds_the_index_after_a_note_changes() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.write(".ai/memory/plan.md", &note("project", "the plan"));
    common::set_mtime(&project.join(".ai/memory/plan.md"), common::future_mtime());

    project
        .exuno()
        .args(["sync", "--if-stale"])
        .assert()
        .success();
    assert_eq!(
        project.read(INDEX),
        built_index(&["- [n](plan.md) — the plan"])
    );
}

#[test]
fn if_stale_rebuilds_an_index_whose_store_was_removed() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    std::fs::remove_dir_all(project.join(".ai/memory")).unwrap();

    project
        .exuno()
        .args(["sync", "--if-stale"])
        .assert()
        .success();
    assert_eq!(project.read(INDEX), built_index(&[]));
}

// A file symlink needs std::os::unix.
#[cfg(unix)]
#[test]
fn sync_writes_a_symlinked_index_through_the_link() {
    let project = memory_project(&["claude"]);
    project.write("docs/MEMORY.md", "old\n");
    std::fs::create_dir_all(project.join(".ai/memory")).unwrap();
    let _ = std::fs::remove_file(project.join(INDEX));
    std::os::unix::fs::symlink("../../docs/MEMORY.md", project.join(INDEX)).unwrap();
    project.write(".ai/memory/plan.md", &note("project", "the plan"));

    project.exuno().arg("sync").assert().success();
    assert!(project.join(INDEX).is_symlink());
    assert_eq!(
        project.read("docs/MEMORY.md"),
        built_index(&["- [n](plan.md) — the plan"])
    );
}

// A file symlink needs std::os::unix.
#[cfg(unix)]
#[test]
fn sync_refuses_an_index_linked_into_the_sources_before_writing_and_check_says_so() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.write(".ai/elsewhere/MEMORY.md", &project.read(INDEX));
    std::fs::remove_file(project.join(INDEX)).unwrap();
    std::os::unix::fs::symlink("../elsewhere/MEMORY.md", project.join(INDEX)).unwrap();
    project.write(".ai/src/rules/late.md", "# Late\n");

    let synced = project.exuno().arg("sync").assert().code(1);
    let said = String::from_utf8(synced.get_output().stderr.clone()).unwrap();
    assert!(said.contains(".ai/memory/MEMORY.md"), "{said}");
    assert!(said.contains("inside .ai/"), "{said}");
    assert!(!project.exists(".claude/rules/late.md"));

    project
        .exuno()
        .args(["sync", "--dry-run"])
        .assert()
        .success()
        .stderr(predicate::str::contains("A real sync would stop"));
    let report = stdout(project.exuno().arg("check").assert().code(1));
    assert!(report.contains("A real sync would stop"), "{report}");
    assert!(report.contains(".ai/memory/MEMORY.md"), "{report}");
}

// A file symlink needs std::os::unix.
#[cfg(unix)]
#[test]
fn check_reports_the_refusal_sync_hits_for_an_index_linked_out_of_the_project() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    let away = tempfile::tempdir().unwrap();
    let outside = away.path().join("MEMORY.md");
    std::fs::write(&outside, project.read(INDEX)).unwrap();
    std::fs::remove_file(project.join(INDEX)).unwrap();
    std::os::unix::fs::symlink(&outside, project.join(INDEX)).unwrap();

    let synced = project.exuno().arg("sync").assert().failure();
    let said = String::from_utf8(synced.get_output().stderr.clone()).unwrap();
    assert!(said.contains(".ai/memory/MEMORY.md"), "{said}");
    let report = stdout(project.exuno().arg("check").assert().code(1));
    assert!(report.contains(".ai/memory/MEMORY.md"), "{report}");
    assert!(!report.contains("safe and synced"), "{report}");
}

#[test]
fn check_reports_an_index_sync_has_not_rebuilt() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.write(".ai/memory/plan.md", &note("project", "the plan"));

    project
        .exuno()
        .arg("check")
        .assert()
        .code(1)
        .stdout(predicate::str::contains(
            "Files .ai/memory/MEMORY.md differ",
        ));
    project.exuno().arg("sync").assert().success();
    project.exuno().arg("check").assert().success();
}

#[test]
fn turning_memory_off_empties_the_gitattributes_block() {
    let project = memory_project(&["claude"]);
    project.write(".gitattributes", "*.png binary\n");
    project.exuno().arg("sync").assert().success();
    let config = project.read(".ai/exuno.yaml").replace(INIT_BLOCK, OFF);
    project.write(".ai/exuno.yaml", &config);
    project.exuno().arg("sync").assert().success();
    let attributes = project.read(".gitattributes");
    assert!(attributes.starts_with("*.png binary\n"), "{attributes}");
    assert!(!attributes.contains("merge=union"), "{attributes}");
}

#[test]
fn gitignore_update_false_leaves_gitattributes_alone() {
    let project = memory_project(&["claude"]);
    let config = project.read(".ai/exuno.yaml").replace(
        "gitignore:\n  update: true\n",
        "gitignore:\n  update: false\n",
    );
    project.write(".ai/exuno.yaml", &config);
    project.exuno().arg("sync").assert().success();
    assert!(!project.exists(".gitattributes"));
}

#[test]
fn rollback_takes_back_the_rebuilt_index() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.write(INDEX, "- [plan](plan.md) — written by hand\n");
    project.exuno().arg("sync").assert().success();
    assert_eq!(project.read(INDEX), built_index(&[]));

    project
        .exuno()
        .args(["rollback", "--yes"])
        .assert()
        .success();
    assert_eq!(project.read(INDEX), "- [plan](plan.md) — written by hand\n");
}

// A file symlink needs std::os::unix.
#[cfg(unix)]
#[test]
fn rollback_takes_back_a_linked_index_and_its_target() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.write("docs/MEMORY.md", "kept by hand\n");
    std::fs::remove_file(project.join(INDEX)).unwrap();
    std::os::unix::fs::symlink("../../docs/MEMORY.md", project.join(INDEX)).unwrap();
    project.exuno().arg("sync").assert().success();
    assert_eq!(project.read("docs/MEMORY.md"), built_index(&[]));

    project
        .exuno()
        .args(["rollback", "--yes"])
        .assert()
        .success();
    assert!(project.join(INDEX).is_symlink());
    assert_eq!(project.read("docs/MEMORY.md"), "kept by hand\n");
}

#[test]
fn outputs_carry_no_memory_section_while_the_config_turns_it_off() {
    let project = configured(&["claude"], OFF);
    project.exuno().arg("sync").assert().success();
    assert!(!project.read("CLAUDE.md").contains("Project Memory"));
}

#[test]
fn a_tool_that_switches_memory_off_gets_no_section() {
    let project = memory_project(&["claude", "codex"]);
    project.write(
        ".ai/src/tools/codex.yaml",
        "targets:\n  memory:\n    enabled: false\n",
    );
    project.exuno().arg("sync").assert().success();
    assert!(!project.read("AGENTS.md").contains("Project Memory"));
    assert!(project.read("CLAUDE.md").contains("Project Memory"));
}

#[test]
fn a_configured_store_and_types_reach_the_section() {
    let project = configured(
        &["claude"],
        "memory:\n  enabled: true\n  dir: docs/agent-memory\n  types: [project]\n",
    );
    project.exuno().arg("sync").assert().success();
    let claude = project.read("CLAUDE.md");
    assert!(claude.contains("`type` (project)"), "{claude}");
    assert!(
        claude.ends_with("\n@docs/agent-memory/MEMORY.md\n"),
        "{claude}"
    );
}

#[test]
fn a_store_outside_the_project_stops_sync() {
    let project = configured(&["claude"], "memory:\n  enabled: true\n  dir: ../shared\n");
    project
        .exuno()
        .arg("sync")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "no ., .. or .git part): ../shared",
        ));
}

#[test]
fn adopting_claude_md_leaves_the_generated_memory_section_behind() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    let edited = project
        .read("CLAUDE.md")
        .replacen("\n", "\n\nAlways run the linter.\n", 1);
    project.write("CLAUDE.md", &edited);

    project
        .exuno()
        .args(["adopt", "CLAUDE.md", "--yes"])
        .assert()
        .success();

    let source = project.read(".ai/src/AGENTS.md");
    assert!(source.contains("Always run the linter."), "{source}");
    assert!(!source.contains("Project Memory"), "{source}");
    assert!(!source.contains("@.ai/memory"), "{source}");
    project.exuno().arg("sync").assert().success();
    project.exuno().arg("check").assert().success();
}

#[test]
fn adopting_an_edit_after_the_section_keeps_the_edit_and_drops_the_section() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.append("CLAUDE.md", "Always run the linter.\n");

    project
        .exuno()
        .args(["adopt", "CLAUDE.md", "--yes"])
        .assert()
        .success();

    let source = project.read(".ai/src/AGENTS.md");
    assert!(source.ends_with("\nAlways run the linter.\n"), "{source}");
    assert!(!source.contains("Project Memory"), "{source}");
    project.exuno().arg("sync").assert().success();
    assert_eq!(
        project
            .read("CLAUDE.md")
            .matches("## Project Memory")
            .count(),
        1
    );
}

#[test]
fn adopt_refuses_a_claude_md_whose_memory_section_was_edited() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    let edited = project
        .read("CLAUDE.md")
        .replace("absolute dates", "any dates");
    project.write("CLAUDE.md", &edited);

    let output = project
        .exuno()
        .args(["adopt", "CLAUDE.md", "--yes"])
        .assert()
        .failure()
        .get_output()
        .clone();
    let said = format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(
        said.contains("CLAUDE.md still holds a Project Memory section from an earlier sync"),
        "{said}"
    );
    assert!(!project.read(".ai/src/AGENTS.md").contains("Project Memory"));
}

#[test]
fn adopt_refuses_the_old_section_after_memory_is_turned_off() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    let config = project.read(".ai/exuno.yaml").replace(INIT_BLOCK, OFF);
    project.write(".ai/exuno.yaml", &config);
    project.append("CLAUDE.md", "Always run the linter.\n");

    project
        .exuno()
        .args(["adopt", "CLAUDE.md", "--yes"])
        .assert()
        .failure();
    assert!(!project.read(".ai/src/AGENTS.md").contains("Project Memory"));
}

#[test]
fn init_adopts_a_hand_written_agents_file_with_its_own_memory_heading() {
    let project = Project::empty();
    project.write(
        "CLAUDE.md",
        "# Team rules\n\n## Project Memory\n\nOur notes live in docs/notes.md.\n",
    );
    project
        .exuno()
        .args(["init", "--tools", "claude", "--yes"])
        .assert()
        .success();
    let source = project.read(".ai/src/AGENTS.md");
    assert!(
        source.contains("## Project Memory\n\nOur notes live in docs/notes.md.\n"),
        "{source}"
    );
}

#[test]
fn tools_sharing_agents_md_leave_one_section_in_it() {
    let project = memory_project(&["cursor", "codex", "opencode"]);
    project.exuno().arg("sync").assert().success();
    assert_eq!(
        project
            .read("AGENTS.md")
            .matches("## Project Memory")
            .count(),
        1
    );
    project.exuno().arg("check").assert().success();
}

#[test]
fn tools_sharing_agents_md_must_agree_on_memory() {
    let project = memory_project(&["cursor", "codex"]);
    project.write(
        ".ai/src/tools/codex.yaml",
        "targets:\n  memory:\n    enabled: false\n",
    );
    project
        .exuno()
        .arg("sync")
        .assert()
        .failure()
        .stderr(predicate::str::contains(
            "but their targets.memory differ; give both the same targets.memory.enabled and import",
        ));
}

#[test]
fn zed_gets_the_section_in_its_merged_rules_file() {
    let project = memory_project(&["zed"]);
    project.exuno().arg("sync").assert().success();
    assert!(project.read(".rules").contains("\n## Project Memory\n"));
}

#[test]
fn a_profile_agents_file_imports_the_index_relative_to_its_config_home() {
    let project = memory_project(&["claude"]);
    project
        .exuno()
        .args(["profile", "add", "hub", "--tools", "claude"])
        .assert()
        .success();
    project
        .exuno()
        .args(["sync", "--profile", "hub"])
        .assert()
        .success();
    let hub = project.read(".claude-hub/CLAUDE.md");
    assert!(hub.ends_with("\n@../.ai/memory/MEMORY.md\n"), "{hub}");
}

#[test]
fn a_dry_run_names_the_memory_step_and_writes_nothing() {
    let project = memory_project(&["claude"]);
    project
        .exuno()
        .args(["sync", "--dry-run"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "Would point CLAUDE.md at .ai/memory/MEMORY.md (dry-run)",
        ));
    assert!(!project.exists("CLAUDE.md"));
    assert!(!project.exists(".gitattributes"));
}

#[test]
fn rollback_takes_back_the_gitattributes_block() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    assert!(project.exists(".gitattributes"));
    project
        .exuno()
        .args(["rollback", "--yes"])
        .assert()
        .success();
    assert!(!project.exists(".gitattributes"));
}

fn memory(project: &Project, home: &Path, args: &[&str]) -> assert_cmd::assert::Assert {
    project
        .exuno()
        .env("HOME", home)
        .arg("memory")
        .args(args)
        .assert()
}

fn doctor(project: &Project, home: &Path) -> assert_cmd::assert::Assert {
    project.exuno().env("HOME", home).arg("doctor").assert()
}

fn stdout(assert: assert_cmd::assert::Assert) -> String {
    String::from_utf8(assert.get_output().stdout.clone()).unwrap()
}

#[test]
fn memory_list_shows_the_project_store_beside_the_tools() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    project.write(".ai/memory/plan.md", &note("project", "the plan"));
    project.write(".ai/memory/MEMORY.md", "- [Plan](plan.md) — the plan\n");
    let listed = stdout(memory(&project, &home, &["list"]).success());
    let row = listed
        .lines()
        .find(|line| line.ends_with("/.ai/memory/plan.md"))
        .unwrap_or_else(|| panic!("no project store row in\n{listed}"));
    assert!(row.starts_with("project\t\tn\tproject\t"), "{row}");
}

#[test]
fn memory_check_reports_a_wikilink_to_a_note_the_store_lacks() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    project.write(
        ".ai/memory/a.md",
        "---\nname: a\ndescription: links\nmetadata:\n  type: project\n---\n\nSee [[b]], [[kept]], [[named-note|its alias]], and [[kept#section]].\nNotes link with `[[example]]`. Also [[Kept]], [[kept.md]], [[sub/deep]], and ![[diagram.png]].\n",
    );
    project.write(".ai/memory/kept.md", &note("project", "kept"));
    project.write(".ai/memory/sub/deep.md", &note("project", "deep"));
    project.write(
        ".ai/memory/other-file.md",
        "---\nname: named-note\ndescription: named\nmetadata:\n  type: project\n---\n\nBody\n",
    );
    project.write(
        ".ai/memory/MEMORY.md",
        "- [A](a.md)\n- [Kept](kept.md)\n- [Named](other-file.md)\n- [Deep](sub/deep.md)\n",
    );

    let report = stdout(memory(&project, &home, &["check"]).code(1));
    assert!(
        report.contains("a.md: links [[b]], which is not in this store"),
        "{report}"
    );
    for absent in [
        "[[kept]]",
        "[[named-note]]",
        "[[example]]",
        "[[kept#",
        "[[Kept]]",
        "[[kept.md]]",
        "[[sub/deep]]",
        "diagram.png",
    ] {
        assert!(!report.contains(absent), "{absent} reported in\n{report}");
    }
}

#[test]
fn memory_check_leaves_a_tool_stores_wikilink_to_a_future_note_alone() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    let store = claude_store(&project, &home);
    write(
        &store.join("plan.md"),
        "---\nname: plan\ndescription: plan\nmetadata:\n  type: user\n---\n\nSee [[not-written-yet]].\n",
    );
    write(&store.join("MEMORY.md"), "- [Plan](plan.md)\n");
    project.write(".ai/memory/MEMORY.md", "");

    let report = stdout(memory(&project, &home, &["check"]));
    assert!(!report.contains("[[not-written-yet]]"), "{report}");
}

#[test]
fn memory_check_holds_the_project_store_to_its_types_and_built_index() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    project.write(".ai/memory/taste.md", &note("feedback", "likes tabs"));
    project.write(".ai/memory/loose.md", &note("project", "loose"));
    let mut index = "- [Taste](taste.md)\n- [Gone](gone.md)\n- [Taste](taste.md)\n".to_string();
    index.push_str(&"- filler\n".repeat(200));
    project.write(INDEX, &index);

    let report = stdout(memory(&project, &home, &["check"]).code(1));
    for expected in [
        "MEMORY.md: is out of date; run exuno sync to rebuild it",
        "taste.md: type 'feedback' is not one of project, reference",
    ] {
        assert!(
            report.contains(expected),
            "missing {expected:?} in\n{report}"
        );
    }
    for absent in ["lines load", "gone.md", "more than once", "not listed"] {
        assert!(!report.contains(absent), "{absent} reported in\n{report}");
    }

    project.exuno().arg("sync").assert().success();
    let report = stdout(memory(&project, &home, &["check"]).code(1));
    assert!(!report.contains("out of date"), "{report}");
}

#[test]
fn an_index_checked_out_with_crlf_line_endings_counts_as_built() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    project.write(".ai/memory/plan.md", &note("project", "the plan"));
    project.exuno().arg("sync").assert().success();
    let crlf = project.read(INDEX).replace('\n', "\r\n");
    project.write(INDEX, &crlf);

    project.exuno().arg("check").assert().success();
    let report = stdout(memory(&project, &home, &["check"]).success());
    assert!(!report.contains("out of date"), "{report}");
    project
        .exuno()
        .arg("sync")
        .assert()
        .success()
        .stderr(predicate::str::contains("Rebuilding").not());
    assert_eq!(project.read(INDEX), crlf);
}

#[test]
fn doctor_counts_the_project_store_in_the_memory_section() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    project.write(".ai/memory/plan.md", &note("project", "the plan"));
    project.exuno().arg("sync").assert().success();
    doctor(&project, &home).stdout(predicate::str::contains(
        "Agent memory: 1 note, nothing to fix",
    ));
}

#[test]
fn doctor_points_at_project_notes_left_in_claude_memory() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    let store = claude_store(&project, &home);
    write(&store.join("plan.md"), &note("project", "the plan"));
    write(&store.join("taste.md"), &note("user", "likes tabs"));
    doctor(&project, &home).stdout(predicate::str::contains(
        "1 project note in a tool's own memory can go to the project store — run exuno memory adopt",
    ));
}

#[test]
fn doctor_fails_on_a_store_outside_the_project_and_finishes_the_report() {
    let project = configured(&["claude"], "memory:\n  enabled: true\n  dir: ../away\n");
    let home = home(&project);
    doctor(&project, &home)
        .code(2)
        .stdout(predicate::str::contains("no ., .. or .git part): ../away"))
        .stdout(predicate::str::contains("Cross-project"));
}

#[test]
fn memory_adopt_copies_project_notes_and_leaves_every_tool_copy() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    let store = claude_store(&project, &home);
    write(&store.join("plan.md"), &note("project", "the plan"));
    write(&store.join("taste.md"), &note("feedback", "likes tabs"));
    write(
        &store.join("MEMORY.md"),
        "# Memory Index\n\n- [Plan](plan.md) — the plan\n- [Taste](taste.md) — likes tabs\n",
    );
    project.write(INDEX, "# Project memory\n");

    let said = stdout(memory(&project, &home, &["adopt"]).success());
    for expected in [
        "plan.md → .ai/memory/plan.md",
        "taste.md is 'feedback' — stays with claude",
        "Copied 1 note into .ai/memory/; run exuno sync to list it in MEMORY.md, then commit the store",
        "delete them and\ntheir lines in the tool's own index",
    ] {
        assert!(said.contains(expected), "missing {expected:?} in\n{said}");
    }
    assert_eq!(
        project.read(".ai/memory/plan.md"),
        note("project", "the plan")
    );
    assert_eq!(project.read(INDEX), "# Project memory\n");
    assert!(store.join("plan.md").exists() && store.join("taste.md").exists());
    project.exuno().arg("sync").assert().success();
    assert_eq!(
        project.read(INDEX),
        built_index(&["- [n](plan.md) — the plan"])
    );

    let again = stdout(memory(&project, &home, &["adopt"]).success());
    assert!(
        again.contains("plan.md is already in .ai/memory/"),
        "{again}"
    );
    assert!(again.contains("No project notes to adopt."), "{again}");
}

#[test]
fn memory_adopt_takes_the_same_note_from_two_stores_once() {
    let project = memory_project(&["claude"]);
    project
        .exuno()
        .args(["profile", "add", "hub", "--tools", "claude"])
        .assert()
        .success();
    let home = home(&project);
    let personal = claude_store(&project, &home);
    let hub = project
        .join(".claude-hub/projects")
        .join(personal.parent().unwrap().file_name().unwrap())
        .join("memory");
    write(&personal.join("plan.md"), &note("project", "the plan"));
    write(&hub.join("plan.md"), &note("project", "the plan"));
    write(&hub.join("links.md"), &note("reference", "links"));

    let said = stdout(memory(&project, &home, &["adopt"]).success());
    assert!(said.contains("Copied 2 notes into .ai/memory/"), "{said}");
    assert_eq!(
        said.matches("plan.md → .ai/memory/plan.md").count(),
        1,
        "{said}"
    );
    assert!(said.contains("plan.md is already in .ai/memory/"), "{said}");
    assert!(project.exists(".ai/memory/links.md"));
}

#[test]
fn memory_adopt_keeps_both_copies_when_they_differ() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    let store = claude_store(&project, &home);
    write(&store.join("plan.md"), &note("project", "the new plan"));
    project.write(".ai/memory/plan.md", &note("project", "the plan"));
    project.write(".ai/memory/MEMORY.md", "- [Plan](plan.md)\n");

    let said = stdout(memory(&project, &home, &["adopt"]).success());
    assert!(
        said.contains("plan.md differs from .ai/memory/plan.md"),
        "{said}"
    );
    assert!(
        said.contains("Nothing copied; the notes marked ! need you first."),
        "{said}"
    );
    assert_eq!(
        project.read(".ai/memory/plan.md"),
        note("project", "the plan")
    );
}

#[test]
fn memory_adopt_dry_run_writes_nothing() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    let store = claude_store(&project, &home);
    write(&store.join("plan.md"), &note("project", "the plan"));

    memory(&project, &home, &["adopt", "--dry-run"])
        .success()
        .stdout(predicate::str::contains("Dry-run — nothing written."));
    assert!(!project.exists(".ai/memory"));
}

#[test]
fn memory_adopt_needs_memory_enabled() {
    let project = configured(&[], OFF);
    let home = home(&project);
    memory(&project, &home, &["adopt"])
        .code(1)
        .stderr(predicate::str::contains(
            "project memory is off; set memory.enabled: true in exuno.yaml",
        ));
}

// Creating a directory symlink on Windows needs Developer Mode or admin rights.
#[cfg(unix)]
#[test]
fn a_store_symlinked_out_of_the_project_is_not_read_or_written() {
    let project = memory_project(&["claude"]);
    let away = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink(away.path(), project.join(".ai/memory")).unwrap();
    let home = home(&project);
    memory(&project, &home, &["adopt"])
        .code(1)
        .stderr(predicate::str::contains(
            "Warning: memory.dir resolves outside the project: .ai/memory",
        ));
}

// A symlink pointing outside the project needs std::os::unix.
#[cfg(unix)]
#[test]
fn memory_off_leaves_a_symlinked_gitattributes_alone() {
    let project = configured(&["claude"], OFF);
    let away = tempfile::tempdir().unwrap();
    std::fs::write(away.path().join("attrs"), "*.png binary\n").unwrap();
    std::os::unix::fs::symlink(away.path().join("attrs"), project.join(".gitattributes")).unwrap();
    project.exuno().arg("sync").assert().success();
    assert_eq!(
        std::fs::read_to_string(away.path().join("attrs")).unwrap(),
        "*.png binary\n"
    );
}

#[test]
fn a_missing_agents_source_does_not_stack_sections() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project.write(
        ".ai/src/tools/claude.yaml",
        "targets:\n  agents:\n    source: \".ai/src/GONE.md\"\n",
    );
    project.exuno().arg("sync").assert().success();
    project.exuno().arg("sync").assert().success();
    assert_eq!(
        project
            .read("CLAUDE.md")
            .matches("## Project Memory")
            .count(),
        1
    );
}

#[test]
fn adopting_an_unedited_claude_md_finds_nothing_to_adopt() {
    let project = memory_project(&["claude"]);
    project.exuno().arg("sync").assert().success();
    project
        .exuno()
        .args(["adopt", "CLAUDE.md", "--yes"])
        .assert()
        .success()
        .stdout(predicate::str::contains("Nothing to adopt"));
}

#[test]
fn memory_adopt_skips_stores_every_project_shares() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    write(
        &home.join(".codex/memories/stray.md"),
        &note("project", "from somewhere else"),
    );
    let store = claude_store(&project, &home);
    write(&store.join("plan.md"), &note("project", "the plan"));

    let said = stdout(memory(&project, &home, &["adopt"]).success());
    assert!(!said.contains("stray.md"), "{said}");
    assert!(!project.exists(".ai/memory/stray.md"));
    assert!(project.exists(".ai/memory/plan.md"));
}

#[test]
fn memory_adopt_withholds_a_note_with_a_credential() {
    let project = memory_project(&["claude"]);
    let home = home(&project);
    let store = claude_store(&project, &home);
    let secret = "---\nname: n\ndescription: d\ntype: project\n---\n\ntoken ghp_abcdefghijklmnopqrstuvwxyz0123456789\n";
    write(&store.join("deploy.md"), secret);

    let said = stdout(memory(&project, &home, &["adopt"]).success());
    assert!(
        said.contains("deploy.md line 7 looks like a credential"),
        "{said}"
    );
    assert!(!project.exists(".ai/memory/deploy.md"));
}
