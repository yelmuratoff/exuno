#![cfg(unix)]

mod common;

use assert_cmd::Command;
use common::Project;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

struct Run {
    repo: Project,
    home: tempfile::TempDir,
    bundle: PathBuf,
}

impl Run {
    fn prepare(launch: bool) -> Self {
        let repo = Project::empty();
        repo.git(&["switch", "-qc", "feature"]);
        repo.git(&["commit", "--allow-empty", "-qm", "Initial"]);
        let init = repo
            .exuno()
            .args([
                "task",
                "init",
                "--slug",
                "enrollment",
                "--verify",
                "git diff --check",
            ])
            .assert()
            .success();
        let bundle = PathBuf::from(String::from_utf8_lossy(&init.get_output().stdout).trim());
        fs::write(bundle.join("plan.md"), "### Task 1: Record result\n").unwrap();
        let home = tempfile::tempdir().unwrap();
        let run = Self { repo, bundle, home };
        let mut setup = run.cmd();
        setup.args(["supervise", "--host", "claude", "--budget-cents", "100"]);
        if launch {
            setup.arg("--launch-agent");
        }
        setup.assert().success();
        run.cmd().arg("submit-plan").assert().success();
        run
    }

    fn install(&self) {
        let path = self.home.path().join("claude");
        fs::write(&path,r#"#!/bin/sh
set -eu
prompt=$(cat)
case "$prompt" in
    *'Independent reviewer.'*) result='APPROVED\nEvidence: result.txt — Records a separate line for each execution.' ;;
    *) echo done >> result.txt; result=ok ;;
esac
printf '{"type":"result","subtype":"success","is_error":false,"session_id":"session-%s","result":"%s","total_cost_usd":0.01}\n' "$$" "$result"
"#).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn cmd(&self) -> Command {
        let mut cmd = self.repo.exuno();
        cmd.env("HOME", self.home.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home.path().display()),
            )
            .env_remove("CLAUDE_CODE_SESSION_ID")
            .env_remove("CODEX_SESSION_ID")
            .env("CODEX_THREAD_ID", "original")
            .args(["task", "--bundle"])
            .arg(&self.bundle);
        cmd
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&fs::read(self.bundle.join("state.json")).unwrap()).unwrap()
    }
}

#[test]
fn foreground_run_claims_the_new_session_only_after_accepting_its_options() {
    let run = Run::prepare(false);
    run.install();
    run.cmd().args(["approve", "plan"]).assert().success();
    run.cmd()
        .env("CODEX_THREAD_ID", "wrong")
        .args(["run", "--budget-cents", "200"])
        .assert()
        .failure();
    assert_eq!(run.state()["sessions"], serde_json::json!(["original"]));
    run.cmd()
        .env("CODEX_THREAD_ID", "replacement")
        .arg("run")
        .assert()
        .success();
    assert_eq!(run.state()["sessions"], serde_json::json!(["replacement"]));
    let journal = fs::read_to_string(run.bundle.join("journal.jsonl")).unwrap();
    assert!(journal.find("replacement").unwrap() < journal.find("\"cmd\":\"next\"").unwrap());
}

#[cfg(target_os = "macos")]
#[test]
fn approval_registers_a_recoverable_first_run_and_revision() {
    let run = Run::prepare(true);
    run.cmd().args(["approve", "plan"]).assert().failure();
    assert_eq!(run.state()["phase"], "awaiting_plan_approval");
    run.install();
    run.cmd().args(["approve", "plan"]).assert().success();
    assert!(!run.repo.exists("result.txt"));
    run.cmd()
        .env("CODEX_THREAD_ID", "service")
        .arg("recover")
        .assert()
        .success();
    assert_eq!(run.state()["phase"], "awaiting_push_approval");
    assert_eq!(run.state()["sessions"], serde_json::json!(["original"]));
    assert_eq!(run.repo.read("result.txt"), "done\n");
    fs::write(
        run.bundle.join("plan.md"),
        "### Task 1: Record result\nAppend a second line.\n",
    )
    .unwrap();
    run.cmd().arg("run").assert().failure();
    run.cmd().arg("recover").assert().success();
    assert_eq!(run.repo.read("result.txt"), "done\n");
    run.cmd().args(["approve", "plan"]).assert().success();
    run.cmd().arg("recover").assert().success();
    run.cmd().arg("recover").assert().success();
    assert_eq!(run.repo.read("result.txt"), "done\ndone\n");
    assert_eq!(run.state()["phase"], "awaiting_push_approval");
}

#[test]
fn remaining_calls_are_checked_on_reapproval() {
    let run = Run::prepare(false);
    run.install();
    run.cmd().args(["approve", "plan"]).assert().success();
    run.cmd().arg("run").assert().success();
    let plan: String = (1..=249)
        .map(|i| format!("### Task {i}: New {i}\n"))
        .collect();
    fs::write(run.bundle.join("plan.md"), plan).unwrap();
    run.cmd().arg("run").assert().failure();
    let check = run.cmd().args(["approve", "plan"]).assert().failure();
    assert!(String::from_utf8_lossy(&check.get_output().stderr).contains("497 remain"));
    assert_eq!(run.state()["phase"], "awaiting_plan_approval");
}
