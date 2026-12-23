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
        Self::with_plan(
            budget,
            launch,
            "Shared rules\n### Task 1: Add one\nFirst body\n### Task 2: Add two\nSecond body\n",
        )
    }

    fn with_plan(budget: &str, launch: bool, plan: &str) -> Self {
        Self::with_limits(budget, launch, plan, &[])
    }

    fn with_limits(budget: &str, launch: bool, plan: &str, limits: &[&str]) -> Self {
        Self::with_verify(budget, launch, plan, limits, "git diff --check")
    }

    fn with_verify(budget: &str, launch: bool, plan: &str, limits: &[&str], verify: &str) -> Self {
        let fixture = Self::supervised(budget, launch, plan, limits, verify);
        for args in [&["submit-plan"][..], &["approve", "plan"]] {
            fixture.cmd().args(args).assert().success();
        }
        fixture
    }

    fn supervised(budget: &str, launch: bool, plan: &str, limits: &[&str], verify: &str) -> Self {
        let repo = Project::empty();
        repo.git(&["switch", "-q", "-c", "feature"]);
        repo.git(&["commit", "--allow-empty", "-qm", "Initial"]);
        let home = tempfile::tempdir().unwrap();
        let init = repo
            .exuno()
            .args(["task", "init", "--slug", "pair", "--verify", verify])
            .assert()
            .success();
        let bundle = PathBuf::from(String::from_utf8_lossy(&init.get_output().stdout).trim());
        fs::write(bundle.join("plan.md"), plan).unwrap();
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
        setup.args(limits);
        if launch {
            setup.arg("--launch-agent");
        }
        setup.assert().success();
        fixture
    }

    /// Puts a `git` first on the PATH that runs `script` before the real one.
    fn wrap_git(&self, script: &str) {
        let git = self.home.path().join("git");
        fs::write(
            &git,
            format!("#!/bin/sh\n{script}\nexec /usr/bin/git \"$@\"\n"),
        )
        .unwrap();
        fs::set_permissions(git, fs::Permissions::from_mode(0o700)).unwrap();
    }

    /// Installs a commit-msg hook that refuses a subject longer than `max` characters.
    fn limit_subjects(&self, max: usize) {
        self.commit_msg_hook(&format!(
            "if [ ${{#subject}} -gt {max} ]; then\n  echo \"commit-msg: the subject has ${{#subject}} characters\" >&2\n  exit 1\nfi"
        ));
    }

    /// Installs a commit-msg hook that runs `body` with the message's first line in `$subject`.
    fn commit_msg_hook(&self, body: &str) {
        let hook = self.repo.join(".git/hooks/commit-msg");
        fs::write(
            &hook,
            format!("#!/bin/sh\nsubject=$(head -n 1 \"$1\")\n{body}\n"),
        )
        .unwrap();
        fs::set_permissions(hook, fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn scratch_left(&self) -> bool {
        fs::read_dir(&self.bundle).unwrap().any(|e| {
            e.unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("commit-msg-check")
        })
    }

    fn stub(&self, body: &str) {
        let agent = self.home.path().join("claude");
        fs::write(&agent,format!(r#"#!/bin/sh
set -eu
prompt=$(cat)
printf '%s' "$prompt" > "$HOME/prompt-$$"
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

    /// Appends each call's role and arguments to `$HOME/calls`; `second` runs in the task 2 builder.
    fn stub_logging_calls(&self, second: &str) {
        self.stub(&format!(
            r#"case "$prompt" in
  *"Independent reviewer."*) role=review result=APPROVED ;;
  *"Scope: task 1 only"*) role=build1; echo one > one.txt ;;
  *) role=build2 ;;
esac
echo "$role $*" >> "$HOME/calls"
if [ "$role" = build2 ]; then {second}; fi"#
        ));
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

    fn prompt(&self, session: &Value) -> String {
        let pid = session.as_str().unwrap().strip_prefix("id-").unwrap();
        fs::read_to_string(self.home.path().join(format!("prompt-{pid}"))).unwrap()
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
    for session in job["sessions"].as_array().unwrap() {
        let prompt = f.prompt(session);
        assert!(prompt.contains("Shared rules"));
        let first = prompt.contains("Scope: task 1 only");
        let second = prompt.contains("Scope: task 2 only");
        if first || second {
            assert!(prompt.contains(&f.bundle.join("plan.md").display().to_string()));
        }
        assert_eq!(prompt.contains("First body"), !second);
        assert_eq!(prompt.contains("Second body"), !first);
    }
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    assert!(f.bundle.join("final-review.md").exists());
    f.repo.write("two.txt", "changed");
    f.cmd().args(["approve", "push"]).assert().failure();
}

#[test]
fn each_role_runs_on_its_approved_model_and_an_unset_role_on_the_host_default() {
    let f = Fixture::with_limits(
        "100",
        false,
        "### Task 1: Add one\n### Task 2: Add two\n",
        &["--builder-model", "sonnet", "--reviewer-model", "haiku"],
    );
    f.stub(
        r#"case "$prompt" in
  *"Independent reviewer."*"Scope: the complete branch"*) role=final result=APPROVED ;;
  *"Independent reviewer."*) role=review result=APPROVED ;;
  *"Scope: task 1 only"*) role=build; echo one > one.txt ;;
  *"Scope: task 2 only"*) role=build; echo two > two.txt ;;
  *) exit 20 ;;
