#![cfg(unix)]

mod common;

use assert_cmd::Command;
use common::Project;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

struct Fixture {
    repo: Project,
    home: tempfile::TempDir,
    bundle: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::configured("100", false)
    }
    fn configured(budget: &str, launch: bool) -> Self {
        let repo = Project::empty();
        repo.git(&["switch", "-q", "-c", "feature"]);
        repo.git(&["commit", "--allow-empty", "-qm", "Initial"]);
        let home = tempfile::tempdir().unwrap();
        let init = repo
            .exuno()
            .args([
                "task",
                "init",
                "--slug",
                "pair",
                "--verify",
                "git diff --check",
            ])
            .assert()
            .success();
        let bundle = PathBuf::from(String::from_utf8_lossy(&init.get_output().stdout).trim());
        fs::write(
            bundle.join("plan.md"),
            "### Task 1: Add one\n### Task 2: Add two\n",
        )
        .unwrap();
        let fixture = Self { repo, home, bundle };
        fixture.stub(
            r#"case "$prompt" in
  *"Independent reviewer."*) result=APPROVED ;;
  *"Scope: task 1 only"*) echo one > one.txt ;;
  *"Scope: task 2 only"*) echo two > two.txt ;;
  *) exit 20 ;;
esac"#,
        );
        let mut setup = fixture.cmd();
        setup.args(["supervise", "--host", "claude", "--budget-cents", budget]);
        if launch {
            setup.arg("--launch-agent");
        }
        setup.assert().success();
        for args in [&["submit-plan"][..], &["approve", "plan"]] {
            fixture.cmd().args(args).assert().success();
        }
        fixture
    }

    fn stub(&self, body: &str) {
        let agent = self.home.path().join("claude");
        fs::write(&agent,format!(r#"#!/bin/sh
set -eu
prompt=$(cat)
result=done
{body}
if [ "$result" = APPROVED ]; then
    case "$prompt" in
        *"Scope: task 2 only"*) result='APPROVED\nEvidence: two.txt — Contains the expected second output.' ;;
        *) result='APPROVED\nEvidence: one.txt — Contains the expected first output.' ;;
    esac
fi
printf '{{"type":"result","subtype":"success","is_error":false,"session_id":"id-%s","result":"%s","total_cost_usd":0.01}}\n' "$$" "$result"
"#)).unwrap();
        fs::set_permissions(agent, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn cmd(&self) -> Command {
        let mut cmd = self.repo.exuno();
        cmd.env("HOME", self.home.path())
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home.path().display()),
            )
            .args(["task", "--bundle"])
            .arg(&self.bundle);
        cmd
    }

    fn run(&self) -> Command {
        let mut cmd = self.cmd();
        cmd.arg("run");
        cmd
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&fs::read(self.bundle.join("state.json")).unwrap()).unwrap()
    }
    fn job(&self) -> PathBuf {
        fs::read_dir(self.home.path().join(".exuno/task-runs"))
            .unwrap()
            .map(|e| e.unwrap().path())
            .find(|p| p.extension().unwrap() == "json")
            .unwrap()
    }
}

#[test]
fn separate_builders_and_reviewers_finish_before_push() {
    let f = Fixture::new();
    f.run().assert().success();
    assert_eq!(f.repo.read("one.txt"), "one\n");
    assert_eq!(f.repo.read("two.txt"), "two\n");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["sessions"].as_array().unwrap().len(), 5);
    assert_eq!(job["remaining"], 95);
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    assert!(f.bundle.join("final-review.md").exists());
    f.repo.write("two.txt", "changed");
    f.cmd().args(["approve", "push"]).assert().failure();
}

