#![cfg(unix)]

mod common;

use assert_cmd::prelude::*;
use common::Project;
use serde_json::Value;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, Instant};

struct Fixture {
    repo: Project,
    home: tempfile::TempDir,
    bundle: PathBuf,
}

impl Fixture {
    fn new() -> Self {
        Self::with_plan("### Task 1: Add one\n")
    }
    fn with_plan(plan: &str) -> Self {
        let repo = Project::empty();
        repo.git(&["switch", "-q", "-c", "feature"]);
        repo.git(&["commit", "--allow-empty", "-qm", "Initial"]);
        let home = tempfile::tempdir().unwrap();
        repo.git(&["config", "core.hooksPath", home.path().to_str().unwrap()]);
        let init = repo
            .exuno()
            .args([
                "task",
                "init",
                "--slug",
                "interrupted",
                "--verify",
                "git diff --check",
            ])
            .assert()
            .success();
        let bundle = PathBuf::from(String::from_utf8_lossy(&init.get_output().stdout).trim());
        fs::write(bundle.join("plan.md"), plan).unwrap();
        let f = Self { repo, home, bundle };
        f.script("claude", r#"case "$(cat)" in
  *"Independent reviewer."*) result='APPROVED\nEvidence: one.txt — Matches the requested output.' ;;
  *) echo one >> one.txt; result=done ;;
esac
printf '{"type":"result","subtype":"success","is_error":false,"session_id":"id-%s","result":"%s","total_cost_usd":0.01}\n' "$$" "$result""#);
        for args in [
            &["supervise", "--host", "claude", "--budget-cents", "100"][..],
            &["submit-plan"],
            &["approve", "plan"],
        ] {
            f.cmd().args(args).assert().success();
        }
        f
    }

    fn script(&self, name: &str, body: &str) {
        let path = self.home.path().join(name);
        fs::write(&path, format!("#!/bin/sh\nset -eu\n{body}\n")).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn cmd(&self) -> Command {
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_exuno"));
        cmd.current_dir(self.repo.path())
            .env("HOME", self.home.path())
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_SYSTEM", "/dev/null")
            .env(
                "PATH",
                format!("{}:/usr/bin:/bin", self.home.path().display()),
            )
            .args(["task", "--bundle"])
            .arg(&self.bundle);
        cmd
    }

    fn state(&self) -> Value {
        serde_json::from_slice(&fs::read(self.bundle.join("state.json")).unwrap()).unwrap()
    }

    fn fail_before_commit(&self) {
        self.script("pre-commit", "exit 1");
        self.cmd().arg("run").assert().failure();
        assert_eq!(self.state()["phase"], "blocked");
        self.repo.git(&["ls-files", "--error-unmatch", "one.txt"]);
        self.script("pre-commit", "exit 0");
        self.cmd().arg("resume").assert().success();
    }

    fn finish(&self) {
        self.cmd().arg("run").assert().success();
        let state = self.state();
        assert_eq!(state["phase"], "awaiting_push_approval");
        assert_eq!(self.repo.read("one.txt"), "one\n");
        let git = |arg| {
            Command::new("git")
                .current_dir(self.repo.path())
                .args(["rev-list", arg, "HEAD"])
                .output()
                .unwrap()
                .stdout
        };
        assert_eq!(git("--count"), b"2\n");
        assert_eq!(
            state["tasks"][0]["commit"],
            String::from_utf8(git("--max-count=1")).unwrap().trim()
        );
        let journal = fs::read_to_string(self.bundle.join("journal.jsonl")).unwrap();
        assert_eq!(
            journal
                .lines()
                .filter(|l| l.contains("\"checkpoint\""))
                .count(),
            1
        );
    }
}

#[test]
fn crash_in_post_commit_records_the_existing_commit_only_once() {
    let f = Fixture::new();
    f.script(
        "post-commit",
        r#"touch "$HOME/committed"
i=0
while [ "$i" -lt 200 ] && [ ! -f "$HOME/release" ]; do
    i=$((i+1))
    sleep 0.05
done"#,
    );
    let mut child = f.cmd().arg("run").spawn().unwrap();
    let start = Instant::now();
    while !f.home.path().join("committed").exists() {
        assert!(child.try_wait().unwrap().is_none());
        if start.elapsed() > Duration::from_secs(120) {
            child.kill().unwrap();
            child.wait().unwrap();
            panic!("post-commit hook did not run");
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();
    fs::write(f.home.path().join("release"), "").unwrap();
    assert!(f.state()["tasks"][0]["commit"].is_null());
    f.finish();
}

#[test]
fn failed_hook_can_resume_with_a_staged_new_file() {
    let f = Fixture::new();
    f.fail_before_commit();
    f.finish();
}

#[test]
fn interrupted_handoff_does_not_duplicate_the_journal_entry() {
    let f = Fixture::new();
    let path = f.bundle.join("handoff.md");
    fs::create_dir(&path).unwrap();
    f.cmd().arg("run").assert().failure();
    assert!(f.state()["tasks"][0]["commit"].is_string());
    fs::remove_dir(path).unwrap();
    f.cmd().arg("resume").assert().success();
    f.finish();
}

#[test]
fn same_tree_and_title_with_wrong_parent_is_rejected() {
    let f = Fixture::new();
    f.fail_before_commit();
    f.repo.git(&["commit", "-qm", "Other"]);
    f.repo.git(&["commit", "--allow-empty", "-qm", "Add one"]);
    f.cmd().arg("run").assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    assert!(f.state()["tasks"][0]["commit"].is_null());
}

#[test]
fn failed_hook_cannot_adopt_an_unreviewed_edit() {
    let f = Fixture::new();
    f.fail_before_commit();
    f.repo.write("one.txt", "foreign\n");
    f.cmd().arg("run").assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    assert!(f.state()["tasks"][0]["commit"].is_null());
    assert_eq!(f.repo.read("one.txt"), "foreign\n");
}

#[test]
fn foreign_commit_with_the_same_title_is_rejected() {
    let f = Fixture::new();
    f.fail_before_commit();
    f.repo.write("one.txt", "foreign\n");
    f.repo.git(&["commit", "-qam", "Add one"]);
    f.cmd().arg("run").assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    assert!(f.state()["tasks"][0]["commit"].is_null());
}

#[test]
fn increased_allowance_keeps_a_staged_checkpoint() {
    let f = Fixture::new();
    f.script("pre-commit", "exit 1");
    f.cmd().arg("run").assert().failure();
    f.script("pre-commit", "exit 0");
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "150"])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.finish();
}

#[test]
fn untitled_task_uses_a_stable_checkpoint_subject() {
    let f = Fixture::with_plan("### Task 1\n");
    f.finish();
    let output = Command::new("git")
        .current_dir(f.repo.path())
        .args(["log", "-1", "--format=%s"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"Task 1\n");
}

#[test]
fn checkpoint_recovery_rejects_an_unrelated_index_change() {
    let f = Fixture::new();
    f.fail_before_commit();
    f.repo.write("one.txt", "staged user edit\n");
    f.repo.git(&["add", "one.txt"]);
    f.repo.write("one.txt", "one\n");
    f.cmd().arg("run").assert().failure();
    let output = Command::new("git")
        .current_dir(f.repo.path())
        .args(["show", ":one.txt"])
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"staged user edit\n");
    assert!(f.state()["tasks"][0]["commit"].is_null());
}