esac
echo "$role $*" >> "$HOME/calls""#,
    );
    f.run().assert().success();
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    let calls = fs::read_to_string(f.home.path().join("calls")).unwrap();
    let models: Vec<_> = calls
        .lines()
        .map(|call| {
            let (role, args) = call.split_once(' ').unwrap();
            let model = args.split_once("--model ").map(|(_, rest)| rest);
            (role, model)
        })
        .collect();
    assert_eq!(
        models,
        [
            ("build", Some("sonnet")),
            ("review", Some("haiku")),
            ("build", Some("sonnet")),
            ("review", Some("haiku")),
            ("final", None),
        ]
    );
}

#[test]
fn a_reapproved_model_reaches_later_calls_without_replaying_a_finished_task() {
    let f = Fixture::with_limits(
        "100",
        false,
        "### Task 1: Add one\n### Task 2: Add two\n",
        &["--builder-model", "sonnet"],
    );
    let stub = |second: &str| f.stub_logging_calls(second);
    stub("exit 1");
    f.run().assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    let calls = f.home.path().join("calls");
    let first = fs::read_to_string(&calls).unwrap();
    assert!(
        first
            .lines()
            .all(|call| { call.starts_with("review ") != call.ends_with("--model sonnet") })
    );
    fs::remove_file(&calls).unwrap();
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "100"])
        .args(["--builder-model", "opus", "--reviewer-model", "haiku"])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.run().assert().failure();
    let spent = fs::read_to_string(&calls).unwrap();
    assert_eq!(spent.lines().count(), 1, "{spent}");
    assert!(spent.trim_end().ends_with("--model opus"), "{spent}");
    fs::remove_file(&calls).unwrap();
    f.cmd().arg("resume").assert().success();
    stub("echo two > two.txt");
    f.run().assert().success();
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    let later: Vec<_> = fs::read_to_string(&calls)
        .unwrap()
        .lines()
        .map(|call| {
            let (role, args) = call.split_once(' ').unwrap();
            let model = args.split_once("--model ").map(|(_, rest)| rest.to_owned());
            (role.to_owned(), model)
        })
        .collect();
    assert_eq!(
        later,
        [
            ("build2".to_owned(), Some("opus".to_owned())),
            ("review".to_owned(), Some("haiku".to_owned())),
            ("review".to_owned(), None),
        ]
    );
}

#[test]
fn web_research_turned_on_while_blocked_reaches_only_later_builders() {
    let f = Fixture::with_plan("100", false, "### Task 1: Add one\n### Task 2: Add two\n");
    let stub = |second: &str| f.stub_logging_calls(second);
    stub("exit 1");
    f.run().assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    let calls = f.home.path().join("calls");
    let offline = fs::read_to_string(&calls).unwrap();
    assert!(!offline.contains("Web"), "{offline}");
    fs::remove_file(&calls).unwrap();
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "100"])
        .args(["--web-research", "on"])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.run().assert().failure();
    let spent = fs::read_to_string(&calls).unwrap();
    assert_eq!(spent.lines().count(), 1, "{spent}");
    assert!(
        spent.starts_with("build2 --allowedTools WebSearch,WebFetch "),
        "{spent}"
    );
    assert!(spent.contains("Edit,Write,WebSearch,WebFetch"), "{spent}");
    fs::remove_file(&calls).unwrap();
    f.cmd().arg("resume").assert().success();
    stub("echo two > two.txt");
    f.run().assert().success();
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    let later = fs::read_to_string(&calls).unwrap();
    let roles: Vec<_> = later
        .lines()
        .map(|call| (call.split_once(' ').unwrap().0, call.contains("Web")))
        .collect();
    assert_eq!(
        roles,
        [("build2", true), ("review", false), ("review", false)]
    );
}

