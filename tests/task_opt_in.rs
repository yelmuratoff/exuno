//! `tasks.enabled` in `exuno.yaml`: the hooks, the ask rule, the skill and
//! the command `sync` ships to Claude Code and Codex, and their removal when
//! the key goes off.

mod common;

use common::Project;
use predicates::prelude::*;

const TASKS_ON: &str = "tasks:\n  enabled: true\n";
const GUARD: &str = "${CLAUDE_PROJECT_DIR}/.claude/hooks/agentsync-guard.sh";

/// A project as `init` leaves it with `tools` enabled and no `tasks` key.
fn project(tools: &[&str]) -> Project {
    let project = Project::seeded(&[]);
    project.enable_tools(tools);
    project
}

fn turn_tasks_on(project: &Project) {
    project.append(".ai/exuno.yaml", TASKS_ON);
}

fn turn_tasks_off(project: &Project) {
    let config = project.read(".ai/exuno.yaml");
    assert!(config.contains(TASKS_ON));
    project.write(".ai/exuno.yaml", &config.replace(TASKS_ON, ""));
}

fn sync(project: &Project) {
    project.exuno().arg("sync").assert().success();
}

fn json(project: &Project, rel: &str) -> serde_json::Value {
    serde_json::from_str(&project.read(rel)).unwrap()
}

/// Every hook command under `hooks.<event>` of a settings or hooks document.
fn hook_commands(doc: &serde_json::Value, event: &str) -> Vec<String> {
    doc["hooks"][event]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|group| group["hooks"].as_array().into_iter().flatten())
        .filter_map(|hook| hook["command"].as_str().map(str::to_string))
        .collect()
}

/// The two files the hooks join, as text.
fn wired_files(project: &Project) -> (String, String) {
    (
        project.read(".claude/settings.json"),
        project.read(".codex/hooks.json"),
    )
}

#[test]
fn sync_wires_no_task_hooks_unless_the_project_turns_tasks_on() {
    for block in ["", "tasks:\n  enabled: false\n"] {
        let project = project(&["claude", "codex"]);
        project.append(".ai/exuno.yaml", block);
        sync(&project);
        let (settings, hooks) = wired_files(&project);
        assert!(!settings.contains("exuno task"), "{block:?}");
        assert!(!hooks.contains("exuno task"), "{block:?}");
    }
}

#[test]
fn sync_wires_the_three_hooks_and_the_ask_rule_for_claude() {
    let project = project(&["claude"]);
    turn_tasks_on(&project);
    sync(&project);

    let settings = json(&project, ".claude/settings.json");
    for event in ["SessionStart", "Stop"] {
        assert_eq!(
            hook_commands(&settings, event),
            ["exuno task hook claude"],
            "{event}"
        );
    }
    assert_eq!(
        hook_commands(&settings, "PreToolUse"),
        [GUARD, "exuno task hook claude"]
    );
    assert_eq!(
        settings["hooks"]["PreToolUse"][1]["matcher"],
        "Bash|PowerShell"
    );
    assert_eq!(settings["includeCoAuthoredBy"], false);
    assert_eq!(
        settings["permissions"]["ask"],
        serde_json::json!([
            "Bash(git push *)",
            "Bash(git reset --hard *)",
            "Bash(git rebase *)",
            "Bash(exuno task approve push*)",
            "Bash(exuno task * approve push*)",
            "Bash(exuno task approve * push*)",
            "PowerShell(exuno task approve push*)",
            "PowerShell(exuno task * approve push*)",
            "PowerShell(exuno task approve * push*)"
        ])
    );
    project.exuno().arg("check").assert().success();
}

#[test]
fn sync_wires_the_three_hooks_into_the_codex_hooks_file() {
    let project = project(&["codex"]);
    turn_tasks_on(&project);
    sync(&project);

    let hooks = json(&project, ".codex/hooks.json");
    for event in ["PreToolUse", "SessionStart", "Stop"] {
        assert_eq!(
            hook_commands(&hooks, event),
            ["exuno task hook codex"],
            "{event}"
        );
    }
    assert_eq!(hooks["hooks"]["PreToolUse"][0]["matcher"], "Bash");
    assert!(hooks.get("permissions").is_none());
    project.exuno().arg("check").assert().success();
}

