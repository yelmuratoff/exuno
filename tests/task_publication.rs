mod common;

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use common::Project;
use exuno::task::{Call, supervised};
use serde_json::{Value, json};
use tempfile::TempDir;

struct Fixture {
    repo: Project,
    remote: TempDir,
    bundle: PathBuf,
}

impl Fixture {
    fn reviewed() -> Self {
        let repo = Project::empty();
        repo.git(&["switch", "-q", "-c", "feature"]);
        repo.git(&["commit", "--allow-empty", "-qm", "Initial"]);
        let remote = tempfile::tempdir().unwrap();
        let init = repo
            .exuno()
            .args([
                "task",
                "init",
                "--slug",
                "publication",
                "--verify",
                "git diff --check",
            ])
            .assert()
            .success();
        let bundle = PathBuf::from(String::from_utf8_lossy(&init.get_output().stdout).trim());
        fs::write(bundle.join("plan.md"), "### Task 1: Add one\n").unwrap();
        let fixture = Self {
            repo,
            remote,
            bundle,
        };
        let mut call = Call {
            cwd: fixture.repo.path(),
            bundle: Some(&fixture.bundle),
            warn: &mut Vec::new(),
        };
        fixture
            .run(&["supervise", "--host", "codex", "--budget-cents", "0"])
            .success();
        fixture.run(&["submit-plan"]).success();
        fixture.run(&["approve", "plan"]).success();
        fixture.run(&["next"]).success();
        fixture.repo.write("one.txt", "one\n");
        fixture.run(&["verify"]).success();
        supervised::reviewed(&mut call, "1", "worker", "reviewer").unwrap();
        fixture.run(&["done", "1"]).success();
        fixture
            .run(&[
                "checkpoint",
                "--task",
                "1",
                "--message",
                "Add one",
                "--paths",
                "one.txt",
            ])
            .success();
        fixture.run(&["verify"]).success();
        supervised::reviewed(&mut call, "final", "worker", "other").unwrap();
        supervised::finalize(&mut call).unwrap();
        fixture
    }

    fn remote_path(&self) -> &str {
        self.remote.path().to_str().unwrap()
    }

    fn init_origin(&self) {
        self.repo.git(&["init", "--bare", "-q", self.remote_path()]);
        self.repo
            .git(&["remote", "add", "origin", self.remote_path()]);
    }

    fn run(&self, args: &[&str]) -> assert_cmd::assert::Assert {
        self.repo
            .exuno()
            .arg("task")
            .args(args)
            .arg("--bundle")
            .arg(&self.bundle)
            .assert()
    }

    fn phase(&self) -> Value {
        let state: Value =
            serde_json::from_slice(&fs::read(self.bundle.join("state.json")).unwrap()).unwrap();
        state["phase"].clone()
    }

    fn refs(&self) -> String {
        let out = Command::new("git")
            .current_dir(self.remote.path())
            .args(["for-each-ref", "--format=%(objectname) %(refname)"])
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8(out.stdout).unwrap()
    }
}

#[test]
fn supervised_push_stays_gated_until_the_exact_branch_is_confirmed() {
    let f = Fixture::reviewed();
    f.run(&["approve", "push"]).failure();
    f.init_origin();
    f.run(&["publish"]).failure();
    f.repo.git(&["tag", "-a", "extra", "-m", "extra"]);
    f.repo.git(&["config", "push.followTags", "true"]);
    f.repo
        .git(&["config", "remote.origin.push", "HEAD:refs/heads/other"]);
    let out = f.run(&["approve", "push", "--json"]).success();
    let approved: Value = serde_json::from_slice(&out.get_output().stdout).unwrap();
    assert_eq!(f.phase(), "awaiting_push_approval");
    assert!(f.refs().is_empty());
    for host in ["claude", "codex"] {
        let payload = json!({"hook_event_name":"PreToolUse","cwd":f.repo.path(),"tool_input":{"command":"git push origin HEAD:refs/heads/other"}});
        let hook = f
            .repo
            .exuno()
            .args(["task", "hook", host])
            .write_stdin(payload.to_string())
            .assert()
            .success();
        let response: Value = serde_json::from_slice(&hook.get_output().stdout).unwrap();
        assert_eq!(response["hookSpecificOutput"]["permissionDecision"], "deny");
    }
    f.run(&["status"]).success();
    f.run(&["resume-context"]).success();
    f.run(&["verify"]).failure();
    f.run(&["publish"]).success();
    assert_eq!(f.phase(), "done");
    assert_eq!(
        f.refs(),
        format!(
            "{} refs/heads/feature\n",
            approved["data"]["sha"].as_str().unwrap()
        )
    );
    f.run(&["publish"]).failure();
}