#[test]
fn a_fixing_builder_learns_its_attempt_and_its_reports_and_is_told_to_research_only_with_web_research()
 {
    for web in [false, true] {
        let research: &[&str] = if web { &["--web-research", "on"] } else { &[] };
        let f = Fixture::with_limits(
            "100",
            false,
            "### Task 1: Add one\n### Task 2: Add two\n",
            research,
        );
        f.stub(
            r#"case "$prompt" in
  *"Independent reviewer."*"Scope: task 2 only"*)
    if [ -e "$HOME/reviewed" ]; then result=APPROVED; else touch "$HOME/reviewed"; result='CHANGES\nRename nothing.'; fi ;;
  *"Independent reviewer."*) result=APPROVED ;;
  *"Scope: task 1 only"*) echo one > one.txt ;;
  *"Scope: task 2 only"*) echo two > two.txt ;;
  *) exit 20 ;;
esac"#,
        );
        f.run().assert().success();
        let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
        let prompts: Vec<_> = job["sessions"]
            .as_array()
            .unwrap()
            .iter()
            .map(|session| f.prompt(session))
            .collect();
        let builders: Vec<_> = prompts
            .iter()
            .filter(|p| !p.starts_with("Independent reviewer."))
            .collect();
        assert_eq!(builders.len(), 3, "{web}");
        let fixes: Vec<_> = builders
            .iter()
            .map(|p| p.contains("This is fix 1 of at most 15 for this scope."))
            .collect();
        assert_eq!(fixes, [false, false, true], "{web}");
        let attempts = format!("attempt-3.md to attempt-4.md in {},", f.bundle.display());
        assert!(builders[2].contains(&attempts), "{web}");
        let review = fs::read_to_string(f.bundle.join("attempt-4.md")).unwrap();
        assert!(review.starts_with("CHANGES"), "{review}");
        assert!(
            builders[2].contains("Feedback: CHANGES\nRename nothing."),
            "{web}"
        );
        assert_eq!(
            builders[2].contains("research the failure on the web first"),
            web
        );
        for prompt in &prompts {
            let builder = !prompt.starts_with("Independent reviewer.");
            assert_eq!(
                prompt.contains("Web search is available."),
                web && builder,
                "{web}"
            );
            if !builder {
                assert!(!prompt.contains("This is fix"), "{web}");
            }
        }
    }
}

#[test]
fn a_run_registered_before_role_models_takes_a_model_without_losing_its_progress() {
    let f = Fixture::with_plan("100", false, "### Task 1: Add one\n### Task 2: Add two\n");
    f.stub_logging_calls("exit 1");
    f.run().assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    let mut job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    job.as_object_mut().unwrap().remove("models").unwrap();
    fs::write(f.job(), serde_json::to_vec(&job).unwrap()).unwrap();
    let calls = f.home.path().join("calls");
    fs::remove_file(&calls).unwrap();
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "100"])
        .args(["--builder-model", "opus"])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.run().assert().failure();
    let spent = fs::read_to_string(&calls).unwrap();
    assert_eq!(spent.lines().count(), 1, "{spent}");
    assert!(spent.trim_end().ends_with("--model opus"), "{spent}");
}