#[test]
fn over_budget_result_stops_without_another_dispatch() {
    let f = Fixture::new();
    f.stub(r#"echo '{"type":"result","subtype":"success","is_error":false,"session_id":"x","result":"ok","total_cost_usd":0.21}'
exit 0"#);
    f.run().assert().failure();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 1);
    assert_eq!(job["remaining"], 0);
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn failed_over_budget_result_stops_without_another_dispatch() {
    let f = Fixture::new();
    f.stub(r#"echo '{"type":"result","subtype":"error_during_execution","is_error":true,"total_cost_usd":0.21}'
exit 1"#);
    f.run().assert().failure();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 1);
    assert_eq!(job["remaining"], 0);
}

#[test]
fn failed_worker_cannot_pass_unattributed_files_to_a_retry() {
    let f = Fixture::new();
    f.stub("echo partial > user.txt; exit 1");
    f.run().assert().failure();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 1);
    assert_eq!(f.repo.read("user.txt"), "partial\n");
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn final_review_changes_are_verified_committed_and_reviewed_again() {
    let f = Fixture::new();
    f.stub(r#"case "$prompt" in
    *"Independent reviewer."*"Scope: the complete"*) if test -f fix.txt; then result=APPROVED; else result=CHANGES; fi ;;
    *"Independent reviewer."*) result=APPROVED ;;
    *"Scope: task 1 only"*) echo one > one.txt ;;
    *"Scope: task 2 only"*) echo two > two.txt ;;
    *"Feedback: CHANGES"*) echo fixed > fix.txt ;;
    *) exit 20 ;;
    esac"#);
    f.run().assert().success();
    assert_eq!(f.repo.read("fix.txt"), "fixed\n");
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    f.repo.git(&["remote", "add", "origin", "../fixture.git"]);
    f.cmd().args(["approve", "push"]).assert().success();
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
}

#[test]
fn reapproval_requires_explicit_run_and_keeps_spending_history() {
    let f = Fixture::new();
    f.stub("exit 1");
    f.run().assert().failure();
    f.cmd().arg("resume").assert().success();
    fs::write(f.bundle.join("plan.md"), "### Task 1: New plan\n").unwrap();
    f.cmd().arg("run").assert().failure();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.stub(
        r#"case "$prompt" in
    *"Independent reviewer."*) result=APPROVED ;;
    *) echo one > one.txt ;;
    esac"#,
    );
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 7);
    assert_eq!(job["restarts"], 3);
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
}

#[test]
fn failures_exhaust_retries_without_approving_anything() {
    let f = Fixture::new();
    f.stub("exit 1");
    f.run().assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 4);
    assert!(job["remaining"].as_u64().unwrap() < 100);
    f.cmd().arg("recover").assert().success();
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn refuses_dirty_start_and_an_unaffordable_first_call() {
    let f = Fixture::new();
    f.repo.write("user.txt", "user");
    f.run().assert().failure();
    assert_eq!(f.repo.read("user.txt"), "user");
    let clean = Fixture::configured("1", false);
    clean
        .cmd()
        .args(["run", "--host", "claude", "--budget-cents", "1"])
        .assert()
        .failure();
    assert!(!clean.repo.exists("one.txt"));
}

#[test]
fn recovery_obeys_the_external_registration_and_pinned_plan() {
    let f = Fixture::new();
    f.stub("exit 1");
    f.run().assert().failure();
    f.cmd().arg("resume").assert().success();
    f.cmd().arg("recover").assert().success();
    assert_eq!(f.state()["phase"], "executing");
    let mut job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    job["recover"] = Value::Bool(true);
    fs::write(f.job(), job.to_string()).unwrap();
    fs::write(f.bundle.join("plan.md"), "### Task 1: Changed\n").unwrap();
    f.cmd().arg("recover").assert().failure();
    assert_eq!(f.state()["phase"], "awaiting_plan_approval");
}

#[test]
fn reviewer_changes_invalidate_verification() {
    let f = Fixture::new();
    f.stub(
        r#"case "$prompt" in
  *"Independent reviewer."*) echo changed > one.txt; result=APPROVED ;;
  *) echo one > one.txt ;;
esac"#,
    );
    f.run().assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    assert!(f.state()["tasks"][0]["commit"].is_null());
}