#[test]
fn a_second_sync_with_tasks_on_changes_nothing() {
    let project = project(&["claude", "codex"]);
    turn_tasks_on(&project);
    sync(&project);
    let first = wired_files(&project);
    sync(&project);
    assert_eq!(wired_files(&project), first);
}

#[test]
fn turning_tasks_off_takes_the_hooks_back_out() {
    for off in ["", "tasks:\n  enabled: false\n"] {
        let project = project(&["claude", "codex"]);
        sync(&project);
        let plain = wired_files(&project);

        turn_tasks_on(&project);
        sync(&project);
        assert_ne!(wired_files(&project), plain, "{off:?}");

        let config = project.read(".ai/exuno.yaml");
        project.write(".ai/exuno.yaml", &config.replace(TASKS_ON, off));
        sync(&project);
        assert_eq!(wired_files(&project), plain, "{off:?}");
    }
}

#[test]
fn a_keyed_settings_file_gains_and_loses_only_the_task_entries() {
    let project = project(&["claude"]);
    project.write(
        ".ai/src/tools/claude.yaml",
        "targets:\n  settings:\n    ownership: keys\n",
    );
    project
        .exuno()
        .args(["customize", "claude", "settings"])
        .assert()
        .success();
    sync(&project);
    let live = project
        .read(".claude/settings.json")
        .replacen('{', "{\n  \"appWrote\": true,", 1);
    project.write(".claude/settings.json", &live);

    turn_tasks_on(&project);
    sync(&project);
    let on = json(&project, ".claude/settings.json");
    assert_eq!(on["appWrote"], true);
    assert_eq!(hook_commands(&on, "Stop"), ["exuno task hook claude"]);
    assert_eq!(on["permissions"]["ask"].as_array().unwrap().len(), 9);

    turn_tasks_off(&project);
    sync(&project);
    let off = json(&project, ".claude/settings.json");
    assert_eq!(off["appWrote"], true);
    assert!(off["hooks"].get("Stop").is_none());
    assert!(off["hooks"].get("SessionStart").is_none());
    assert_eq!(hook_commands(&off, "PreToolUse"), [GUARD]);
    assert_eq!(off["permissions"]["ask"].as_array().unwrap().len(), 3);
}

#[test]
fn a_tool_can_stay_out_of_tasks() {
    let project = project(&["claude", "codex"]);
    project.write(
        ".ai/src/tools/codex.yaml",
        "targets:\n  tasks:\n    enabled: false\n",
    );
    turn_tasks_on(&project);
    sync(&project);
    let (settings, hooks) = wired_files(&project);
    assert!(settings.contains("exuno task hook claude"));
    assert!(!hooks.contains("exuno task"));
    assert!(project.exists(".claude/skills/long-task/SKILL.md"));
    assert!(!project.exists(".agents/skills/long-task"));
    assert!(!project.exists(".agents/skills/command-long-task"));
}

#[test]
fn a_tool_without_task_wiring_gets_no_hooks() {
    let project = project(&["claude", "cursor"]);
    turn_tasks_on(&project);
    sync(&project);
    assert!(!project.read(".cursor/hooks.json").contains("exuno task"));
}

#[test]
fn a_dry_run_names_the_task_wiring_and_writes_nothing() {
    let project = project(&["claude", "codex"]);
    turn_tasks_on(&project);
    project
        .exuno()
        .args(["sync", "--dry-run"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "+ tasks → .claude/settings.json (dry-run)",
        ))
        .stderr(predicate::str::contains(
            "+ tasks → .codex/hooks.json (dry-run)",
        ));
    assert!(!project.exists(".claude/settings.json"));
    assert!(!project.exists(".codex/hooks.json"));
}