#[test]
fn a_run_registered_before_repeat_detection_finishes_after_reapproval() {
    let f = Fixture::with_plan("100", false, "### Task 1: Add one\n### Task 2: Add two\n");
    f.stub_logging_calls("exit 1");
    f.run().assert().failure();
    assert_eq!(f.state()["phase"], "blocked");
    let mut job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    let record = job.as_object_mut().unwrap();
    for field in ["findings", "failure", "repeats", "held"] {
        record.remove(field).unwrap();
    }
    fs::write(f.job(), serde_json::to_vec(&job).unwrap()).unwrap();
    f.stub_logging_calls("echo two > two.txt");
    f.cmd()
        .args(["supervise", "--host", "claude", "--budget-cents", "101"])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.run().assert().success();
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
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
fn shared_sections_after_tasks_reach_every_worker() {
    let f = Fixture::with_plan(
        "100",
        false,
        "### Task 1: Add one\n### Task 2: Add two\n## Shared checks\nRun both checks\n",
    );
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    for session in job["sessions"].as_array().unwrap() {
        assert!(f.prompt(session).contains("Run both checks"));
    }
}

#[test]
fn final_review_changes_are_verified_committed_and_reviewed_again() {
    let f = Fixture::new();
    f.stub(r#"case "$prompt" in
    *"Independent reviewer."*"Scope: the complete"*) if test -f fix.txt; then result=APPROVED; else result=CHANGES; fi ;;
    *"Independent reviewer."*) result=APPROVED ;;
    *"Scope: task 1 only"*) echo one > one.txt ;;
    *"Scope: task 2 only"*) echo two > two.txt ;;
    *"First body"*"Second body"*"Feedback: CHANGES"*) echo fixed > fix.txt ;;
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
    assert_eq!(job["calls"], 9);
    assert_eq!(job["restarts"], 0);
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
}

#[test]
fn failures_exhaust_retries_without_approving_anything() {
    let f = Fixture::new();
    f.stub("exit 1");
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr);
    assert!(
        stderr.contains("agent failed with exit status: 1 (restart limit 5 reached)"),
        "{stderr}"
    );
    assert!(!stderr.contains("internal error"), "{stderr}");
    assert_eq!(f.state()["phase"], "blocked");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 6);
    assert_eq!(job["restarts"], 5);
    assert!(job["remaining"].as_u64().unwrap() < 100);
    f.cmd().arg("recover").assert().success();
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn custom_call_limit_stops_fixes_before_the_next_dispatch() {
    let f = Fixture::with_limits("100", false, "### Task 1: One\n", &["--max-calls", "3"]);
    f.stub("result=done");
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr);
    assert!(stderr.contains("agent call limit"), "{stderr}");
    assert!(!stderr.contains("internal error"), "{stderr}");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 3);
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn a_spent_budget_stops_as_a_limit_before_any_call() {
    let f = Fixture::configured("1", false);
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr);
    assert!(stderr.contains("approved budget exhausted"), "{stderr}");
    assert!(!stderr.contains("internal error"), "{stderr}");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 0);
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn a_title_the_commit_msg_hook_refuses_stops_the_plan_before_any_work() {
    let long = "### Task 1: Add one\nFirst body\n### Task 2: Add the second file\nSecond body\n";
    let f = Fixture::supervised("100", false, long, &[], "git diff --check");
    f.limit_subjects(15);
    let refused = f.cmd().arg("submit-plan").assert().failure();
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(stderr.contains("Task 2: Add the second file"), "{stderr}");
    assert!(stderr.contains("the subject has 19 characters"), "{stderr}");
    assert!(!f.scratch_left());
    assert!(!stderr.contains("Task 1"), "{stderr}");
    assert_eq!(f.state()["phase"], "planning");
    let short = "### Task 1: Add one\nFirst body\n### Task 2: Add two\nSecond body\n";
    fs::write(f.bundle.join("plan.md"), short).unwrap();
    f.cmd().arg("submit-plan").assert().success();
    fs::write(f.bundle.join("plan.md"), long).unwrap();
    let refused = f.cmd().args(["approve", "plan"]).assert().failure();
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(stderr.contains("Task 2: Add the second file"), "{stderr}");
    assert_eq!(f.state()["phase"], "awaiting_plan_approval");
}