#[test]
fn interrupted_controller_resumes_after_the_first_commit_without_replaying_it() {
    let f = Fixture::configured("100", cfg!(target_os = "macos"));
    let init = f
        .repo
        .exuno()
        .args([
            "task",
            "init",
            "--slug",
            "other",
            "--verify",
            "git diff --check",
        ])
        .assert()
        .success();
    let other = PathBuf::from(String::from_utf8_lossy(&init.get_output().stdout).trim());
    fs::write(other.join("plan.md"), "### Task 1: Competing change\n").unwrap();
    let competing = || {
        let mut cmd = f.repo.exuno();
        cmd.env("HOME", f.home.path())
            .env("PATH", format!("{}:/usr/bin:/bin", f.home.path().display()))
            .args(["task", "--bundle"])
            .arg(&other);
        cmd
    };
    for args in [
        &["supervise", "--host", "claude", "--budget-cents", "100"][..],
        &["submit-plan"],
        &["approve", "plan"],
    ] {
        competing().args(args).assert().success();
    }
    f.stub(
        r#"case "$prompt" in
      *"Independent reviewer."*) result=APPROVED ;;
      *"Scope: task 1 only"*) echo one >> one.txt ;;
      *"Scope: task 2 only"*) touch "$HOME/waiting"; while test ! -f "$HOME/release"; do sleep 0.1; done; exit 1 ;;
    esac"#,
    );
    let mut process = std::process::Command::new(env!("CARGO_BIN_EXE_exuno"))
        .current_dir(f.repo.path())
        .env("HOME", f.home.path())
        .env("PATH", format!("{}:/usr/bin:/bin", f.home.path().display()))
        .args([
            "task",
            "run",
            "--host",
            "claude",
            "--budget-cents",
            "100",
            "--bundle",
        ])
        .arg(&f.bundle)
        .spawn()
        .unwrap();
    let waiting = f.home.path().join("waiting");
    for _ in 0..300 {
        if waiting.exists() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(waiting.exists());
    f.run().assert().code(4);
    process.kill().unwrap();
    process.wait().unwrap();
    let sha = f.state()["tasks"][0]["commit"].clone();
    assert!(sha.is_string());
    let second = competing().arg("run").assert();
    fs::write(f.home.path().join("release"), "").unwrap();
    second.code(4);
    f.stub(
        r#"case "$prompt" in
      *"Independent reviewer."*) result=APPROVED ;;
      *"Scope: task 2 only"*) echo two > two.txt ;;
      *) exit 1 ;;
    esac"#,
    );
    for _ in 0..80 {
        if cfg!(target_os = "macos") {
            f.cmd().arg("recover").assert().success();
        } else {
            f.run().assert().code(vec![0, 4]);
        }
        if f.state()["phase"] == "awaiting_push_approval" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    assert_eq!(f.state()["tasks"][0]["commit"], sha);
    assert_eq!(f.repo.read("one.txt"), "one\n");
    assert_eq!(f.repo.read("two.txt"), "two\n");
}

#[test]
fn rejects_unapproved_execution_options_and_branch() {
    let f = Fixture::new();
    for opts in [
        &["--host", "codex"][..],
        &["--budget-cents", "200"],
        &["--launch-agent"],
    ] {
        f.run().args(opts).assert().failure();
    }
    f.repo.git(&["switch", "-qc", "another"]);
    f.run().assert().failure();
    assert!(!f.repo.exists("one.txt"));
}

#[test]
fn authentication_failure_never_retries() {
    let f = Fixture::new();
    f.stub("echo 'Not logged in · Please run /login' >&2; exit 1");
    f.run().assert().failure();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 1);
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn transient_final_review_failure_has_a_retry_budget() {
    let f = Fixture::new();
    f.stub(r#"case "$prompt" in
    *"Independent reviewer."*"Scope: the complete"*) if test ! -f "$HOME/once"; then touch "$HOME/once"; exit 1; fi; result=APPROVED ;;
    *"Independent reviewer."*) result=APPROVED ;;
    *"Scope: task 1 only"*) echo one > one.txt ;;
    *"Scope: task 2 only"*) echo two > two.txt ;;
    esac"#);
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 6);
    assert_eq!(job["restarts"], 1);
    assert_eq!(job["remaining"], 47);
}