#[test]
fn origin_branch_and_revision_cannot_change_after_approval() {
    let f = Fixture::reviewed();
    f.init_origin();
    f.run(&["approve", "push"]).success();
    let alternate = tempfile::tempdir().unwrap();
    let other = alternate.path().to_str().unwrap();
    f.repo.git(&["init", "--bare", "-q", other]);
    f.repo
        .git(&["remote", "set-url", "--push", "origin", other]);
    f.run(&["publish"]).failure();
    f.repo.git(&[
        "remote",
        "set-url",
        "--add",
        "--push",
        "origin",
        f.remote_path(),
    ]);
    f.run(&["approve", "push"]).failure();
    f.run(&["publish"]).failure();
    f.repo
        .git(&["config", "--unset-all", "remote.origin.pushurl"]);
    f.repo.git(&["switch", "-q", "-c", "another"]);
    f.run(&["publish"]).failure();
    f.repo.git(&["switch", "-q", "feature"]);
    f.repo.write("one.txt", "different\n");
    f.run(&["publish"]).failure();
    f.repo.git(&["commit", "-qam", "Unapproved"]);
    f.run(&["publish"]).failure();
    assert!(f.refs().is_empty());
    assert_eq!(f.phase(), "awaiting_push_approval");
}

#[test]
fn retry_recovers_after_a_failed_lookup_and_an_already_completed_push() {
    let f = Fixture::reviewed();
    f.repo.git(&["remote", "add", "origin", f.remote_path()]);
    f.run(&["approve", "push"]).success();
    f.run(&["publish"]).failure();
    assert_eq!(f.phase(), "awaiting_push_approval");
    f.repo.git(&["init", "--bare", "-q", f.remote_path()]);
    f.repo
        .git(&["push", "--quiet", "origin", "HEAD:refs/heads/feature"]);
    let published = f.refs();
    f.run(&["publish"]).success();
    assert_eq!(f.phase(), "done");
    assert_eq!(f.refs(), published);
}

#[test]
fn push_rewrites_cannot_redirect_an_explicit_push_url() {
    let f = Fixture::reviewed();
    f.init_origin();
    f.repo
        .git(&["remote", "set-url", "--push", "origin", f.remote_path()]);
    f.run(&["approve", "push"]).success();
    let alternate = tempfile::tempdir().unwrap();
    let other = alternate.path().to_str().unwrap();
    f.repo.git(&["init", "--bare", "-q", other]);
    f.repo.git(&[
        "config",
        &format!("url.{other}.pushInsteadOf"),
        f.remote_path(),
    ]);
    f.run(&["publish"]).success();
    assert!(!f.refs().is_empty());
    let out = Command::new("git")
        .current_dir(other)
        .arg("for-each-ref")
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(
        out.stdout.is_empty(),
        "a second URL rewrite redirected the push"
    );
}

#[test]
fn block_and_resume_revoke_publication() {
    let f = Fixture::reviewed();
    f.init_origin();
    f.run(&["approve", "push"]).success();
    f.run(&["block", "--reason", "reconsider"]).success();
    f.run(&["publish"]).failure();
    f.run(&["resume"]).success();
    f.run(&["publish"]).failure();
    assert!(f.refs().is_empty());
}