#[test]
fn a_title_is_checked_as_the_subject_its_checkpoint_gets() {
    let plan = "### Task 1\nFirst body\n### Task 2: Add two\nSecond body\n";
    let f = Fixture::supervised("100", false, plan, &[], "git diff --check");
    f.commit_msg_hook(
        "if [ -z \"$subject\" ]; then\n  echo \"commit-msg: empty subject\" >&2\n  exit 1\nfi",
    );
    f.cmd().arg("submit-plan").assert().success();
    f.commit_msg_hook("printf '\\nChange-Id: I123\\n' >> \"$1\"");
    fs::write(
        f.bundle.join("plan.md"),
        "### Task 1: Add one\nFirst body\n### Task 2: Add two\nSecond body\n",
    )
    .unwrap();
    let refused = f.cmd().args(["approve", "plan"]).assert().code(2);
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(stderr.contains("Task 1: Add one"), "{stderr}");
    assert!(stderr.contains("Change-Id: I123"), "{stderr}");
    assert!(!f.scratch_left());
    f.commit_msg_hook("rm -f \"$1\"");
    let refused = f.cmd().args(["approve", "plan"]).assert().code(2);
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(stderr.contains("removes the message file"), "{stderr}");
}

#[test]
fn titles_go_unchecked_when_git_cannot_run_hooks() {
    let plan = "### Task 1: Add one file\nFirst body\n### Task 2: Add two\nSecond body\n";
    let f = Fixture::supervised("100", false, plan, &[], "git diff --check");
    f.limit_subjects(10);
    f.wrap_git(
        r#"for arg; do
  if [ "$arg" = hook ]; then
    echo "git: «hook» не является командой git. Смотрите «git --help»." >&2
    exit 1
  fi
done"#,
    );
    f.cmd().arg("submit-plan").assert().success();
    f.cmd().args(["approve", "plan"]).assert().success();
    assert!(!f.scratch_left());
    let refused = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(stderr.contains("the subject has 12 characters"), "{stderr}");
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn titles_are_checked_whatever_code_git_help_exits_with() {
    let plan = "### Task 1: Add one file\nFirst body\n### Task 2: Add two\nSecond body\n";
    for code in [0, 129] {
        let f = Fixture::supervised("100", false, plan, &[], "git diff --check");
        f.limit_subjects(10);
        f.wrap_git(&format!(
            "for arg; do\n  if [ \"$arg\" = -h ]; then exit {code}; fi\ndone"
        ));
        let refused = f.cmd().arg("submit-plan").assert().failure();
        let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
        assert!(
            stderr.contains("the subject has 12 characters"),
            "{code}: {stderr}"
        );
    }
}

#[test]
fn a_checkpoint_the_commit_msg_hook_refused_commits_under_a_new_subject() {
    let f = Fixture::with_plan(
        "100",
        false,
        "### Task 1: Add one file\nFirst body\n### Task 2: Add two\nSecond body\n",
    );
    f.limit_subjects(10);
    let rename = |task: &str, message: &str| {
        f.cmd()
            .args(["checkpoint", "--task", task, "--message", message])
            .assert()
    };
    let early = rename("1", "One").code(2);
    let stderr = String::from_utf8_lossy(&early.get_output().stderr);
    assert!(stderr.contains("checkpoint needs --paths"), "{stderr}");
    let refused = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
    assert!(stderr.contains("the subject has 12 characters"), "{stderr}");
    assert!(
        stderr.contains(&format!(
            "exuno task checkpoint --task 1 --message <subject> --bundle \"{}\"",
            f.bundle.canonicalize().unwrap().display()
        )),
        "{stderr}"
    );
    assert_eq!(f.state()["phase"], "blocked");
    for (task, message, reason) in [
        ("2", "Two", "task 2 has no unfinished checkpoint"),
        ("1", "Still too long", "the subject has 14 characters"),
        ("1", "One\n\nBody", "--message must be one line"),
        ("1", "One\rBody", "--message must be one line"),
    ] {
        let refused = rename(task, message).code(2);
        let stderr = String::from_utf8_lossy(&refused.get_output().stderr);
        assert!(stderr.contains(reason), "{stderr}");
    }
    rename("1", "One").success();
    assert_eq!(f.state()["phase"], "blocked");
    let journal = fs::read_to_string(f.bundle.join("journal.jsonl")).unwrap();
    let renamed: Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(renamed["cmd"], "checkpoint");
    assert_eq!(renamed["task"], "1");
    assert_eq!(renamed["detail"]["message"], "One");
    f.cmd().arg("resume").assert().success();
    f.run().assert().success();
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
    let log = std::process::Command::new("git")
        .args(["log", "--format=%s"])
        .current_dir(f.repo.path())
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&log.stdout),
        "Add two\nOne\nInitial\n"
    );
}