#[test]
fn budget_increase_only_adds_the_approved_difference() {
    let f = Fixture::configured("1", false);
    f.run().assert().failure();
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "101"])
        .assert()
        .success();
    f.run().assert().failure();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["remaining"], 96);
}

#[test]
fn reviewer_overrun_survives_reapproval_without_replaying_builder() {
    let f = Fixture::configured("5", false);
    f.stub(r#"case "$prompt" in
    *"Independent reviewer."*) echo '{"subtype":"error_max_budget_usd","total_cost_usd":0.08}'; exit 1 ;;
    *) echo one >> one.txt ;;
    esac"#);
    f.run().assert().failure();
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "20"])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.stub(
        r#"case "$prompt" in
    *"Independent reviewer."*) result=APPROVED ;;
    *"Scope: task 2 only"*) echo two > two.txt ;;
    *) exit 1 ;;
    esac"#,
    );
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 6);
    assert_eq!(job["remaining"], 7);
}

#[test]
fn refuses_a_staged_change_when_the_worktree_matches_head() {
    let f = Fixture::new();
    f.repo.write("one.txt", "base\n");
    f.repo.git(&["add", "one.txt"]);
    f.repo.git(&["commit", "-qm", "Baseline"]);
    f.repo.write("one.txt", "user\n");
    f.repo.git(&["add", "one.txt"]);
    f.repo.write("one.txt", "base\n");
    f.run().assert().failure();
    assert_eq!(f.repo.read("one.txt"), "base\n");
    assert_eq!(staged_one(&f), "user\n");
}

fn staged_one(f: &Fixture) -> String {
    let output = std::process::Command::new("git")
        .current_dir(f.repo.path())
        .args(["show", ":one.txt"])
        .output()
        .unwrap();
    assert!(output.status.success());
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn staged_user_edits_are_never_overwritten_at_checkpoint() {
    let f = Fixture::new();
    f.stub(
        r#"case "$prompt" in
    *"Independent reviewer."*) result=APPROVED ;;
    *) echo user > one.txt; git add one.txt; echo one > one.txt ;;
    esac"#,
    );
    f.run().assert().failure();
    assert_eq!(staged_one(&f), "user\n");
    assert_eq!(f.repo.read("one.txt"), "one\n");
    assert!(f.state()["tasks"][0]["commit"].is_null());
}

#[test]
fn failed_attempt_report_resumes_at_verification_without_replaying_the_builder() {
    let f = Fixture::new();
    let attempt = f.bundle.join("attempt-1.md");
    fs::create_dir(&attempt).unwrap();
    f.run().assert().failure();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["stage"], "verify");
    assert_eq!(job["calls"], 1);
    assert_eq!(job["remaining"], 99);
    assert_eq!(job["worker"], job["sessions"][0]);
    fs::remove_dir(attempt).unwrap();
    f.cmd().arg("resume").assert().success();
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 5);
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
}

#[test]
fn reviewer_must_give_evidence_from_the_changed_files() {
    for verdict in [
        "APPROVED",
        r"APPROVED\nEvidence: unrelated.txt — Contains the correct output.",
        r"APPROVED\nEvidence: one.txt — ",
    ] {
        let f = Fixture::new();
        f.stub(&format!(
            r#"case "$prompt" in
        *"Independent reviewer."*) result='{verdict} ';;
        *) echo one >> one.txt ;;
        esac"#
        ));
        f.run().assert().failure();
        assert_eq!(f.state()["phase"], "blocked");
        assert!(f.state()["tasks"][0]["commit"].is_null());
        assert_eq!(f.repo.read("one.txt"), "one\n");
    }
}