#[test]
fn a_config_home_takes_the_task_wiring_and_gives_it_back() {
    let project = project(&["claude", "codex"]);
    let home = project.path().to_str().unwrap().to_string();
    let run = |args: &[&str]| project.exuno().env("HOME", &home).args(args).assert();

    turn_tasks_on(&project);
    run(&["sync"]).success();
    let settings = json(&project, ".claude/settings.json");
    let hooks = json(&project, ".codex/hooks.json");
    let command = |host| {
        if cfg!(target_os = "macos") {
            format!(r#"PATH="${{HOME:?}}/.local/bin${{PATH:+:$PATH}}" exuno task hook {host}"#)
        } else {
            format!("exuno task hook {host}")
        }
    };
    for event in ["PreToolUse", "SessionStart", "Stop"] {
        assert!(
            hook_commands(&settings, event).contains(&command("claude")),
            "{event}"
        );
        assert_eq!(hook_commands(&hooks, event), [command("codex")], "{event}");
    }
    let wired = wired_files(&project);
    run(&["check"]).success();
    run(&["sync"]).success();
    assert_eq!(wired_files(&project), wired);

    turn_tasks_off(&project);
    run(&["sync"]).success();
    let (settings, hooks) = wired_files(&project);
    assert!(!settings.contains("exuno task"));
    assert!(!hooks.contains("exuno task"));
}

#[cfg(target_os = "macos")]
#[test]
fn adopt_keeps_home_task_hooks_out_of_the_source_after_opt_out() {
    let project = project(&["codex"]);
    turn_tasks_on(&project);
    let home = project.path();
    project
        .exuno()
        .env("HOME", home)
        .arg("sync")
        .assert()
        .success();
    turn_tasks_off(&project);
    project.append(".codex/hooks.json", "\n");
    project
        .exuno()
        .env("HOME", home)
        .args(["adopt", "--yes", ".codex/hooks.json"])
        .assert()
        .failure()
        .stderr(predicate::str::contains("still carries the task hooks"));
    assert!(!project.exists(".ai/src/tools/codex/hooks.json"));
}

#[cfg(target_os = "macos")]
#[test]
fn a_dock_launch_finds_the_home_install_without_a_shell_profile() {
    let project = project(&["claude", "codex"]);
    turn_tasks_on(&project);
    let home = project.path();
    project
        .exuno()
        .env("HOME", home)
        .arg("sync")
        .assert()
        .success();
    std::fs::create_dir_all(home.join(".local/bin")).unwrap();
    std::os::unix::fs::symlink(env!("CARGO_BIN_EXE_exuno"), home.join(".local/bin/exuno")).unwrap();
    for file in [".claude/settings.json", ".codex/hooks.json"] {
        let hooks = json(&project, file);
        let command = hook_commands(&hooks, "SessionStart").pop().unwrap();
        assert_cmd::Command::new("/bin/sh")
            .env_clear()
            .env("HOME", home)
            .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
            .current_dir(home)
            .args(["-c", &command])
            .write_stdin("{}")
            .assert()
            .success()
            .stderr(predicate::str::contains("exuno task hook:"));
    }
}

const LONG_TASK_OUTPUTS: [&str; 4] = [
    ".claude/skills/long-task/SKILL.md",
    ".claude/commands/long-task.md",
    ".agents/skills/long-task/SKILL.md",
    ".agents/skills/command-long-task/SKILL.md",
];

#[test]
fn sync_ships_no_long_task_skill_or_command_unless_the_project_turns_tasks_on() {
    for block in ["", "tasks:\n  enabled: false\n"] {
        let project = project(&["claude", "codex"]);
        project.append(".ai/exuno.yaml", block);
        sync(&project);
        for rel in LONG_TASK_OUTPUTS {
            assert!(!project.exists(rel), "{block:?} {rel}");
        }
    }
}

#[test]
fn sync_ships_the_long_task_skill_and_command_to_claude_and_codex_only() {
    let project = project(&["claude", "codex", "cursor"]);
    turn_tasks_on(&project);
    sync(&project);
    for rel in LONG_TASK_OUTPUTS {
        assert!(project.exists(rel), "{rel}");
    }
    for rel in [LONG_TASK_OUTPUTS[0], LONG_TASK_OUTPUTS[2]] {
        assert!(
            project.read(rel).starts_with("---\nname: long-task\n"),
            "{rel}"
        );
    }
    for rel in [
        ".cursor/skills/long-task",
        ".cursor/commands/long-task.md",
        ".ai/src/skills/long-task",
        ".ai/src/commands/long-task.md",
    ] {
        assert!(!project.exists(rel), "{rel}");
    }
}

#[test]
fn turning_tasks_off_removes_the_skill_and_command() {
    let project = project(&["claude", "codex"]);
    project.write(
        ".ai/src/commands/mine.md",
        "---\ndescription: Mine\n---\nBody\n",
    );
    turn_tasks_on(&project);
    sync(&project);
    for rel in LONG_TASK_OUTPUTS {
        assert!(project.exists(rel), "{rel}");
    }
    project.exuno().arg("check").assert().success();

    turn_tasks_off(&project);
    sync(&project);
    for rel in LONG_TASK_OUTPUTS {
        assert!(!project.exists(rel), "{rel}");
    }
    assert!(project.exists(".claude/commands/mine.md"));
    assert!(project.exists(".agents/skills/command-mine/SKILL.md"));
    project.exuno().arg("check").assert().success();
}

#[test]
fn turning_tasks_off_removes_the_command_even_without_a_commands_directory() {
    let project = project(&["claude", "codex"]);
    if project.exists(".ai/src/commands") {
        std::fs::remove_dir_all(project.join(".ai/src/commands")).unwrap();
    }
    turn_tasks_on(&project);
    sync(&project);
    assert!(project.exists(".claude/commands/long-task.md"));
    assert!(project.exists(".agents/skills/command-long-task/SKILL.md"));

    turn_tasks_off(&project);
    project
        .exuno()
        .args(["sync", "--dry-run"])
        .assert()
        .success()
        .stderr(predicate::str::contains(
            "Would remove 1 earlier long-task output(s) at .claude/commands/long-task.md",
        ));
    assert!(project.exists(".claude/commands/long-task.md"));

    sync(&project);
    assert!(!project.exists(".claude/commands/long-task.md"));
    assert!(!project.exists(".agents/skills/command-long-task/SKILL.md"));
}

#[test]
fn a_projects_own_long_task_skill_and_command_win() {
    let project = project(&["claude", "codex"]);
    project.write(
        ".ai/src/skills/long-task/SKILL.md",
        "---\nname: long-task\ndescription: Our own long task\n---\n\nOurs.\n",
    );
    project.write(
        ".ai/src/commands/long-task.md",
        "---\ndescription: Our own long task\n---\nOurs.\n",
    );
    turn_tasks_on(&project);
    sync(&project);
    for rel in [LONG_TASK_OUTPUTS[0], LONG_TASK_OUTPUTS[2]] {
        assert!(project.read(rel).contains("Our own long task"), "{rel}");
    }
    for rel in [LONG_TASK_OUTPUTS[1], LONG_TASK_OUTPUTS[3]] {
        assert!(project.read(rel).contains("Ours."), "{rel}");
    }
}

const SHARED_SKILL: &str = ".agents/skills/long-task/SKILL.md";

/// Antigravity and Codex both write `.agents/skills`, after a first sync with tasks on.
fn shared_skills_project() -> Project {
    let project = project(&["antigravity", "codex"]);
    turn_tasks_on(&project);
    sync(&project);
    assert!(project.exists(SHARED_SKILL));
    project
}

/// A log line that removes the task skill from `.agents/skills`, or counts a
/// removal there.
fn removes_from_shared_skills(log: &str) -> bool {
    log.lines().any(|line| {
        line.contains("Removed: .agents/skills/long-task")
            || line.contains("Would remove: .agents/skills/long-task")
            || (line.contains("→ .agents/skills/") && line.contains(" removed)"))
    })
}

#[test]
fn a_sync_with_a_tool_sharing_the_skills_folder_does_not_remove_the_task_skill() {
    let project = shared_skills_project();
    for args in [&["sync"][..], &["sync", "--dry-run"][..]] {
        let output = project.exuno().args(args).assert().success();
        let log = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
        assert!(!removes_from_shared_skills(&log), "{args:?}\n{log}");
    }
}

#[test]
fn a_sync_that_leaves_codex_out_keeps_its_task_skill_in_the_shared_folder() {
    let project = shared_skills_project();
    for args in [
        ["sync", "--only", "antigravity"],
        ["sync", "--skip", "codex"],
    ] {
        project.exuno().args(args).assert().success();
        assert!(project.exists(SHARED_SKILL), "{args:?}");
        project.exuno().arg("check").assert().success();
    }
}

#[test]
fn the_task_skill_leaves_the_shared_folder_when_no_wired_tool_keeps_it() {
    for (block, codex, args) in [
        ("", None, &["sync"][..]),
        ("tasks:\n  enabled: false\n", None, &["sync"][..]),
        (
            TASKS_ON,
            Some("targets:\n  tasks:\n    enabled: false\n"),
            &["sync"][..],
        ),
        ("", None, &["sync", "--only", "antigravity"][..]),
    ] {
        let project = shared_skills_project();
        let config = project.read(".ai/exuno.yaml");
        project.write(".ai/exuno.yaml", &config.replace(TASKS_ON, block));
        if let Some(codex) = codex {
            project.write(".ai/src/tools/codex.yaml", codex);
        }
        project.exuno().args(args).assert().success();
        assert!(
            !project.exists(".agents/skills/long-task"),
            "{block:?} {args:?}"
        );
    }
}

#[test]
fn a_tool_sharing_the_skills_folder_still_ships_the_projects_own_long_task_skill() {
    let project = project(&["antigravity", "codex"]);
    project.write(
        ".ai/src/skills/long-task/SKILL.md",
        "---\nname: long-task\ndescription: Our own long task\n---\n\nOurs.\n",
    );
    turn_tasks_on(&project);
    project
        .exuno()
        .args(["sync", "--only", "antigravity"])
        .assert()
        .success();
    assert!(project.read(SHARED_SKILL).contains("Our own long task"));
}

#[test]
fn skills_hide_and_the_task_hooks_share_the_claude_settings_file() {
    let project = project(&["claude"]);
    project.append(".ai/exuno.yaml", "skills:\n  hide:\n    - bloc\n");
    sync(&project);
    let hide_only = project.read(".claude/settings.json");

    turn_tasks_on(&project);
    let output = project.exuno().arg("sync").assert().success();
    let log = String::from_utf8_lossy(&output.get_output().stderr).into_owned();
    assert!(
        log.contains("+ skills.hide + tasks → .claude/settings.json"),
        "{log}"
    );
    let settings = json(&project, ".claude/settings.json");
    for event in ["PreToolUse", "SessionStart", "Stop"] {
        assert!(
            hook_commands(&settings, event).contains(&"exuno task hook claude".to_string()),
            "{event}"
        );
    }
    assert_eq!(settings["skillOverrides"]["bloc"], "off");
    let both = project.read(".claude/settings.json");
    sync(&project);
    assert_eq!(project.read(".claude/settings.json"), both);
    project.exuno().arg("check").assert().success();

    turn_tasks_off(&project);
    sync(&project);
    assert_eq!(project.read(".claude/settings.json"), hide_only);
}

#[test]
fn a_config_home_names_the_task_hooks_in_its_keyed_settings_line() {
    let project = project(&["claude"]);
    let home = project.path().to_str().unwrap().to_string();
    let log = |args: &[&str]| {
        let output = project
            .exuno()
            .env("HOME", &home)
            .args(args)
            .assert()
            .success();
        String::from_utf8_lossy(&output.get_output().stderr).into_owned()
    };

    turn_tasks_on(&project);
    let dry = log(&["sync", "--dry-run"]);
    assert!(
        dry.contains("+ tasks → .claude/settings.json (dry-run)"),
        "{dry}"
    );
    let on = log(&["sync"]);
    assert!(
        on.contains("+ tasks → .claude/settings.json (owned keys only)"),
        "{on}"
    );

    turn_tasks_off(&project);
    for args in [&["sync", "--dry-run"][..], &["sync"][..]] {
        let off = log(args);
        assert!(off.contains("→ .claude/settings.json"), "{args:?}\n{off}");
        assert!(!off.contains("+ tasks"), "{args:?}\n{off}");
    }
}