#[test]
fn renaming_a_checkpoint_needs_a_blocked_task_and_a_commit_still_to_make() {
    let f = Fixture::with_plan(
        "100",
        false,
        "### Task 1: Add one file\nFirst body\n### Task 2: Add two\nSecond body\n",
    );
    let rename = |message: &str| {
        let refused = f
            .cmd()
            .args(["checkpoint", "--task", "1", "--message", message])
            .assert()
            .code(2);
        String::from_utf8_lossy(&refused.get_output().stderr).into_owned()
    };
    let plan = fs::read_to_string(f.bundle.join("plan.md")).unwrap();
    fs::write(f.bundle.join("plan.md"), "### Task 1: Changed\nBody\n").unwrap();
    assert!(rename("One").contains("checkpoint needs --paths"));
    assert_eq!(f.state()["phase"], "executing");
    fs::write(f.bundle.join("plan.md"), &plan).unwrap();
    f.cmd()
        .args(["block", "--reason", "wait"])
        .assert()
        .success();
    assert!(rename("One").contains("task 1 has no unfinished checkpoint"));
    f.cmd().arg("resume").assert().success();
    f.limit_subjects(10);
    f.run().assert().failure();
    f.commit_msg_hook(
        "if [ \"$subject\" = One ]; then\n  git update-ref HEAD \"$(git commit-tree -p HEAD -m moved 'HEAD^{tree}')\"\nfi",
    );
    let stderr = rename("One");
    assert!(stderr.contains("no longer starts from HEAD"), "{stderr}");
}

#[test]
fn raising_a_blocked_limit_preserves_spending_and_other_limits() {
    let f = Fixture::with_limits(
        "100",
        false,
        "### Task 1: One\n",
        &["--max-calls", "3", "--max-restarts", "0"],
    );
    f.stub("exit 1");
    f.run().assert().failure();
    let job = || serde_json::from_slice::<Value>(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job()["calls"], 1);
    f.cmd()
        .args([
            "supervise",
            "--host",
            "claude",
            "--budget-cents",
            "100",
            "--max-calls",
            "4",
        ])
        .assert()
        .success();
    assert_eq!(f.state()["phase"], "awaiting_plan_approval");
    assert_eq!(f.state()["execution"]["limits"]["max_restarts"], 0);
    f.run().assert().failure();
    f.cmd().args(["approve", "plan"]).assert().success();
    f.stub(
        r#"case "$prompt" in
    *"Independent reviewer."*) result=APPROVED ;;
    *) echo one > one.txt ;;
    esac"#,
    );
    f.run().assert().success();
    assert_eq!(job()["calls"], 4);
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
}

#[test]
fn repeated_empty_builds_stop_after_fifteen_fixes() {
    let f = Fixture::new();
    f.stub("result=done");
    f.run().assert().failure();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["fixes"], 15);
    assert_eq!(job["calls"], 16);
    assert_eq!(f.state()["phase"], "blocked");
}

const REJECT_BAD: &str =
    r#"if [ -e bad.txt ]; then echo "error: bad.txt holds $(cat bad.txt)"; exit 3; fi"#;

/// Logs each call as `<role> <arguments>`; the builder writes `$builds` into bad.txt.
fn stub_bad_builds(f: &Fixture, builds: &str) {
    f.stub(&format!(
        r#"case "$prompt" in
  *"Independent reviewer."*) role=review result=APPROVED ;;
  *) role=build; n=$(ls "$HOME"/prompt-* | wc -l); echo {builds} > bad.txt ;;
esac
echo "$role $*" >> "$HOME/calls""#
    ));
}

#[test]
fn the_same_verification_failure_stops_the_step_and_escalates_the_builder_first() {
    let f = Fixture::with_verify(
        "100",
        false,
        "### Task 1: One\n",
        &["--builder-model", "sonnet", "--final-review-model", "opus"],
        REJECT_BAD,
    );
    stub_bad_builds(&f, "attempt $n");
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr).into_owned();
    assert!(
        stderr.contains(
            "verification failed the same way 3 times in a row (error: bad.txt holds attempt "
        ),
        "{stderr}"
    );
    assert!(!stderr.contains("internal error"), "{stderr}");
    assert_eq!(f.state()["phase"], "blocked");
    let calls = fs::read_to_string(f.home.path().join("calls")).unwrap();
    let models: Vec<_> = calls
        .lines()
        .map(|call| call.split_once("--model ").map(|(_, model)| model))
        .collect();
    assert_eq!(
        models,
        [Some("sonnet"), Some("sonnet"), Some("opus")],
        "{calls}"
    );
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    let last = f.prompt(job["sessions"].as_array().unwrap().last().unwrap());
    assert!(last.contains("Verification failed the same way after the last fix"));

    f.cmd().arg("resume").assert().success();
    f.run().assert().failure();
    let calls = fs::read_to_string(f.home.path().join("calls")).unwrap();
    assert_eq!(calls.lines().count(), 4, "{calls}");
    assert!(
        calls.lines().last().unwrap().ends_with("--model opus"),
        "{calls}"
    );
    assert_eq!(f.state()["phase"], "blocked");
}

#[test]
fn changing_failures_run_to_the_fix_limit_and_escalate_from_the_fourth_fix() {
    let f = Fixture::with_verify(
        "100",
        false,
        "### Task 1: One\n",
        &[
            "--builder-model",
            "sonnet",
            "--final-review-model",
            "opus",
            "--max-fixes",
            "5",
        ],
        REJECT_BAD,
    );
    stub_bad_builds(&f, "$(printf 'x%.0s' $(seq 1 $n))");
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr).into_owned();
    assert!(stderr.contains("still failing after 5 fixes"), "{stderr}");
    let calls = fs::read_to_string(f.home.path().join("calls")).unwrap();
    let models: Vec<_> = calls
        .lines()
        .map(|call| call.split_once("--model ").map(|(_, model)| model))
        .collect();
    assert_eq!(
        models,
        [
            Some("sonnet"),
            Some("sonnet"),
            Some("sonnet"),
            Some("sonnet"),
            Some("opus"),
            Some("opus")
        ],
        "{calls}"
    );
}

#[test]
fn findings_that_hit_the_fix_limit_are_kept_for_the_next_review() {
    let f = Fixture::with_limits("100", false, "### Task 1: Add one\n", &["--max-fixes", "1"]);
    f.stub(
        r#"case "$prompt" in
  *"Independent reviewer."*)
    if [ -e "$HOME/reviewed" ]; then result='CHANGES\nSecond finding.'; else touch "$HOME/reviewed"; result='CHANGES\nFirst finding.'; fi ;;
  *"Scope: task 1 only"*) echo one > one.txt ;;
  *) exit 20 ;;
esac"#,
    );
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr).into_owned();
    assert!(stderr.contains("still failing after 1 fixes"), "{stderr}");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["findings"], "CHANGES\nSecond finding.");
}

fn raise_max_fixes(f: &Fixture, max: &str) {
    f.cmd()
        .args([
            "supervise",
            "--host",
            "claude",
            "--budget-cents",
            "100",
            "--max-fixes",
            max,
        ])
        .assert()
        .success();
    f.cmd().args(["approve", "plan"]).assert().success();
}

#[test]
fn findings_at_the_fix_limit_go_to_a_builder_once_the_limit_is_raised() {
    let f = Fixture::with_limits("100", false, "### Task 1: Add one\n", &["--max-fixes", "1"]);
    f.stub(
        r#"case "$prompt" in
  *"Independent reviewer."*)
    n=$(cat "$HOME/reviews" 2>/dev/null || echo 0); n=$((n + 1)); echo "$n" > "$HOME/reviews"
    case "$n" in 1) result='CHANGES\nFirst finding.' ;; 2) result='CHANGES\nSecond finding.' ;; *) result=APPROVED ;; esac ;;
  *"Scope: task 1 only"*) echo one > one.txt ;;
  *) exit 20 ;;
esac"#,
    );
    f.run().assert().failure();
    let job = || serde_json::from_slice::<Value>(&fs::read(f.job()).unwrap()).unwrap();
    let blocked = job()["sessions"].as_array().unwrap().len();

    f.cmd().arg("resume").assert().success();
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr).into_owned();
    assert!(stderr.contains("still failing after 1 fixes"), "{stderr}");
    assert!(!stderr.contains("internal error"), "{stderr}");
    assert_eq!(job()["sessions"].as_array().unwrap().len(), blocked);

    raise_max_fixes(&f, "2");
    f.run().assert().success();
    let prompts: Vec<_> = job()["sessions"].as_array().unwrap()[blocked..]
        .iter()
        .map(|s| f.prompt(s))
        .collect();
    assert!(
        !prompts[0].starts_with("Independent reviewer.")
            && prompts[0].contains("This is fix 2 of at most 2")
            && prompts[0].contains("Feedback: CHANGES\nSecond finding."),
        "{}",
        prompts[0]
    );
    assert!(
        prompts[1].contains("Earlier findings for this scope:\nCHANGES\nSecond finding.\n"),
        "{}",
        prompts[1]
    );
}

#[test]
fn a_repeat_at_the_fix_limit_gets_a_new_build_once_the_limit_is_raised() {
    let f = Fixture::with_verify(
        "100",
        false,
        "### Task 1: One\n",
        &["--max-fixes", "1"],
        REJECT_BAD,
    );
    stub_bad_builds(&f, "same");
    f.run().assert().failure();
    let builds = || {
        fs::read_to_string(f.home.path().join("calls"))
            .unwrap()
            .lines()
            .filter(|call| call.starts_with("build"))
            .count()
    };
    assert_eq!(builds(), 2);

    raise_max_fixes(&f, "3");
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr).into_owned();
    assert!(
        stderr.contains("verification failed the same way 3 times in a row"),
        "{stderr}"
    );
    assert_eq!(builds(), 3);
}

#[test]
fn a_builder_that_reports_blocked_stops_the_run_without_another_call() {
    let f = Fixture::new();
    f.stub(
        r#"case "$prompt" in
  *"Scope: task 1 only"*) echo one > one.txt; result='BLOCKED\nVision is unavailable in the sandbox' ;;
  *) exit 20 ;;
esac"#,
    );
    let result = f.run().assert().failure();
    let stderr = String::from_utf8_lossy(&result.get_output().stderr).into_owned();
    assert!(
        stderr.contains("the builder reported a blocker: Vision is unavailable in the sandbox"),
        "{stderr}"
    );
    assert!(!stderr.contains("internal error"), "{stderr}");
    assert_eq!(f.state()["phase"], "blocked");
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 1);
}

#[test]
fn a_re_review_checks_the_earlier_findings_instead_of_starting_over() {
    let f = Fixture::with_plan("100", false, "### Task 1: Add one\n");
    f.stub(
        r#"case "$prompt" in
  *"Independent reviewer."*)
    if [ -e "$HOME/reviewed" ]; then result=APPROVED; else touch "$HOME/reviewed"; result='CHANGES\nName the file two.'; fi ;;
  *"Scope: task 1 only"*) echo one > one.txt ;;
  *) exit 20 ;;
esac"#,
    );
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    let reviews: Vec<_> = job["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| f.prompt(s))
        .filter(|p| p.starts_with("Independent reviewer.") && p.contains("Scope: task 1 only"))
        .collect();
    assert_eq!(reviews.len(), 2);
    assert!(!reviews[0].contains("This is a re-review"));
    assert!(
        reviews[1]
            .contains("This is a re-review after fixes. Earlier findings for this scope:\nCHANGES\nName the file two.\n"),
        "{}",
        reviews[1]
    );
    let finals: Vec<_> = job["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| f.prompt(s))
        .filter(|p| p.contains("Scope: the complete branch"))
        .collect();
    assert!(finals.iter().all(|p| !p.contains("This is a re-review")));
}

#[test]
fn each_task_gets_its_own_restart_allowance() {
    let f = Fixture::configured("10000", false);
    f.stub(
        r#"case "$prompt" in
    *"Independent reviewer."*) result=APPROVED ;;
    *"Scope: task 1 only"*) name=one ;;
    *"Scope: task 2 only"*) name=two ;;
    esac
    if test "$result" != APPROVED; then
        for i in 1 2 3; do
            if test ! -f "$HOME/$name-$i"; then touch "$HOME/$name-$i"; exit 1; fi
        done
        echo "$name" > "$name.txt"
    fi"#,
    );
    f.run().assert().success();
    let job: Value = serde_json::from_slice(&fs::read(f.job()).unwrap()).unwrap();
    assert_eq!(job["calls"], 11);
    assert_eq!(job["restarts"], 0);
    assert_eq!(f.state()["phase"], "awaiting_push_approval");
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
    for _ in 0..1200 {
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
