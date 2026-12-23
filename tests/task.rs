//! `exuno task`: the lifecycle of one planned agent task, through the binary.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::{Duration, SystemTime};

use assert_cmd::Command;
use common::Project;
use serde_json::Value;

const SESSION_VARS: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
];

/// `exuno task` with the developer's environment scrubbed, no host session,
/// and a working directory outside this checkout.
fn task() -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_exuno"));
    common::scrub(&mut command);
    for var in SESSION_VARS {
        command.env_remove(var);
    }
    command.env(
        "XDG_CONFIG_HOME",
        std::env::temp_dir().join("exuno-task-tests-absent-xdg-config"),
    );
    command.current_dir(std::env::temp_dir()).arg("task");
    command
}

fn stdout(output: &Output) -> String {
    String::from_utf8(output.stdout.clone()).unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8(output.stderr.clone()).unwrap()
}

fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/task")
        .join(name)
}

fn usage_of(path: &Path) -> Output {
    task()
        .args(["context-usage", "--transcript"])
        .arg(path)
        .output()
        .unwrap()
}

fn claude_line(tokens: u64) -> String {
    format!(
        "{{\"type\":\"assistant\",\"isSidechain\":false,\"message\":{{\"usage\":{{\"input_tokens\":{tokens},\"cache_creation_input_tokens\":0,\"cache_read_input_tokens\":0}}}}}}\n"
    )
}

#[test]
fn task_without_a_command_and_task_help_print_the_shared_layout() {
    let bare = task().output().unwrap();
    let help = task().arg("--help").output().unwrap();
    assert_eq!(bare.status.code(), Some(0));
    assert_eq!(help.status.code(), Some(0));
    assert_eq!(stdout(&bare), stdout(&help));
    let text = stdout(&help);
    assert!(
        text.starts_with("\n  exuno task — carry a planned agent task across context resets\n\n  USAGE\n    exuno task init --slug <slug> --verify <command>\n"),
        "{text}"
    );
    assert!(text.contains("\n  EXIT STATUS\n"), "{text}");
    assert!(
        text.contains("\n    124   verify: the command outlived --timeout\n"),
        "{text}"
    );
    assert_eq!(stderr(&help), "");
}

#[test]
fn exuno_help_lists_task() {
    let mut command = Command::new(env!("CARGO_BIN_EXE_exuno"));
    common::scrub(&mut command);
    let output = command.arg("help").output().unwrap();
    assert!(
        stdout(&output)
            .contains("\n    task           Carry a planned agent task across context resets\n")
    );
}

#[test]
fn options_are_read_before_the_command_and_with_an_equals_sign() {
    let path = fixture("claude-transcript.jsonl");
    let output = task()
        .arg("--json")
        .arg("context-usage")
        .arg(format!("--transcript={}", path.display()))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        "{\"apiVersion\":\"exuno-task/v1\",\"data\":{\"format\":\"claude\",\"tokens\":280433},\"type\":\"context-usage\"}\n"
    );
}

#[test]
fn a_failure_prints_one_error_line_and_exits_with_its_status() {
    let missing = std::env::temp_dir().join("exuno-task-absent-transcript.jsonl");
    let output = usage_of(&missing);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(stdout(&output), "");
    assert_eq!(
        stderr(&output),
        format!(
            "Error: usage: transcript {} does not exist\n",
            common::engine_path(&missing)
        )
    );
}

#[test]
fn usage_errors_exit_2() {
    for args in [
        vec!["bogus"],
        vec!["--nope"],
        vec!["context-usage"],
        vec!["context-usage", "--nope"],
        vec!["context-usage", "--transcript"],
    ] {
        let output = task().args(&args).output().unwrap();
        assert_eq!(output.status.code(), Some(2), "{args:?}");
        assert!(
            stderr(&output).starts_with("Error: usage: "),
            "{args:?}: {}",
            stderr(&output)
        );
    }
    let output = task().arg("--nope").output().unwrap();
    assert_eq!(stdout(&output), "");
    assert_eq!(stderr(&output), "Error: usage: unknown option: --nope\n");
}

#[test]
fn context_usage_claude_fixture() {
    let output = usage_of(&fixture("claude-transcript.jsonl"));
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "280433\n");

    let json = task()
        .args(["context-usage", "--json", "--transcript"])
        .arg(fixture("claude-transcript.jsonl"))
        .output()
        .unwrap();
    let envelope: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(envelope["type"], "context-usage");
    assert_eq!(envelope["data"]["tokens"], 280433);
    assert_eq!(envelope["data"]["format"], "claude");
}

#[test]
fn context_usage_codex_fixture() {
    let output = usage_of(&fixture("codex-rollout.jsonl"));
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "33970\n");

    let json = task()
        .args(["context-usage", "--json", "--transcript"])
        .arg(fixture("codex-rollout.jsonl"))
        .output()
        .unwrap();
    let envelope: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(envelope["data"]["tokens"], 33970);
    assert_eq!(envelope["data"]["format"], "codex");
}

#[test]
fn context_usage_skips_truncated_last_line() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    fs::write(
        &path,
        format!(
            "{}{}{{\"type\":\"assistant\",\"mess",
            claude_line(10),
            claude_line(20)
        ),
    )
    .unwrap();
    assert_eq!(stdout(&usage_of(&path)), "20\n");

    fs::write(&path, "{\"type\":\"assistant\",\"mess").unwrap();
    let output = usage_of(&path);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");

    fs::write(&path, "").unwrap();
    let output = usage_of(&path);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
    let json = task()
        .args(["context-usage", "--json", "--transcript"])
        .arg(&path)
        .output()
        .unwrap();
    let envelope: Value = serde_json::from_slice(&json.stdout).unwrap();
    assert!(envelope["data"].is_null());
}

#[test]
fn context_usage_ignores_zero_usage_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    fs::write(&path, format!("{}{}", claude_line(70), claude_line(0))).unwrap();
    assert_eq!(stdout(&usage_of(&path)), "70\n");

    let codex = |tokens: u64| {
        format!(
            "{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{\"last_token_usage\":{{\"input_tokens\":{tokens}}}}}}}}}\n"
        )
    };
    fs::write(&path, format!("{}{}", codex(80), codex(0))).unwrap();
    assert_eq!(stdout(&usage_of(&path)), "80\n");

    fs::write(&path, claude_line(0)).unwrap();
    assert_eq!(stdout(&usage_of(&path)), "");
}

#[test]
fn context_usage_parses_crlf_lines() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("t.jsonl");
    let body = format!("{}{}", claude_line(5), claude_line(90)).replace('\n', "\r\n");
    fs::write(&path, body).unwrap();
    assert_eq!(stdout(&usage_of(&path)), "90\n");
}

#[test]
fn context_usage_missing_file_exits_2() {
    let dir = tempfile::tempdir().unwrap();
    let output = usage_of(&dir.path().join("absent.jsonl"));
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("does not exist"));
}

#[test]
fn context_usage_reads_only_tail_of_large_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("big.jsonl");
    let filler = format!("{{\"type\":\"user\",\"text\":\"{}\"}}\n", "x".repeat(1000));
    let mut body = claude_line(111);
    while body.len() < 5 * 1024 * 1024 {
        body.push_str(&filler);
    }
    fs::write(&path, &body).unwrap();
    let output = usage_of(&path);
    assert_eq!(stdout(&output), "");

    body.push_str(&claude_line(222));
    fs::write(&path, &body).unwrap();
    let started = std::time::Instant::now();
    let output = usage_of(&path);
    let elapsed = started.elapsed();
    assert_eq!(stdout(&output), "222\n");
    // Process start on Windows runners is too slow for a fixed bound.
    if cfg!(unix) {
        assert!(
            elapsed < Duration::from_millis(200),
            "took {elapsed:?} in a debug build"
        );
    }
}

/// A verify command both `sh -c` and `cmd /C` run and pass.
const PASS: &str = "exit 0";

/// A repository on `main` with one commit.
fn temp_repo() -> Project {
    let repo = Project::empty();
    repo.git(&["symbolic-ref", "HEAD", "refs/heads/main"]);
    repo.write("README.md", "demo\n");
    repo.git(&["add", "README.md"]);
    repo.git(&["commit", "--quiet", "-m", "initial"]);
    repo
}

/// `task init` in `repo`; the bundle directory as the command printed it.
fn bundle(repo: &Project, slug: &str) -> PathBuf {
    let output = task()
        .args(["init", "--slug", slug, "--verify", PASS, "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    PathBuf::from(stdout(&output).trim())
}

fn read_json(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).unwrap()).unwrap()
}

fn run(dir: &Path, args: &[&str]) -> Output {
    task().args(args).arg("--bundle").arg(dir).output().unwrap()
}

fn git_in(repo: &Path, args: &[&str]) -> String {
    let absent = std::env::temp_dir().join("agentsync-tests-absent-gitconfig");
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", &absent)
        .env("GIT_CONFIG_SYSTEM", &absent)
        .env(
            "XDG_CONFIG_HOME",
            std::env::temp_dir().join("exuno-task-tests-absent-xdg-config"),
        )
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {}", stderr(&output));
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

/// Non-empty and all ASCII digits.
fn digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

/// `YYYYMMDDTHHMMSSZ`.
fn is_stamp(text: &str) -> bool {
    text.len() == 16
        && digits(&text[..8])
        && &text[8..9] == "T"
        && digits(&text[9..15])
        && &text[15..] == "Z"
}

#[test]
fn init_creates_bundle_with_planning_state() {
    let repo = temp_repo();
    let dir = bundle(&repo, "demo-task");

    let name = dir.file_name().unwrap().to_str().unwrap();
    let parts: Vec<&str> = name.split("--").collect();
    assert_eq!(parts.len(), 4, "bad bundle name {name}");
    assert_eq!(parts[0], "ai-task");
    assert!(is_stamp(parts[1]), "bad bundle name {name}");
    assert_eq!(parts[2], "demo-task");
    assert!(
        parts[3].len() == 8
            && parts[3]
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "bad bundle name {name}"
    );
    assert_eq!(
        dir.parent().unwrap().canonicalize().unwrap(),
        repo.path().join(".agent-work").canonicalize().unwrap()
    );

    let spec = fs::read_to_string(dir.join("spec.md")).unwrap();
    assert!(spec.starts_with("# demo-task\n"));
    assert!(spec.contains("## Goal"));
    let plan = fs::read_to_string(dir.join("plan.md")).unwrap();
    assert!(plan.starts_with("# demo-task plan\n"));
    assert!(dir.join(".last-active").is_file());

    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["schema_version"], 1);
    assert_eq!(state["version"], 1);
    assert_eq!(state["phase"], "planning");
    assert_eq!(state["slug"], "demo-task");
    assert_eq!(state["verify_command"], PASS);
    assert_eq!(state["handoff_threshold_tokens"], 220000);
    assert!(name.ends_with(state["id"].as_str().unwrap()));

    let journal = fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    let lines: Vec<&str> = journal.lines().collect();
    assert_eq!(lines.len(), 1);
    let entry: Value = serde_json::from_str(lines[0]).unwrap();
    assert_eq!(entry["cmd"], "init");
    assert_eq!(entry["to"], "planning");
    assert!(entry["from"].is_null());
    assert!(entry["task"].is_null());
    let ts = entry["ts"].as_str().unwrap();
    assert_eq!(ts.len(), 20);
    assert!(
        ts.bytes().enumerate().all(|(i, b)| match i {
            4 | 7 => b == b'-',
            10 => b == b'T',
            13 | 16 => b == b':',
            19 => b == b'Z',
            _ => b.is_ascii_digit(),
        }),
        "{ts}"
    );
    assert!(exuno::task::clock::parse_rfc3339(ts).is_some(), "{ts}");
}

#[test]
fn init_ignores_the_bundle_directory_in_git() {
    let repo = temp_repo();
    let _dir = bundle(&repo, "ignored-dir");
    let ignore = repo.path().join(".agent-work").join(".gitignore");
    assert_eq!(fs::read_to_string(&ignore).unwrap(), "*\n");
    assert_eq!(
        git_in(
            repo.path(),
            &["status", "--porcelain", "--untracked-files=all"]
        ),
        ""
    );

    fs::write(&ignore, "*\n!keep.md\n").unwrap();
    let _second = bundle(&repo, "second-dir");
    assert_eq!(fs::read_to_string(&ignore).unwrap(), "*\n!keep.md\n");
}

#[test]
fn init_refuses_outside_git_repo() {
    let dir = tempfile::tempdir().unwrap();
    let output = task()
        .args(["init", "--slug", "demo", "--verify", PASS, "--cwd"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6), "{}", stderr(&output));
}

#[test]
fn init_rejects_invalid_slug() {
    let repo = temp_repo();
    for slug in ["Bad Slug", "a--b", "-a", ""] {
        let output = task()
            .args(["init", "--slug", slug, "--verify", PASS, "--cwd"])
            .arg(repo.path())
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(2), "{slug:?}");
        assert!(
            stderr(&output).contains("must be lowercase letters, digits and single hyphens"),
            "{slug:?}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn status_json_envelope() {
    let repo = temp_repo();
    bundle(&repo, "demo");

    let output = task()
        .args(["status", "--json", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["apiVersion"], "exuno-task/v1");
    assert_eq!(envelope["type"], "status");
    let bundles = envelope["data"]["bundles"].as_array().unwrap();
    assert_eq!(bundles.len(), 1);
    assert_eq!(bundles[0]["phase"], "planning");
    assert_eq!(bundles[0]["slug"], "demo");
}

#[test]
fn status_lists_all_active_bundles_newest_first() {
    let repo = temp_repo();
    let recent = bundle(&repo, "recent");
    let stale = bundle(&repo, "stale");
    let now = SystemTime::now();
    fs::File::options()
        .write(true)
        .open(recent.join(".last-active"))
        .unwrap()
        .set_modified(now)
        .unwrap();
    fs::File::options()
        .write(true)
        .open(stale.join(".last-active"))
        .unwrap()
        .set_modified(now - Duration::from_secs(3600))
        .unwrap();

    let output = task()
        .args(["status", "--json", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    let slugs: Vec<&str> = envelope["data"]["bundles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["slug"].as_str().unwrap())
        .collect();
    assert_eq!(slugs, ["recent", "stale"]);
}

#[test]
fn status_with_explicit_bundle_shows_only_it() {
    let repo = temp_repo();
    let first = bundle(&repo, "first");
    bundle(&repo, "second");

    let output = task()
        .args(["status", "--json", "--bundle"])
        .arg(&first)
        .output()
        .unwrap();
    assert!(output.status.success());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    let bundles = envelope["data"]["bundles"].as_array().unwrap();
    assert_eq!(bundles.len(), 1);
    assert_eq!(bundles[0]["slug"], "first");
}

#[test]
fn status_skips_corrupt_bundle_and_names_it_on_stderr() {
    let repo = temp_repo();
    bundle(&repo, "healthy");
    let broken = bundle(&repo, "broken");
    fs::write(broken.join("state.json"), "{garbage").unwrap();

    let output = task()
        .args(["status", "--json", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    let bundles = envelope["data"]["bundles"].as_array().unwrap();
    assert_eq!(bundles.len(), 1);
    assert_eq!(bundles[0]["slug"], "healthy");
    let warned = stderr(&output);
    assert!(warned.contains("warning: skipping"), "{warned}");
    assert!(
        warned.contains(broken.file_name().unwrap().to_str().unwrap()),
        "{warned}"
    );
}

#[test]
fn status_without_bundle_dir_exits_6() {
    let repo = temp_repo();
    let output = task()
        .args(["status", "--bundle"])
        .arg(repo.path().join("missing"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6), "{}", stderr(&output));
}

#[test]
fn state_with_the_placeholder_verify_record_still_loads() {
    let repo = temp_repo();
    let dir = bundle(&repo, "legacy-verify");
    let mut state = read_json(&dir.join("state.json"));
    state["last_verify"] = serde_json::json!({
        "command": "true", "exit_code": 0, "fingerprint": "x", "ran_at": "2026-01-01T00:00:00Z"
    });
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    assert!(run(&dir, &["status"]).status.success());
}

#[test]
fn status_reads_the_working_directory_when_cwd_is_not_given() {
    let repo = temp_repo();
    let dir = bundle(&repo, "here");
    fs::create_dir(repo.join("sub")).unwrap();
    let output = task()
        .arg("status")
        .current_dir(repo.join("sub"))
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        stdout(&output),
        format!(
            "{}\tplanning\t-\n",
            dir.file_name().unwrap().to_str().unwrap()
        )
    );
}

#[test]
fn init_prints_the_bundle_path_with_forward_slashes() {
    let repo = temp_repo();
    let dir = bundle(&repo, "slashes");
    let printed = dir.to_str().unwrap();
    assert!(!printed.contains('\\'), "{printed}");
    assert!(
        printed.ends_with(&format!(
            "/.agent-work/{}",
            dir.file_name().unwrap().to_str().unwrap()
        )),
        "{printed}"
    );
    assert_eq!(
        read_json(&dir.join("state.json"))["id"]
            .as_str()
            .unwrap()
            .len(),
        8
    );
}

const PLAN: &str = "\
# demo plan

### Task 1: First
do first

### Task 2: Second
do second
";

fn approved_bundle(repo: &Project, slug: &str) -> PathBuf {
    let dir = bundle(repo, slug);
    fs::write(dir.join("plan.md"), PLAN).unwrap();
    assert!(run(&dir, &["submit-plan"]).status.success());
    assert!(run(&dir, &["approve", "plan"]).status.success());
    dir
}

fn git_hash(repo: &Path, file: &Path) -> String {
    git_in(repo, &["hash-object", file.to_str().unwrap()])
}

fn mark_every_task_done(dir: &Path) {
    let mut state = read_json(&dir.join("state.json"));
    for task in state["tasks"].as_array_mut().unwrap() {
        task["status"] = Value::from("done");
    }
    state["current_task"] = Value::Null;
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
}

fn last_journal(dir: &Path) -> Value {
    let journal = fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    serde_json::from_str(journal.lines().last().unwrap()).unwrap()
}

// Verify commands in the shell `verify` uses here: `sh -c` on Unix, `cmd /C` on Windows.
const PRINT_BOTH: &str = "echo hello && echo oops 1>&2";
fn count_to_30_then_exit_3() -> &'static str {
    if cfg!(windows) {
        "(for /L %i in (1,1,30) do @echo %i) & exit 3"
    } else {
        "seq 1 30; exit 3"
    }
}
fn wait_at_least_5_seconds() -> &'static str {
    if cfg!(windows) {
        "ping -n 11 127.0.0.1 > NUL"
    } else {
        "sleep 5"
    }
}

const CHANGE_TREE_AND_EXIT_7: &str = "echo generated > gen.txt && exit 7";
fn create_gen_txt_once() -> &'static str {
    if cfg!(windows) {
        "if not exist gen.txt echo generated> gen.txt"
    } else {
        "test -f gen.txt || echo generated > gen.txt"
    }
}

/// What sits between `prefix` and `suffix`, when `text` has both.
fn between<'a>(text: &'a str, prefix: &str, suffix: &str) -> Option<&'a str> {
    text.strip_prefix(prefix)?.strip_suffix(suffix)
}

fn set_verify(dir: &Path, command: &str) {
    let mut state = read_json(&dir.join("state.json"));
    state["verify_command"] = Value::from(command);
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
}

fn verified_bundle(repo: &Project, slug: &str, command: &str) -> PathBuf {
    let dir = approved_bundle(repo, slug);
    set_verify(&dir, command);
    assert!(run(&dir, &["next"]).status.success());
    dir
}

fn done_task(dir: &Path, id: &str) {
    assert_eq!(run(dir, &["verify"]).status.code(), Some(0));
    let output = run(dir, &["done", id]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

#[test]
fn approve_plan_records_hash_and_tasks() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "demo");

    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["phase"], "executing");
    assert_eq!(
        state["plan_hash"].as_str().unwrap(),
        git_hash(repo.path(), &dir.join("plan.md"))
    );
    let tasks = state["tasks"].as_array().unwrap();
    assert_eq!(tasks.len(), 2);
    assert_eq!(tasks[0]["id"], "1");
    assert_eq!(tasks[0]["title"], "First");
    assert_eq!(tasks[0]["status"], "pending");
    assert_eq!(tasks[1]["id"], "2");

    let journal = fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    let cmds: Vec<Value> = journal
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap()["cmd"].clone())
        .collect();
    assert_eq!(cmds, ["init", "submit-plan", "approve-plan"]);
}

#[test]
fn approve_plan_reads_a_crlf_plan() {
    let repo = temp_repo();
    let dir = bundle(&repo, "crlf");
    fs::write(dir.join("plan.md"), PLAN.replace('\n', "\r\n")).unwrap();
    assert!(run(&dir, &["submit-plan"]).status.success());
    let output = run(&dir, &["approve", "plan"]);
    assert_eq!(
        stdout(&output),
        "executing (2 tasks)\n",
        "{}",
        stderr(&output)
    );
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["tasks"][0]["title"], "First");
    assert_eq!(state["tasks"][1]["id"], "2");
}

#[test]
fn approve_plan_without_task_headings_exits_2() {
    let repo = temp_repo();
    let dir = bundle(&repo, "empty");
    assert!(run(&dir, &["submit-plan"]).status.success());
    let output = run(&dir, &["approve", "plan"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("### Task <id>:"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
}

#[test]
fn next_refuses_before_approval_exit_3() {
    let repo = temp_repo();
    let dir = bundle(&repo, "early");
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    assert!(run(&dir, &["submit-plan"]).status.success());
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
}

#[test]
fn editing_plan_after_approval_reverts_phase() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "edited");
    fs::write(dir.join("plan.md"), format!("{PLAN}\nextra line\n")).unwrap();

    let output = run(&dir, &["next"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(
        stderr(&output)
            .contains("plan.md changed since approval; ask the user to approve it again"),
        "{}",
        stderr(&output)
    );
    assert!(output.stdout.is_empty());
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
    let last = last_journal(&dir);
    assert_eq!(last["cmd"], "plan-changed");
    assert_eq!(last["from"], "executing");
    assert_eq!(last["to"], "awaiting_plan_approval");

    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    assert!(run(&dir, &["approve", "plan"]).status.success());
    assert!(run(&dir, &["next"]).status.success());
}

#[test]
fn status_reports_reverted_phase_after_plan_edit() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "status-edit");
    fs::write(dir.join("plan.md"), "# changed\n").unwrap();

    let output = run(&dir, &["status", "--json"]);
    assert!(output.status.success());
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(
        envelope["data"]["bundles"][0]["phase"],
        "awaiting_plan_approval"
    );
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
}

#[test]
fn reapproval_keeps_status_of_tasks_that_remain() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "reapprove");
    assert!(run(&dir, &["next"]).status.success());
    fs::write(dir.join("plan.md"), format!("{PLAN}\nmore\n")).unwrap();
    assert_eq!(run(&dir, &["status"]).status.code(), Some(0));
    assert!(run(&dir, &["approve", "plan"]).status.success());

    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["tasks"][0]["status"], "in_progress");
    assert_eq!(state["current_task"], "1");
}

#[test]
fn next_returns_first_pending_task() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "select");

    let output = run(&dir, &["next"]);
    assert!(output.status.success());
    assert_eq!(stdout(&output).trim(), "1");
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["current_task"], "1");
    assert_eq!(state["tasks"][0]["status"], "in_progress");
    assert_eq!(state["phase"], "executing");

    let output = run(&dir, &["next", "--json"]);
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["type"], "next");
    assert_eq!(envelope["data"]["task"]["id"], "1");
    assert_eq!(envelope["data"]["task"]["title"], "First");

    let mut state = read_json(&dir.join("state.json"));
    state["tasks"][0]["status"] = Value::from("done");
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    let output = run(&dir, &["next"]);
    assert_eq!(stdout(&output).trim(), "2");
    assert_eq!(read_json(&dir.join("state.json"))["current_task"], "2");
}

#[test]
fn reapproval_with_a_pending_task_keeps_executing() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "keep-rest");
    fs::write(dir.join("plan.md"), format!("{PLAN}\nmore\n")).unwrap();
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    assert!(run(&dir, &["approve", "plan"]).status.success());
    assert_eq!(read_json(&dir.join("state.json"))["phase"], "executing");
}

#[test]
fn resume_into_executing_without_pending_tasks_moves_to_awaiting_push_approval() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "resume-done");
    assert!(
        run(&dir, &["block", "--reason", "waiting"])
            .status
            .success()
    );
    mark_every_task_done(&dir);

    let output = run(&dir, &["resume"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "awaiting_push_approval\n");
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["phase"], "awaiting_push_approval");
    assert!(state["blocked_from"].is_null());
    let entry = last_journal(&dir);
    assert_eq!(entry["cmd"], "resume");
    assert_eq!(entry["to"], "awaiting_push_approval");
}

#[test]
fn next_without_pending_tasks_changes_nothing() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "all-done");
    mark_every_task_done(&dir);
    let before = fs::read_to_string(dir.join("state.json")).unwrap();

    let output = run(&dir, &["next"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(output.stdout.is_empty());
    let output = run(&dir, &["next", "--json"]);
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(envelope["data"]["task"].is_null());
    assert_eq!(fs::read_to_string(dir.join("state.json")).unwrap(), before);
}

#[test]
fn illegal_transition_lists_allowed_commands() {
    let repo = temp_repo();
    let dir = bundle(&repo, "illegal");
    assert!(run(&dir, &["submit-plan"]).status.success());

    let output = run(&dir, &["submit-plan"]);
    assert_eq!(output.status.code(), Some(3));
    let text = stderr(&output);
    assert!(text.contains("awaiting_plan_approval"), "{text}");
    assert!(text.contains("approve plan"), "{text}");
    assert!(text.contains("block"), "{text}");
    assert!(!text.contains("next"), "{text}");
}

#[test]
fn block_and_resume_round_trip_to_previous_phase() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "blocking");

    let output = run(&dir, &["block", "--reason", "waiting on credentials"]);
    assert!(output.status.success());
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["phase"], "blocked");
    assert_eq!(state["blocked_from"], "executing");
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    assert_eq!(
        run(&dir, &["block", "--reason", "again"]).status.code(),
        Some(3)
    );

    assert!(run(&dir, &["resume"]).status.success());
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["phase"], "executing");
    assert!(state["blocked_from"].is_null());
    assert_eq!(run(&dir, &["resume"]).status.code(), Some(3));
}

#[test]
fn approve_plan_with_unclosed_fence_exits_2_naming_the_line() {
    let repo = temp_repo();
    let dir = bundle(&repo, "fence");
    fs::write(
        dir.join("plan.md"),
        "### Task 1: A\nbody\n```\n### Task 2: B\n",
    )
    .unwrap();
    assert!(run(&dir, &["submit-plan"]).status.success());
    let output = run(&dir, &["approve", "plan"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("line 3"), "{}", stderr(&output));
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
}

#[test]
fn approve_plan_with_duplicate_task_ids_exits_2() {
    let repo = temp_repo();
    let dir = bundle(&repo, "dupes");
    fs::write(dir.join("plan.md"), "### Task 1: A\n### Task 1: B\n").unwrap();
    assert!(run(&dir, &["submit-plan"]).status.success());
    let output = run(&dir, &["approve", "plan"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("more than one heading for Task 1"));
}

#[test]
fn missing_plan_file_in_executing_reverts_phase() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "no-plan");
    fs::remove_file(dir.join("plan.md")).unwrap();
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
}

#[test]
fn block_with_empty_reason_exits_2() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "empty-reason");
    assert_eq!(
        run(&dir, &["block", "--reason", "  "]).status.code(),
        Some(2)
    );
    assert_eq!(read_json(&dir.join("state.json"))["phase"], "executing");
}

#[test]
fn resume_without_blocked_from_exits_1() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "no-origin");
    assert!(run(&dir, &["block", "--reason", "stuck"]).status.success());
    let mut state = read_json(&dir.join("state.json"));
    state["blocked_from"] = Value::Null;
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    assert_eq!(run(&dir, &["resume"]).status.code(), Some(1));
}

#[test]
fn state_without_blocked_from_still_loads() {
    let repo = temp_repo();
    let dir = bundle(&repo, "legacy");
    let mut state = read_json(&dir.join("state.json"));
    state.as_object_mut().unwrap().remove("blocked_from");
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    assert!(run(&dir, &["status"]).status.success());
}

#[test]
fn abandon_works_from_every_non_terminal_phase() {
    let repo = temp_repo();
    let planning = bundle(&repo, "a-planning");
    let awaiting_plan = bundle(&repo, "a-awaiting-plan");
    assert!(run(&awaiting_plan, &["submit-plan"]).status.success());
    let blocked = approved_bundle(&repo, "a-blocked");
    assert!(
        run(&blocked, &["block", "--reason", "waiting"])
            .status
            .success()
    );
    let edited = approved_bundle(&repo, "a-edited");
    fs::write(edited.join("plan.md"), "# rewritten\n").unwrap();
    let awaiting_push = approved_bundle(&repo, "a-awaiting-push");
    mark_every_task_done(&awaiting_push);
    assert!(
        run(&awaiting_push, &["block", "--reason", "x"])
            .status
            .success()
    );
    assert!(run(&awaiting_push, &["resume"]).status.success());
    assert_eq!(
        read_json(&awaiting_push.join("state.json"))["phase"],
        "awaiting_push_approval"
    );

    for dir in [&planning, &awaiting_plan, &blocked, &edited, &awaiting_push] {
        let output = run(dir, &["abandon", "--reason", "dropped"]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let state = read_json(&dir.join("state.json"));
        assert_eq!(state["phase"], "abandoned", "{}", dir.display());
        assert!(state["blocked_from"].is_null());
    }

    let finished = approved_bundle(&repo, "a-done");
    mark_every_task_done(&finished);
    assert!(run(&finished, &["block", "--reason", "x"]).status.success());
    assert!(run(&finished, &["resume"]).status.success());
    assert!(run(&finished, &["approve", "push"]).status.success());
    assert_eq!(
        run(&finished, &["abandon", "--reason", "late"])
            .status
            .code(),
        Some(3)
    );
    assert_eq!(read_json(&finished.join("state.json"))["phase"], "done");
}

#[test]
fn abandon_needs_a_non_empty_reason() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "a-reason");
    assert_eq!(run(&dir, &["abandon"]).status.code(), Some(2));
    let output = run(&dir, &["abandon", "--reason", "  "]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--reason"), "{}", stderr(&output));
    assert_eq!(read_json(&dir.join("state.json"))["phase"], "executing");
}

#[test]
fn a_command_that_ends_a_bundle_claims_no_other_bundle() {
    let repo = temp_repo();
    let older = bundle(&repo, "older");
    let newer = bundle(&repo, "newer");
    fs::File::options()
        .write(true)
        .open(older.join(".last-active"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();

    let output = task()
        .args(["abandon", "--reason", "dropped", "--cwd"])
        .arg(repo.path())
        .env("CLAUDE_CODE_SESSION_ID", "s-one")
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    assert_eq!(read_json(&newer.join("state.json"))["phase"], "abandoned");
    let other = read_json(&older.join("state.json"));
    assert_eq!(other["phase"], "planning");
    assert!(other["sessions"].as_array().unwrap().is_empty());
}

#[test]
fn reapproval_without_pending_tasks_moves_to_awaiting_push_approval() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "drop-rest");
    set_verify(&dir, PASS);
    assert!(run(&dir, &["next"]).status.success());
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(0));
    fs::write(
        dir.join("plan.md"),
        "# plan\n\n### Task 1: First\ndo first\n",
    )
    .unwrap();
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));

    let output = run(&dir, &["approve", "plan"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "awaiting_push_approval (1 tasks)\n");
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_push_approval"
    );
    let entry = last_journal(&dir);
    assert_eq!(entry["cmd"], "approve-plan");
    assert_eq!(entry["from"], "awaiting_plan_approval");
    assert_eq!(entry["to"], "awaiting_push_approval");
    assert!(run(&dir, &["approve", "push"]).status.success());
}

#[test]
fn verify_records_pass_and_log() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vpass", PRINT_BOTH);

    let output = run(&dir, &["verify"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let line = stdout(&output);
    let (seconds, stamp) = between(&line, "verify: exit 0 in ", ".log\n")
        .and_then(|rest| rest.split_once("s, log verify/"))
        .unwrap_or_else(|| panic!("{line:?}"));
    assert!(is_stamp(stamp), "{line:?}");
    let pieces: Vec<&str> = seconds.split('.').collect();
    assert!(
        pieces.len() <= 2 && pieces.iter().all(|piece| digits(piece)),
        "{line:?}"
    );

    let record = read_json(&dir.join("state.json"))["last_verify"].clone();
    assert_eq!(record["command"], PRINT_BOTH);
    assert_eq!(record["exit_code"], 0);
    assert!(record["duration_ms"].is_u64());
    assert!(record["started_at"].as_str().unwrap().ends_with('Z'));
    assert_eq!(record["head"].as_str().unwrap().len(), 40);
    assert_eq!(record["fingerprint"].as_str().unwrap().len(), 40);
    let log = fs::read_to_string(dir.join(record["log"].as_str().unwrap())).unwrap();
    assert!(log.contains("hello") && log.contains("oops"), "{log:?}");
}

#[test]
fn verify_failure_exits_with_the_code_and_tails_the_log() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vfail", count_to_30_then_exit_3());

    let output = run(&dir, &["verify"]);
    assert_eq!(output.status.code(), Some(3));
    let err = stderr(&output);
    assert!(err.contains("\n30\n") || err.ends_with("30\n"), "{err}");
    assert!(err.contains("11\n"), "{err}");
    assert!(!err.contains("\n10\n"), "{err}");
    assert!(stdout(&output).starts_with("verify: exit 3 in "));
    assert_eq!(
        read_json(&dir.join("state.json"))["last_verify"]["exit_code"],
        3
    );
}

#[test]
fn verify_timeout_records_124() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vtimeout", wait_at_least_5_seconds());

    let started = std::time::Instant::now();
    let output = run(&dir, &["verify", "--timeout", "1"]);
    assert_eq!(output.status.code(), Some(124), "{}", stderr(&output));
    assert!(started.elapsed() < Duration::from_secs(5));
    assert_eq!(
        read_json(&dir.join("state.json"))["last_verify"]["exit_code"],
        124
    );
}

// A subshell that ignores TERM: only a signal to the whole process group ends it.
#[cfg(unix)]
#[test]
fn verify_timeout_kills_grandchildren_that_ignore_term() {
    let repo = temp_repo();
    let marker = repo.path().join("survivor");
    let command = format!("(trap '' TERM; sleep 7; touch {}) & wait", marker.display());
    let dir = verified_bundle(&repo, "vgroup", &command);

    let started = std::time::Instant::now();
    let output = run(&dir, &["verify", "--timeout", "1"]);
    assert_eq!(output.status.code(), Some(124), "{}", stderr(&output));
    assert!(started.elapsed() < Duration::from_secs(7));
    std::thread::sleep(Duration::from_secs(7));
    assert!(!marker.exists());
}

// A second `cmd` under the one `verify` starts: ending only the first process would let it write the marker.
#[cfg(windows)]
#[test]
fn verify_timeout_ends_the_whole_process_tree() {
    let repo = temp_repo();
    let marker = repo.path().join("survivor");
    let command = format!(
        "cmd /C \"ping -n 8 127.0.0.1 > NUL && echo late> {}\"",
        marker.display()
    );
    let dir = verified_bundle(&repo, "vtree", &command);
    let started = std::time::Instant::now();
    let output = run(&dir, &["verify", "--timeout", "1"]);
    assert_eq!(output.status.code(), Some(124), "{}", stderr(&output));
    assert!(
        started.elapsed() < Duration::from_secs(15),
        "{:?}",
        started.elapsed()
    );
    std::thread::sleep(std::time::Duration::from_secs(8));
    assert!(!marker.exists());
}

#[test]
fn verify_outside_executing_exits_3() {
    let repo = temp_repo();
    let dir = bundle(&repo, "vplanning");
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(3));
}

#[test]
fn verify_after_plan_edit_exits_3() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vplanedit", PASS);
    fs::write(dir.join("plan.md"), format!("{PLAN}\nmore\n")).unwrap();
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(3));
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
}

#[test]
fn verify_runs_a_quoted_command_as_written() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vquote", "echo \"a b\" && exit 0");
    let output = run(&dir, &["verify"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let log = read_json(&dir.join("state.json"))["last_verify"]["log"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(log.starts_with("verify/") && !log.contains('\\'), "{log}");
    let text = fs::read_to_string(dir.join(&log)).unwrap();
    assert!(text.contains("a b") && !text.contains('\\'), "{text:?}");
}

#[test]
fn verify_runs_every_line_of_a_command_or_refuses_it_on_windows() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vlines", "echo first\nexit 3\n");
    let output = run(&dir, &["verify"]);
    if cfg!(windows) {
        assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
        assert!(
            stderr(&output).contains("more than one line"),
            "{}",
            stderr(&output)
        );
    } else {
        assert_eq!(output.status.code(), Some(3), "{}", stderr(&output));
    }
}

#[test]
fn verify_and_done_work_in_a_path_with_a_space() {
    let outer = tempfile::tempdir().unwrap();
    let root = outer.path().join("with space");
    fs::create_dir(&root).unwrap();
    git_in(&root, &["init", "--quiet"]);
    let output = task()
        .args(["init", "--slug", "spaced", "--verify", PASS, "--cwd"])
        .arg(&root)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", stderr(&output));
    let dir = PathBuf::from(stdout(&output).trim());
    fs::write(dir.join("plan.md"), PLAN).unwrap();
    for args in [
        vec!["submit-plan"],
        vec!["approve", "plan"],
        vec!["next"],
        vec!["verify"],
        vec!["done", "1"],
    ] {
        let output = run(&dir, &args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn verify_refuses_a_timeout_that_is_not_a_positive_number() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vbad", PASS);
    for (value, refusal) in [
        ("0", "--timeout must be at least 1 second"),
        ("soon", "--timeout needs a whole number, got soon"),
        ("-1", "--timeout needs a whole number, got -1"),
    ] {
        let output = run(&dir, &["verify", "--timeout", value]);
        assert_eq!(output.status.code(), Some(2), "{value}");
        assert!(stderr(&output).contains(refusal), "{}", stderr(&output));
    }
}

#[test]
fn done_without_verify_exits_5() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dnone", PASS);
    let output = run(&dir, &["done", "1"]);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains("no verify"), "{}", stderr(&output));
}

#[test]
fn done_after_failed_verify_exits_5() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dfail", "exit 7");
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(7));
    let output = run(&dir, &["done", "1"]);
    assert_eq!(output.status.code(), Some(5));
    assert!(
        stderr(&output).contains("exit code 7"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn done_after_tree_change_exits_5() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dchange", PASS);
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    fs::write(repo.path().join("late.txt"), "new\n").unwrap();
    let output = run(&dir, &["done", "1"]);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains("changed"), "{}", stderr(&output));
    assert_eq!(
        read_json(&dir.join("state.json"))["tasks"][0]["status"],
        "in_progress"
    );
}

#[test]
fn done_after_tracked_edit_exits_5() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dedit", PASS);
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    fs::write(repo.path().join("README.md"), "edited\n").unwrap();
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(5));
}

#[test]
fn done_passes_after_verify_in_a_repo_without_gitignore() {
    let repo = temp_repo();
    assert!(!repo.path().join(".gitignore").exists());
    let dir = verified_bundle(&repo, "dclean", "echo ok");
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    let output = run(&dir, &["done", "1"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["tasks"][0]["status"], "done");
    assert!(
        state["tasks"][0]["done_at"]
            .as_str()
            .unwrap()
            .ends_with('Z')
    );
    assert!(state["current_task"].is_null());
    assert_eq!(state["phase"], "executing");
}

#[test]
fn done_last_task_moves_to_awaiting_push_approval() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dlast", PASS);
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(0));
    assert!(run(&dir, &["next"]).status.success());
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    assert_eq!(run(&dir, &["done", "2"]).status.code(), Some(0));
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_push_approval"
    );
    let journal = fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    let last: Value = serde_json::from_str(journal.lines().last().unwrap()).unwrap();
    assert_eq!(last["cmd"], "done");
    assert_eq!(last["task"], "2");
    assert_eq!(last["to"], "awaiting_push_approval");
}

#[test]
fn done_rejects_unknown_and_finished_tasks_with_exit_2() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dusage", PASS);
    assert_eq!(run(&dir, &["done", "9"]).status.code(), Some(2));
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(0));
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(2));
}

#[test]
fn done_consumes_the_verify_proof() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "dconsume", PASS);
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(0));
    assert!(read_json(&dir.join("state.json"))["last_verify"].is_null());
    assert!(run(&dir, &["next"]).status.success());
    let output = run(&dir, &["done", "2"]);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains("no verify"), "{}", stderr(&output));
}

#[test]
fn done_outside_executing_exits_3() {
    let repo = temp_repo();
    let dir = bundle(&repo, "dplanning");
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(3));
}

#[test]
fn verify_and_done_work_in_a_repository_without_commits() {
    let repo = Project::empty();
    let dir = verified_bundle(&repo, "nohead", PASS);
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    let record = read_json(&dir.join("state.json"))["last_verify"].clone();
    assert_eq!(record["head"], "no-head");
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(0));
}

#[test]
fn approve_push_only_from_awaiting_push_approval() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "push", PASS);
    let output = run(&dir, &["approve", "push"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(stderr(&output).contains("executing"));

    done_task(&dir, "1");
    assert!(run(&dir, &["next"]).status.success());
    done_task(&dir, "2");
    let output = run(&dir, &["approve", "push"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output).trim(), "done");
    assert_eq!(read_json(&dir.join("state.json"))["phase"], "done");
    let entry = last_journal(&dir);
    assert_eq!(entry["cmd"], "approve-push");
    assert_eq!(entry["from"], "awaiting_push_approval");
    assert_eq!(entry["to"], "done");

    assert_eq!(run(&dir, &["approve", "push"]).status.code(), Some(3));
}

#[test]
fn verify_that_changes_the_tree_exits_5_and_converges_on_the_rerun() {
    const REASON: &str = "the tree changed while verify ran; rerun verify";
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vconverge", create_gen_txt_once());

    let output = run(&dir, &["verify"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    assert!(stderr(&output).contains(REASON), "{}", stderr(&output));
    assert!(repo.path().join("gen.txt").is_file());
    let record = read_json(&dir.join("state.json"))["last_verify"].clone();
    assert_eq!(record["exit_code"], 0);
    assert_eq!(record["failure"], REASON);
    assert_eq!(last_journal(&dir)["detail"]["failure"], REASON);
    let text = resume_text(&dir);
    assert!(
        text.contains(&format!("\nLast verify: failed, {REASON}, ")),
        "{text}"
    );
    let output = run(&dir, &["done", "1"]);
    assert_eq!(output.status.code(), Some(5));
    assert!(stderr(&output).contains(REASON), "{}", stderr(&output));

    let output = run(&dir, &["verify"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(read_json(&dir.join("state.json"))["last_verify"]["failure"].is_null());
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(0));
}

#[test]
fn resume_context_names_the_exit_code_of_a_failing_verify_that_changed_the_tree() {
    const PREFIX: &str =
        "Last verify: failed, the tree changed while verify ran; rerun verify, command exit 7, ";
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "vchanged7", CHANGE_TREE_AND_EXIT_7);
    let output = run(&dir, &["verify"]);
    assert_eq!(output.status.code(), Some(5), "{}", stderr(&output));
    assert_eq!(
        read_json(&dir.join("state.json"))["last_verify"]["exit_code"],
        7
    );
    let text = resume_text(&dir);
    let line = text.lines().find(|line| line.starts_with(PREFIX));
    assert!(
        line.and_then(|line| between(line, PREFIX, "s ago"))
            .is_some_and(digits),
        "{text}"
    );
}

#[test]
fn abandon_ends_the_bundle_and_journals_the_reason() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "dropped");
    assert!(run(&dir, &["next"]).status.success());

    let output = run(&dir, &["abandon", "--reason", "the user dropped the task"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "abandoned\n");
    assert_eq!(read_json(&dir.join("state.json"))["phase"], "abandoned");
    let entry = last_journal(&dir);
    assert_eq!(entry["cmd"], "abandon");
    assert_eq!(entry["from"], "executing");
    assert_eq!(entry["to"], "abandoned");
    assert_eq!(entry["task"], "1");
    assert_eq!(entry["detail"]["reason"], "the user dropped the task");

    let output = run(&dir, &["abandon", "--reason", "again"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(
        stderr(&output).contains("allowed: none"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        run(&dir, &["block", "--reason", "x"]).status.code(),
        Some(3)
    );
    assert_eq!(run(&dir, &["resume"]).status.code(), Some(3));
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: This task bundle was abandoned."
    );
}

fn resume_text(dir: &Path) -> String {
    let output = run(dir, &["resume-context"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    stdout(&output)
}

fn last_line(text: &str) -> &str {
    text.lines().last().unwrap()
}

#[test]
fn resume_context_asks_to_checkpoint_an_uncommitted_done_task_first() {
    let repo = temp_repo();
    repo.git(&["switch", "--quiet", "-c", "feat/work"]);
    let dir = verified_bundle(&repo, "rcheckpoint", PASS);
    done_task(&dir, "1");
    assert!(run(&dir, &["next"]).status.success());
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Checkpoint task 1: exuno task checkpoint --task 1 --message \"First\" --paths <files task 1 changed>"
    );

    let mut state = read_json(&dir.join("state.json"));
    state["tasks"][0]["title"] = Value::from("");
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Checkpoint task 1: exuno task checkpoint --task 1 --message \"<subject>\" --paths <files task 1 changed>"
    );

    assert!(
        run(&dir, &["block", "--reason", "waiting"])
            .status
            .success()
    );
    assert!(last_line(&resume_text(&dir)).starts_with("Next: Blocked: waiting."));
}

#[test]
fn resume_context_leaves_a_branch_that_refuses_checkpoints_first() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rprotected", PASS);
    done_task(&dir, "1");
    let next = |place: &str| {
        format!(
            "Next: Switch to a feature branch with \"git switch -c <branch>\", because exuno task does not commit on {place}. Then checkpoint task 1: exuno task checkpoint --task 1 --message \"First\" --paths <files task 1 changed>"
        )
    };
    assert_eq!(last_line(&resume_text(&dir)), next("main"));

    repo.git(&["tag", "main"]);
    assert_eq!(last_line(&resume_text(&dir)), next("main"));

    repo.git(&["switch", "--quiet", "-c", "master"]);
    assert_eq!(last_line(&resume_text(&dir)), next("master"));

    repo.git(&["switch", "--quiet", "--detach"]);
    assert_eq!(last_line(&resume_text(&dir)), next("a detached HEAD"));

    repo.git(&["switch", "--quiet", "-c", "feat/work"]);
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Checkpoint task 1: exuno task checkpoint --task 1 --message \"First\" --paths <files task 1 changed>"
    );
}

#[test]
fn resume_context_sections_in_order() {
    let repo = temp_repo();
    repo.git(&["switch", "--quiet", "-c", "feat/work"]);
    let dir = verified_bundle(&repo, "rsections", PASS);
    fs::write(
        dir.join("spec.md"),
        "# t\n\n## Goal\n\nShip the thing\nacross two lines.\n\nSecond paragraph.\n\n## Other\nx\n",
    )
    .unwrap();
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    let text = resume_text(&dir);
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(
        lines[0],
        format!("Task bundle: {}", common::canonical_engine_path(&dir))
    );
    assert_eq!(lines[1], "Goal: Ship the thing across two lines.");
    assert_eq!(lines[2], "Phase: executing");
    assert_eq!(lines[3], "Current task: 1 — First");
    assert_eq!(lines[4], "Progress: 0/2 tasks done");
    assert!(
        between(lines[5], "Last verify: exit 0, ", "s ago").is_some_and(digits),
        "{}",
        lines[5]
    );
    assert_eq!(lines[6], "Handoff: (no handoff.md)");
    assert!(lines[7].starts_with("Next: Continue task 1"));
    assert_eq!(lines.len(), 8);

    done_task(&dir, "1");
    let text = resume_text(&dir);
    assert!(text.contains("\nCurrent task: none\n"), "{text}");
    assert!(
        text.contains("\nLast verify: none since the last done\n"),
        "{text}"
    );
    assert!(
        last_line(&text).starts_with("Next: Checkpoint task 1: "),
        "{text}"
    );
}

#[test]
fn resume_context_blocked_reason_exact_text() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rblocked", PASS);
    assert!(
        run(&dir, &["block", "--reason", "needs the key."])
            .status
            .success()
    );
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Blocked: needs the key. Resolve it with the user, then run \"exuno task resume\"."
    );

    fs::write(dir.join("journal.jsonl"), "").unwrap();
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Blocked: no reason recorded. Resolve it with the user, then run \"exuno task resume\"."
    );
}

fn huge_task_state(dir: &Path, id: &str, title: &str) {
    let mut state = read_json(&dir.join("state.json"));
    state["tasks"][0]["id"] = Value::from(id);
    state["tasks"][0]["title"] = Value::from(title);
    state["current_task"] = Value::from(id);
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
}

#[test]
fn resume_context_caps_huge_task_title_and_id() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rhugetask", PASS);
    huge_task_state(&dir, "1", &"é".repeat(2_500));
    let text = resume_text(&dir);
    assert!(text.len() <= 4096, "{} bytes", text.len());
    assert!(text.contains("\nProgress: 0/2 tasks done\n"), "{text}");
    assert!(last_line(&text).starts_with("Next: Continue task 1"));

    huge_task_state(&dir, &"9".repeat(5_000), "Title");
    let text = resume_text(&dir);
    assert!(text.len() <= 4096, "{} bytes", text.len());
    assert!(last_line(&text).starts_with("Next: Continue task 999"));
}

#[test]
fn resume_context_reports_unreadable_files_inline() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "runreadable", PASS);
    fs::remove_file(dir.join("spec.md")).unwrap();
    assert!(resume_text(&dir).contains("\nGoal: (no goal written)\n"));
    fs::create_dir(dir.join("spec.md")).unwrap();
    fs::create_dir(dir.join("handoff.md")).unwrap();
    let text = resume_text(&dir);
    assert!(text.contains("\nGoal: (unreadable: "), "{text}");
    assert!(text.contains("\nHandoff: (unreadable: "), "{text}");

    assert!(run(&dir, &["block", "--reason", "x"]).status.success());
    fs::remove_file(dir.join("journal.jsonl")).unwrap();
    fs::create_dir(dir.join("journal.jsonl")).unwrap();
    let text = resume_text(&dir);
    assert!(
        last_line(&text).starts_with("Next: Blocked: (unreadable: "),
        "{text}"
    );
}

#[test]
fn resume_context_without_goal_text() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rnogoal", PASS);
    fs::write(dir.join("spec.md"), "# t\n\n## Context\nx\n").unwrap();
    assert!(resume_text(&dir).contains("\nGoal: (no goal written)\n"));
}

#[test]
fn resume_context_includes_first_forty_handoff_lines() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rhandoff", PASS);
    let handoff: String = (1..=60).map(|n| format!("line {n}\n")).collect();
    fs::write(dir.join("handoff.md"), handoff).unwrap();
    let text = resume_text(&dir);
    assert!(text.contains("\nHandoff:\nline 1\nline 2\n"), "{text}");
    assert!(text.contains("\nline 40\nNext: "), "{text}");
    assert!(!text.contains("line 41"), "{text}");
}

#[test]
fn resume_context_under_4096_bytes_with_huge_handoff() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rhuge", PASS);
    let long_line = "x".repeat(300);
    let handoff: String = (1..=500).map(|n| format!("{n} {long_line}\n")).collect();
    fs::write(dir.join("handoff.md"), handoff).unwrap();
    let text = resume_text(&dir);
    assert!(text.len() <= 4096, "{} bytes", text.len());
    assert!(text.contains("\nHandoff:\n1 xxx"), "{text}");
    assert!(last_line(&text).starts_with("Next: Continue task 1"));
    let kept: Vec<&str> = text
        .lines()
        .skip_while(|line| *line != "Handoff:")
        .skip(1)
        .filter(|line| !line.starts_with("Next:"))
        .collect();
    assert!(!kept.is_empty() && kept.len() < 40);
    for (index, line) in kept.iter().enumerate() {
        assert_eq!(*line, format!("{} {long_line}", index + 1));
    }

    fs::write(
        dir.join("spec.md"),
        format!("## Goal\n\n{}\n", "g".repeat(10_000)),
    )
    .unwrap();
    let text = resume_text(&dir);
    assert!(text.len() <= 4096, "{} bytes", text.len());
    assert!(text.contains("\nPhase: executing\n"), "{text}");
    assert!(last_line(&text).starts_with("Next: Continue task 1"));
}

#[test]
fn resume_context_json_envelope() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rjson", PASS);
    fs::write(dir.join("handoff.md"), "one\ntwo\n").unwrap();
    let output = run(&dir, &["resume-context", "--json"]);
    assert_eq!(output.status.code(), Some(0));
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(envelope["apiVersion"], "exuno-task/v1");
    assert_eq!(envelope["type"], "resume-context");
    let data = &envelope["data"];
    assert_eq!(data["phase"], "executing");
    assert_eq!(data["current_task"]["id"], "1");
    assert_eq!(data["current_task"]["title"], "First");
    assert_eq!(data["progress"]["done"], 0);
    assert_eq!(data["progress"]["total"], 2);
    assert!(data["last_verify"].is_null());
    assert_eq!(data["handoff"], "one\ntwo");
    assert!(
        data["next"]
            .as_str()
            .unwrap()
            .starts_with("Continue task 1")
    );
}

#[test]
fn resume_context_makes_no_commit_and_applies_the_plan_guard() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "rguard", PASS);
    let before = fs::read_to_string(dir.join("state.json")).unwrap();
    resume_text(&dir);
    assert_eq!(fs::read_to_string(dir.join("state.json")).unwrap(), before);
    assert_eq!(git_in(repo.path(), &["log", "--format=%s"]), "initial");

    fs::write(dir.join("plan.md"), format!("{PLAN}\nmore\n")).unwrap();
    let text = resume_text(&dir);
    assert!(text.contains("\nPhase: awaiting_plan_approval\n"), "{text}");
    assert_eq!(
        last_line(&text),
        "Next: Ask the user to approve plan.md, then run \"exuno task approve plan\"."
    );
}

fn run_as(dir: &Path, session: &str, args: &[&str]) -> Output {
    task()
        .args(args)
        .arg("--bundle")
        .arg(dir)
        .env("CLAUDE_CODE_SESSION_ID", session)
        .output()
        .unwrap()
}

#[test]
fn lifecycle_commands_record_the_calling_session() {
    let repo = temp_repo();
    let dir = bundle(&repo, "owner");
    fs::write(dir.join("plan.md"), PLAN).unwrap();
    assert!(
        read_json(&dir.join("state.json"))["sessions"]
            .as_array()
            .unwrap()
            .is_empty()
    );

    assert!(run_as(&dir, "s-one", &["submit-plan"]).status.success());
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["sessions"], serde_json::json!(["s-one"]));
    let last = last_journal(&dir);
    assert_eq!(last["cmd"], "claim");
    assert_eq!(last["detail"]["sessions"], serde_json::json!(["s-one"]));
    assert_eq!(last["from"], "awaiting_plan_approval");
    assert_eq!(last["to"], "awaiting_plan_approval");

    let version = state["version"].as_u64().unwrap();
    assert!(run_as(&dir, "s-one", &["approve", "plan"]).status.success());
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["version"].as_u64().unwrap(), version + 1);
    assert_eq!(last_journal(&dir)["cmd"], "approve-plan");

    for args in [vec!["status"], vec!["resume-context"]] {
        assert!(run_as(&dir, "s-two", &args).status.success());
    }
    assert!(run(&dir, &["next"]).status.success());
    assert_eq!(
        read_json(&dir.join("state.json"))["sessions"],
        serde_json::json!(["s-one"])
    );

    assert_eq!(run_as(&dir, "s-two", &["verify"]).status.code(), Some(0));
    assert_eq!(
        read_json(&dir.join("state.json"))["sessions"],
        serde_json::json!(["s-two"])
    );

    let output = task()
        .args(["next", "--bundle"])
        .arg(&dir)
        .env("CLAUDE_CODE_SESSION_ID", "outer")
        .env("CODEX_SESSION_ID", "inner")
        .env("CODEX_THREAD_ID", "inner")
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(
        read_json(&dir.join("state.json"))["sessions"],
        serde_json::json!(["outer", "inner"])
    );

    let version = read_json(&dir.join("state.json"))["version"]
        .as_u64()
        .unwrap();
    let output = run_as(&dir, "s-failed", &["done", "9"]);
    assert_eq!(output.status.code(), Some(2), "{}", stderr(&output));
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["sessions"], serde_json::json!(["outer", "inner"]));
    assert_eq!(state["version"].as_u64().unwrap(), version);

    assert_eq!(run_as(&dir, "s-two", &["verify"]).status.code(), Some(0));
    assert_eq!(run_as(&dir, "s-two", &["done", "1"]).status.code(), Some(0));
    assert!(run_as(&dir, "s-two", &["next"]).status.success());
    assert_eq!(run_as(&dir, "s-two", &["verify"]).status.code(), Some(0));
    assert_eq!(run_as(&dir, "s-two", &["done", "2"]).status.code(), Some(0));
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["phase"], "awaiting_push_approval");
    assert_eq!(state["sessions"], serde_json::json!(["s-two"]));

    let output = run_as(&dir, "s-late", &["approve", "push"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["phase"], "done");
    assert_eq!(state["sessions"], serde_json::json!(["s-two"]));
    assert_eq!(last_journal(&dir)["cmd"], "approve-push");
}

#[test]
fn every_claiming_command_records_a_new_session() {
    let repo = temp_repo();
    git_in(repo.path(), &["checkout", "-q", "-b", "feat/demo"]);
    let dir = bundle(&repo, "claims");
    fs::write(dir.join("plan.md"), PLAN).unwrap();
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();

    for (session, args) in [
        ("s-submit", &["submit-plan"][..]),
        ("s-approve", &["approve", "plan"]),
        ("s-next", &["next"]),
        ("s-block", &["block", "--reason", "x"]),
        ("s-resume", &["resume"]),
        ("s-verify", &["verify"]),
        ("s-done", &["done", "1"]),
        (
            "s-checkpoint",
            &[
                "checkpoint",
                "--task",
                "1",
                "--message",
                "m",
                "--paths",
                "a.txt",
            ],
        ),
    ] {
        let output = run_as(&dir, session, args);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{args:?}: {}",
            stderr(&output)
        );
        assert_eq!(
            read_json(&dir.join("state.json"))["sessions"],
            serde_json::json!([session]),
            "{args:?}"
        );
    }
}

fn feature_bundle(repo: &Project, slug: &str) -> PathBuf {
    git_in(repo.path(), &["checkout", "-q", "-b", "feat/demo"]);
    verified_bundle(repo, slug, PASS)
}

fn checkpoint(dir: &Path, id: &str, paths: &[&str]) -> Output {
    let mut args = vec!["checkpoint", "--task", id, "--message", "Add the thing"];
    args.push("--paths");
    args.extend_from_slice(paths);
    run(dir, &args)
}

#[test]
fn checkpoint_refuses_main_branch() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "cmain", PASS);
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();
    done_task(&dir, "1");
    let before = git_in(repo.path(), &["rev-parse", "HEAD"]);

    let output = checkpoint(&dir, "1", &["a.txt"]);
    assert_eq!(output.status.code(), Some(3));
    let err = stderr(&output);
    assert!(
        err.contains("main") && err.contains("feature branch"),
        "{err}"
    );
    assert_eq!(git_in(repo.path(), &["rev-parse", "HEAD"]), before);

    git_in(repo.path(), &["checkout", "-q", "-b", "master"]);
    git_in(repo.path(), &["branch", "-q", "-D", "main"]);
    let output = checkpoint(&dir, "1", &["a.txt"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(stderr(&output).contains("master"));
}

#[test]
fn checkpoint_refuses_detached_head() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "cdetached", PASS);
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();
    done_task(&dir, "1");
    git_in(repo.path(), &["checkout", "-q", "--detach"]);
    let output = checkpoint(&dir, "1", &["a.txt"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(stderr(&output).contains("detached"), "{}", stderr(&output));
}

#[test]
fn checkpoint_commits_only_named_paths() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "conly");
    fs::write(repo.path().join("unrelated.txt"), "u\n").unwrap();
    git_in(repo.path(), &["add", "unrelated.txt"]);
    fs::create_dir(repo.path().join("src")).unwrap();
    fs::write(repo.path().join("src/a.txt"), "a\n").unwrap();
    fs::write(repo.path().join("README.md"), "changed\n").unwrap();
    done_task(&dir, "1");

    let output = checkpoint(&dir, "1", &["src", "README.md"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let head = git_in(repo.path(), &["rev-parse", "HEAD"]);
    assert_eq!(stdout(&output).trim(), head);

    let shown = git_in(
        repo.path(),
        &["show", "--name-only", "--format=%s%n%b", "HEAD"],
    );
    let lines: Vec<&str> = shown.lines().filter(|l| !l.is_empty()).collect();
    assert_eq!(lines, ["Add the thing", "README.md", "src/a.txt"]);
    assert_eq!(
        git_in(repo.path(), &["diff", "--cached", "--name-only"]),
        "unrelated.txt"
    );

    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["tasks"][0]["commit"], head.as_str());
    let entry = last_journal(&dir);
    assert_eq!(entry["cmd"], "checkpoint");
    assert_eq!(entry["task"], "1");
    assert_eq!(entry["detail"]["sha"], head.as_str());
}

#[test]
fn checkpoint_stages_deletions_of_named_paths() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cdel");
    fs::remove_file(repo.path().join("README.md")).unwrap();
    done_task(&dir, "1");
    let output = checkpoint(&dir, "1", &["README.md"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        git_in(repo.path(), &["show", "--name-status", "--format=", "HEAD"]),
        "D\tREADME.md"
    );
}

#[test]
fn checkpoint_before_done_exits_2() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cundone");
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();
    let output = checkpoint(&dir, "1", &["a.txt"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("task 1 is not done; run `exuno task done 1` first"),
        "{}",
        stderr(&output)
    );
    let output = checkpoint(&dir, "9", &["a.txt"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("no task 9 in this bundle"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn checkpoint_takes_an_absolute_path_inside_the_repository() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cabsolute");
    let file = repo.path().join("a.txt");
    fs::write(&file, "a\n").unwrap();
    done_task(&dir, "1");

    let output = checkpoint(&dir, "1", &[file.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        git_in(repo.path(), &["show", "--name-only", "--format=", "HEAD"]),
        "a.txt"
    );
    assert_eq!(
        last_journal(&dir)["detail"]["paths"],
        serde_json::json!(["a.txt"])
    );
}

#[test]
fn checkpoint_rejects_bundle_and_outside_paths() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cpaths");
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();
    done_task(&dir, "1");
    let outside = tempfile::tempdir().unwrap();
    fs::write(outside.path().join("o.txt"), "o\n").unwrap();
    let outside_file = outside.path().join("o.txt");
    let in_bundles = "is under .agent-work/, which is never committed";
    let outside_repo = "lies outside the repository";
    let is_root = "name files or subdirectories";
    for (path, refusal) in [
        (".agent-work/x.txt", in_bundles),
        ("./.agent-work", in_bundles),
        ("../outside.txt", outside_repo),
        ("src/../../outside.txt", outside_repo),
        (".", is_root),
        (outside_file.to_str().unwrap(), outside_repo),
    ] {
        let output = checkpoint(&dir, "1", &["a.txt", path]);
        assert_eq!(output.status.code(), Some(2), "{path}: {}", stderr(&output));
        assert!(
            stderr(&output).contains(refusal),
            "{path}: {}",
            stderr(&output)
        );
    }
    let bundle_file = dir.join("spec.md");
    let output = checkpoint(&dir, "1", &[bundle_file.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains(in_bundles), "{}", stderr(&output));
    assert_eq!(git_in(repo.path(), &["log", "--format=%s"]), "initial");
}

#[test]
fn checkpoint_without_paths_exits_2() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cnopaths");
    done_task(&dir, "1");
    let output = run(&dir, &["checkpoint", "--task", "1", "--message", "m"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(
        stderr(&output).contains("checkpoint needs --paths"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn checkpoint_without_changes_records_head_and_exits_0() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cnothing");
    fs::write(repo.path().join("other.txt"), "unrelated\n").unwrap();
    done_task(&dir, "1");
    let head = git_in(repo.path(), &["rev-parse", "HEAD"]);

    let output = checkpoint(&dir, "1", &["README.md"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), format!("{head}\n"));
    assert_eq!(
        stderr(&output),
        format!("no changes in the named paths; recorded HEAD {head}\n")
    );
    assert_eq!(git_in(repo.path(), &["rev-parse", "HEAD"]), head);
    assert_eq!(
        git_in(repo.path(), &["status", "--porcelain"]),
        "?? other.txt"
    );
    assert_eq!(
        read_json(&dir.join("state.json"))["tasks"][0]["commit"],
        head
    );
    let entry = last_journal(&dir);
    assert_eq!(entry["cmd"], "checkpoint");
    assert_eq!(entry["task"], "1");
    assert_eq!(entry["detail"]["sha"], head);
    assert_eq!(entry["detail"]["result"], "no changes");
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Run \"exuno task next\"."
    );
}

#[test]
fn checkpoint_commits_a_change_that_is_only_staged() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cstaged");
    fs::write(repo.path().join("README.md"), "changed\n").unwrap();
    git_in(repo.path(), &["add", "README.md"]);
    done_task(&dir, "1");
    let before = git_in(repo.path(), &["rev-parse", "HEAD"]);

    let output = checkpoint(&dir, "1", &["README.md"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let after = git_in(repo.path(), &["rev-parse", "HEAD"]);
    assert_ne!(after, before);
    assert_eq!(stdout(&output), format!("{after}\n"));
    assert_eq!(stderr(&output), "");
    assert!(last_journal(&dir)["detail"]["result"].is_null());
}

#[test]
fn checkpoint_with_an_unknown_path_exits_1() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "cunknown");
    done_task(&dir, "1");
    let output = checkpoint(&dir, "1", &["missing.txt"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("missing.txt"),
        "{}",
        stderr(&output)
    );
    assert!(read_json(&dir.join("state.json"))["tasks"][0]["commit"].is_null());
}

#[test]
fn checkpoint_passes_hook_failure_through() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "chook");
    let hook = repo.path().join(".git/hooks/pre-commit");
    fs::write(&hook, "#!/bin/sh\necho hook-says-no >&2\nexit 1\n").unwrap();
    #[cfg(unix)]
    common::chmod(&hook, 0o755);
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();
    done_task(&dir, "1");
    let output = checkpoint(&dir, "1", &["a.txt"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("hook-says-no"),
        "{}",
        stderr(&output)
    );
    assert!(
        stderr(&output).contains("git restore --staged -- a.txt"),
        "{}",
        stderr(&output)
    );
    assert!(read_json(&dir.join("state.json"))["tasks"][0]["commit"].is_null());
}

#[test]
fn checkpoint_allowed_after_the_last_done_and_not_in_planning() {
    let repo = temp_repo();
    let dir = feature_bundle(&repo, "clast");
    done_task(&dir, "1");
    assert!(run(&dir, &["next"]).status.success());
    fs::write(repo.path().join("b.txt"), "b\n").unwrap();
    done_task(&dir, "2");
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_push_approval"
    );
    let output = checkpoint(&dir, "2", &["b.txt"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));

    let planning = bundle(&repo, "cplanning");
    let output = checkpoint(&planning, "1", &["b.txt"]);
    assert_eq!(output.status.code(), Some(3));
    assert!(
        stderr(&output).contains("illegal transition: checkpoint is not allowed in phase planning"),
        "{}",
        stderr(&output)
    );
}

#[test]
fn resume_context_names_next_command_per_phase() {
    let repo = temp_repo();
    let dir = bundle(&repo, "rphases");
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Finish spec.md and plan.md, then run \"exuno task submit-plan\"."
    );

    fs::write(dir.join("plan.md"), PLAN).unwrap();
    assert!(run(&dir, &["submit-plan"]).status.success());
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Ask the user to approve plan.md, then run \"exuno task approve plan\"."
    );

    assert!(run(&dir, &["approve", "plan"]).status.success());
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Run \"exuno task next\"."
    );

    set_verify(&dir, PASS);
    assert!(run(&dir, &["next"]).status.success());
    let text = resume_text(&dir);
    assert_eq!(
        last_line(&text),
        "Next: Continue task 1: implement it, run \"exuno task verify\", then \"exuno task done 1\" and \"exuno task checkpoint\"."
    );
    assert!(text.contains("\nCurrent task: 1 — First\n"), "{text}");
    assert!(text.contains("\nProgress: 0/2 tasks done\n"), "{text}");
    assert!(text.contains("\nPhase: executing\n"), "{text}");

    let blocked = run(&dir, &["block", "--reason", "waiting on the API key"]);
    assert!(blocked.status.success());
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Blocked: waiting on the API key. Resolve it with the user, then run \"exuno task resume\"."
    );
    assert!(run(&dir, &["resume"]).status.success());

    git_in(repo.path(), &["checkout", "-q", "-b", "feat/next"]);
    fs::write(repo.path().join("a.txt"), "a\n").unwrap();
    done_task(&dir, "1");
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Checkpoint task 1: exuno task checkpoint --task 1 --message \"First\" --paths <files task 1 changed>"
    );
    assert!(checkpoint(&dir, "1", &["a.txt"]).status.success());
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Run \"exuno task next\"."
    );

    assert!(run(&dir, &["next"]).status.success());
    fs::write(repo.path().join("b.txt"), "b\n").unwrap();
    done_task(&dir, "2");
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: Checkpoint task 2: exuno task checkpoint --task 2 --message \"Second\" --paths <files task 2 changed>"
    );
    assert!(checkpoint(&dir, "2", &["b.txt"]).status.success());
    let review = format!("{}/final-review.md", common::canonical_engine_path(&dir));
    assert_eq!(
        last_line(&resume_text(&dir)),
        format!(
            "Next: Run the whole-branch final review (long-task skill, section 4, step 1), save its verdict to {review}, then fix its findings."
        )
    );
    fs::write(&review, "Verdict: ready\n").unwrap();
    assert_eq!(
        last_line(&resume_text(&dir)),
        format!(
            "Next: Finish any open findings in {review}. Then run the verify command yourself, because \"exuno task verify\" exits 3 in this phase: {PASS}. After it passes, checkpoint any uncommitted fixes with exuno task checkpoint --task 2 --message \"<subject>\" --paths <changed paths>, then name the branch, the commits and the passing verify run, get the user's approval, and run \"exuno task approve push\"."
        )
    );
    assert!(run(&dir, &["approve", "push"]).status.success());
    assert_eq!(
        last_line(&resume_text(&dir)),
        "Next: This task bundle is done."
    );
}

fn hook(repo: &Project, args: &[&str]) -> Output {
    task()
        .arg("hook")
        .args(args)
        .arg("--cwd")
        .arg(repo.path())
        .output()
        .unwrap()
}

const THREE: &str = "\
# demo plan

### Task 1: First
one

### Task 2: Second
two

### Task 3: Third
three
";

fn three_task_bundle(repo: &Project, slug: &str) -> PathBuf {
    let dir = bundle(repo, slug);
    fs::write(dir.join("plan.md"), THREE).unwrap();
    assert!(run(&dir, &["submit-plan"]).status.success());
    assert!(run(&dir, &["approve", "plan"]).status.success());
    set_verify(&dir, PASS);
    dir
}

fn complete(dir: &Path, id: &str) {
    assert!(run(dir, &["next"]).status.success());
    done_task(dir, id);
}

fn transcript_with(dir: &tempfile::TempDir, tokens: u64) -> PathBuf {
    let path = dir.path().join("t.jsonl");
    fs::write(&path, claude_line(tokens)).unwrap();
    path
}

fn stop(repo: &Project, transcript: &Path) -> Output {
    hook(
        repo,
        &["stop", "--transcript", transcript.to_str().unwrap()],
    )
}

#[test]
fn hook_session_start_compact_prints_resume_context() {
    let repo = temp_repo();
    let dir = verified_bundle(&repo, "hcompact", PASS);
    let output = hook(&repo, &["session-start", "--source", "compact"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        format!(
            "If this session was working on the task below, continue it from this state; otherwise ignore this block.\n{}\n",
            resume_text(&dir).trim_end()
        )
    );
    assert!(stdout(&output).contains("Phase: executing"));
    assert!(stdout(&output).contains("\nNext: "));
}

#[test]
fn hook_session_start_startup_prints_pointer_only() {
    let repo = temp_repo();
    let _dir = verified_bundle(&repo, "hstart", PASS);
    for source in ["startup", "resume", "clear", "fork"] {
        let output = hook(&repo, &["session-start", "--source", source]);
        assert_eq!(output.status.code(), Some(0));
        assert_eq!(
            stdout(&output),
            "Active task hstart: phase executing, task 1. Run \"exuno task resume-context\" to continue it.\n",
            "source {source}"
        );
    }
    let other = hook(&repo, &["session-start", "--source", "unknown"]);
    assert_eq!(other.status.code(), Some(0));
    assert_eq!(stdout(&other), "");
}

#[test]
fn hook_session_start_names_task_none_without_a_current_task() {
    let repo = temp_repo();
    let _dir = bundle(&repo, "hnone");
    let output = hook(&repo, &["session-start", "--source", "startup"]);
    assert_eq!(
        stdout(&output),
        "Active task hnone: phase planning, task none. Run \"exuno task resume-context\" to continue it.\n"
    );
}

#[test]
fn hook_session_start_is_silent_without_a_bundle_or_repository() {
    let repo = temp_repo();
    let output = hook(&repo, &["session-start", "--source", "compact"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");

    let plain = tempfile::tempdir().unwrap();
    let output = task()
        .args(["hook", "session-start", "--source", "compact", "--cwd"])
        .arg(plain.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn hook_pre_push_silent_without_bundle() {
    let repo = temp_repo();
    let output = hook(&repo, &["pre-push"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");

    let _planning = bundle(&repo, "hplanning");
    assert_eq!(stdout(&hook(&repo, &["pre-push"])), "");

    let plain = tempfile::tempdir().unwrap();
    let output = task()
        .args(["hook", "pre-push", "--cwd"])
        .arg(plain.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
}

#[test]
fn hook_pre_push_asks_while_executing_or_awaiting_push() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hpush");
    let output = hook(&repo, &["pre-push"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        "A task bundle is executing; pushing needs the user's approval.\n"
    );

    for id in ["1", "2", "3"] {
        complete(&dir, id);
    }
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_push_approval"
    );
    assert_eq!(
        stdout(&hook(&repo, &["pre-push"])),
        format!("{}\n", awaiting_push_text(&dir))
    );

    assert!(run(&dir, &["approve", "push"]).status.success());
    assert_eq!(stdout(&hook(&repo, &["pre-push"])), "");
}

fn awaiting_push_text(dir: &Path) -> String {
    let dir = common::canonical_engine_path(dir);
    format!(
        "Task bundle {dir} is awaiting_push_approval; pushing needs the user's approval. After the user approves, run \"exuno task approve push --bundle {dir}\" and push again."
    )
}

fn blocked_push_text(dir: &Path) -> String {
    let dir = common::canonical_engine_path(dir);
    format!(
        "Task bundle {dir} is blocked while awaiting_push_approval; pushing needs the user's approval. After the user approves, run \"exuno task resume --bundle {dir}\", then \"exuno task approve push --bundle {dir}\", and push again."
    )
}

#[test]
fn hook_pre_push_names_the_bundle_that_waits_for_the_push() {
    for blocked_first in [true, false] {
        let repo = temp_repo();
        let first = three_task_bundle(&repo, "hfirst");
        let second = three_task_bundle(&repo, "hsecond");
        let (blocked, waiting) = if blocked_first {
            (first, second)
        } else {
            (second, first)
        };
        names_the_waiting_bundle_first(&repo, &blocked, &waiting);
    }
}

fn names_the_waiting_bundle_first(repo: &Project, blocked: &Path, waiting: &Path) {
    for dir in [blocked, waiting] {
        for id in ["1", "2", "3"] {
            complete(dir, id);
        }
    }
    assert!(
        run(blocked, &["block", "--reason", "question"])
            .status
            .success()
    );

    assert_eq!(
        stdout(&hook(repo, &["pre-push"])),
        format!("{}\n", awaiting_push_text(waiting))
    );
    let approve = task()
        .args(["approve", "push", "--bundle"])
        .arg(waiting)
        .output()
        .unwrap();
    assert!(approve.status.success(), "{}", stderr(&approve));
    assert_eq!(
        stdout(&hook(repo, &["pre-push"])),
        format!("{}\n", blocked_push_text(blocked))
    );
}

#[test]
fn hook_pre_push_keeps_asking_while_blocked_from_a_gated_phase() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hblocked");

    assert!(
        run(&dir, &["block", "--reason", "question"])
            .status
            .success()
    );
    assert_eq!(read_json(&dir.join("state.json"))["phase"], "blocked");
    assert_eq!(
        stdout(&hook(&repo, &["pre-push"])),
        "A task bundle is blocked while executing; pushing needs the user's approval.\n"
    );
    assert!(run(&dir, &["resume"]).status.success());

    for id in ["1", "2", "3"] {
        complete(&dir, id);
    }
    assert!(
        run(&dir, &["block", "--reason", "question"])
            .status
            .success()
    );
    assert_eq!(
        stdout(&hook(&repo, &["pre-push"])),
        format!("{}\n", blocked_push_text(&dir))
    );

    for (host, decision) in [("claude", "ask"), ("codex", "deny")] {
        let output = host_hook(host, &push_event(host, repo.path(), "git push"));
        assert_eq!(
            response(&output)["hookSpecificOutput"]["permissionDecision"],
            decision,
            "{host}"
        );
    }

    assert!(run(&dir, &["resume"]).status.success());
    assert!(run(&dir, &["approve", "push"]).status.success());
    assert_eq!(stdout(&hook(&repo, &["pre-push"])), "");
}

#[test]
fn hook_pre_push_keeps_asking_while_a_changed_plan_waits_for_approval() {
    let repo = temp_repo();
    let fresh = bundle(&repo, "hfresh");
    fs::write(fresh.join("plan.md"), THREE).unwrap();
    assert!(run(&fresh, &["submit-plan"]).status.success());
    assert_eq!(
        read_json(&fresh.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
    assert_eq!(stdout(&hook(&repo, &["pre-push"])), "");

    let dir = three_task_bundle(&repo, "hreplan");
    complete(&dir, "1");
    let plan = dir.join("plan.md");
    let edited = format!("{}\nextra line\n", fs::read_to_string(&plan).unwrap());
    fs::write(&plan, edited).unwrap();
    assert!(run(&dir, &["status"]).status.success());
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
    assert_eq!(
        stdout(&hook(&repo, &["pre-push"])),
        "A task bundle waits for its changed plan to be approved; pushing needs the user's approval.\n"
    );

    assert!(
        run(&dir, &["block", "--reason", "question"])
            .status
            .success()
    );
    assert_eq!(
        stdout(&hook(&repo, &["pre-push"])),
        "A task bundle is blocked while its changed plan waits for approval; pushing needs the user's approval.\n"
    );
}

#[test]
fn hook_pre_push_lets_a_push_go_once_a_blocked_bundle_is_abandoned() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "habandon");
    for id in ["1", "2", "3"] {
        complete(&dir, id);
    }
    assert!(
        run(&dir, &["block", "--reason", "question"])
            .status
            .success()
    );
    assert!(
        run(&dir, &["abandon", "--reason", "dropped"])
            .status
            .success()
    );
    assert_eq!(stdout(&hook(&repo, &["pre-push"])), "");
}

#[test]
fn hook_stop_nudges_once_per_task() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hstop");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);

    assert_eq!(stdout(&stop(&repo, &big)), "");

    complete(&dir, "1");
    let small = scratch.path().join("small.jsonl");
    fs::write(&small, claude_line(219_999)).unwrap();
    assert_eq!(stdout(&stop(&repo, &small)), "");

    let output = stop(&repo, &big);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), nudge_text(&dir, 230));
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["nudged_for"], "1");
    let last = last_journal(&dir);
    assert_eq!(last["cmd"], "handoff-nudge");
    assert_eq!(last["task"], "1");
    assert_eq!(last["from"], "executing");
    assert_eq!(last["to"], "executing");

    assert_eq!(stdout(&stop(&repo, &big)), "");

    complete(&dir, "2");
    assert!(stdout(&stop(&repo, &big)).starts_with("Context is at 230k tokens."));
    assert_eq!(read_json(&dir.join("state.json"))["nudged_for"], "2");
    assert_eq!(stdout(&stop(&repo, &big)), "");
}

#[test]
fn hook_stop_stays_quiet_when_the_handoff_is_fresh() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hfresh");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);
    complete(&dir, "1");

    fs::write(dir.join("handoff.md"), "# handoff\n").unwrap();
    assert_eq!(stdout(&stop(&repo, &big)), "");
    assert!(read_json(&dir.join("state.json"))["nudged_for"].is_null());

    fs::File::options()
        .write(true)
        .open(dir.join("handoff.md"))
        .unwrap()
        .set_modified(SystemTime::now() - Duration::from_secs(3600))
        .unwrap();
    assert!(stdout(&stop(&repo, &big)).starts_with("Context is at 230k tokens."));
}

#[test]
fn hook_stop_is_silent_without_a_usable_transcript_or_outside_executing() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hquiet");
    let scratch = tempfile::tempdir().unwrap();
    complete(&dir, "1");

    let missing = scratch.path().join("absent.jsonl");
    let output = stop(&repo, &missing);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");

    let output = hook(&repo, &["stop"]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");

    assert!(
        run(&dir, &["block", "--reason", "waiting"])
            .status
            .success()
    );
    assert_eq!(
        stdout(&stop(&repo, &transcript_with(&scratch, 230_000))),
        ""
    );
}

#[test]
fn hooks_fail_open_on_corrupt_state() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hcorrupt");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);
    fs::write(dir.join("state.json"), "{ not json").unwrap();

    for args in [
        vec!["session-start", "--source", "compact"],
        vec!["session-start", "--source", "startup"],
    ] {
        let output = hook(&repo, &args);
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        assert_eq!(stdout(&output), "", "{args:?}");
    }
    let output = stop(&repo, &big);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");

    let output = hook(&repo, &["pre-push"]);
    assert_eq!(output.status.code(), Some(0));
    let text = stdout(&output);
    assert!(
        text.starts_with("exuno task could not read the task state ("),
        "{text}"
    );
    assert!(
        text.ends_with("); pushing needs the user's approval.\n"),
        "{text}"
    );
}

#[test]
fn abandoned_bundle_is_ignored_like_a_done_one() {
    let repo = temp_repo();
    let dir = approved_bundle(&repo, "ignored");
    assert!(
        run(&dir, &["abandon", "--reason", "dropped"])
            .status
            .success()
    );

    let output = task()
        .args(["status", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "no active bundles\n");
    let output = task()
        .args(["next", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(6));
    for source in ["compact", "startup"] {
        assert_eq!(
            stdout(&hook(&repo, &["session-start", "--source", source])),
            ""
        );
    }
    assert_eq!(stdout(&hook(&repo, &["pre-push"])), "");

    let newer = approved_bundle(&repo, "newer");
    let output = task()
        .args(["status", "--json", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    let envelope: Value = serde_json::from_slice(&output.stdout).unwrap();
    let bundles = envelope["data"]["bundles"].as_array().unwrap();
    assert_eq!(bundles.len(), 1);
    assert_eq!(
        bundles[0]["bundle"].as_str().unwrap(),
        common::engine_path(&newer)
    );
    assert_eq!(
        stdout(&hook(&repo, &["pre-push"])),
        "A task bundle is executing; pushing needs the user's approval.\n"
    );
}

fn stop_as(repo: &Project, session: &str, extra: &[&str]) -> Output {
    let mut args = vec!["stop", "--session", session];
    args.extend_from_slice(extra);
    hook(repo, &args)
}

fn owned_bundle(repo: &Project, slug: &str, session: &str) -> PathBuf {
    let dir = three_task_bundle(repo, slug);
    assert!(run_as(&dir, session, &["next"]).status.success());
    dir
}

fn complete_as(dir: &Path, session: &str, id: &str) {
    assert!(run_as(dir, session, &["next"]).status.success());
    assert_eq!(run_as(dir, session, &["verify"]).status.code(), Some(0));
    let output = run_as(dir, session, &["done", id]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

fn hold_text(dir: &Path, done: usize, next: &str) -> String {
    format!(
        "Task bundle {dir} is still executing ({done} of 3 tasks done), and this session is the one working on it, so the turn continues here. Next: {next}\nIf only the user can unblock the work, run \"exuno task --bundle {dir} block --reason '<what you need>'\" and then ask them. A blocked bundle lets the turn end.\n",
        dir = common::canonical_engine_path(dir)
    )
}

fn nudge_text(dir: &Path, thousands: u64) -> String {
    format!(
        "Context is at {thousands}k tokens. Before continuing, update {}/handoff.md with the goal and current state, next steps, what was tried and failed, open questions, and how to verify. Then continue with \"exuno task next\".\n",
        common::canonical_engine_path(dir)
    )
}

#[test]
fn state_without_session_fields_still_loads() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "legacy-owner");
    let mut state = read_json(&dir.join("state.json"));
    state.as_object_mut().unwrap().remove("sessions");
    state.as_object_mut().unwrap().remove("stop_hold");
    fs::write(dir.join("state.json"), state.to_string()).unwrap();
    assert!(run(&dir, &["status"]).status.success());
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");
}

#[test]
fn hook_stop_holds_the_owning_session_while_executing() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "hold", "s-one");
    let before = read_json(&dir.join("state.json"))["version"]
        .as_u64()
        .unwrap();

    let output = stop_as(&repo, "s-one", &[]);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(
        stdout(&output),
        hold_text(
            &dir,
            0,
            "Continue task 1: implement it, run \"exuno task verify\", then \"exuno task done 1\" and \"exuno task checkpoint\"."
        )
    );
    assert_eq!(stderr(&output), "");
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["version"].as_u64().unwrap(), before + 1);
    assert_eq!(
        state["stop_hold"],
        serde_json::json!({ "at_version": before + 1, "blocks": 1 })
    );
    let last = last_journal(&dir);
    assert_eq!(last["cmd"], "stop-hold");
    assert_eq!(last["task"], "1");
    assert_eq!(last["from"], "executing");
    assert_eq!(last["to"], "executing");
    assert_eq!(
        last["detail"],
        serde_json::json!({ "blocks": 1, "session": "s-one" })
    );

    let envelope = task()
        .args(["hook", "stop", "--session", "s-one", "--json", "--cwd"])
        .arg(repo.path())
        .output()
        .unwrap();
    let value: Value = serde_json::from_slice(&envelope.stdout).unwrap();
    assert_eq!(value["type"], "hook");
    assert!(
        value["data"]["text"]
            .as_str()
            .unwrap()
            .starts_with("Task bundle ")
    );
}

#[test]
fn hook_stop_releases_outside_executing() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "release", "s-one");
    let phase = |dir: &Path| read_json(&dir.join("state.json"))["phase"].clone();

    assert!(
        run_as(&dir, "s-one", &["block", "--reason", "need a key"])
            .status
            .success()
    );
    assert_eq!(phase(&dir), "blocked");
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");

    assert!(run_as(&dir, "s-one", &["resume"]).status.success());
    assert!(stdout(&stop_as(&repo, "s-one", &[])).starts_with("Task bundle "));

    fs::write(dir.join("plan.md"), format!("{THREE}\nedited\n")).unwrap();
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");
    assert_eq!(phase(&dir), "awaiting_plan_approval");

    assert!(run_as(&dir, "s-one", &["approve", "plan"]).status.success());
    for id in ["1", "2", "3"] {
        assert!(stdout(&stop_as(&repo, "s-one", &[])).starts_with("Task bundle "));
        complete_as(&dir, "s-one", id);
    }
    assert_eq!(phase(&dir), "awaiting_push_approval");
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");

    assert!(run_as(&dir, "s-one", &["approve", "push"]).status.success());
    assert_eq!(phase(&dir), "done");
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");

    let dropped = owned_bundle(&repo, "dropped", "s-one");
    assert!(stdout(&stop_as(&repo, "s-one", &[])).starts_with("Task bundle "));
    assert!(
        run_as(&dropped, "s-one", &["abandon", "--reason", "not needed"])
            .status
            .success()
    );
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");
}

#[test]
fn hook_stop_ignores_other_sessions_and_ownerless_bundles() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "foreign");
    assert!(run(&dir, &["next"]).status.success());
    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");

    assert!(run_as(&dir, "s-one", &["verify"]).status.success());
    let version = read_json(&dir.join("state.json"))["version"].clone();
    assert_eq!(stdout(&stop_as(&repo, "s-two", &[])), "");
    assert_eq!(stdout(&stop_as(&repo, "", &[])), "");
    assert_eq!(stdout(&hook(&repo, &["stop"])), "");
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["version"], version);
    assert!(state["stop_hold"].is_null());
}

#[test]
fn hook_stop_follows_the_bundle_to_the_session_that_took_it_over() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "takeover", "s-one");
    assert!(run_as(&dir, "s-two", &["next"]).status.success());

    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");
    assert_eq!(
        stdout(&stop_as(&repo, "s-two", &[])),
        hold_text(
            &dir,
            0,
            "Continue task 1: implement it, run \"exuno task verify\", then \"exuno task done 1\" and \"exuno task checkpoint\"."
        )
    );
}

#[test]
fn hook_stop_goes_quiet_after_three_blocks_without_progress() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "stalled", "s-one");

    for blocks in 1..=3 {
        assert!(
            stdout(&stop_as(&repo, "s-one", &[])).starts_with("Task bundle "),
            "block {blocks}"
        );
        assert_eq!(
            read_json(&dir.join("state.json"))["stop_hold"]["blocks"],
            blocks
        );
    }
    let version = read_json(&dir.join("state.json"))["version"].clone();
    for _ in 0..2 {
        assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");
    }
    assert_eq!(read_json(&dir.join("state.json"))["version"], version);

    assert_eq!(run_as(&dir, "s-one", &["verify"]).status.code(), Some(0));
    assert!(stdout(&stop_as(&repo, "s-one", &[])).starts_with("Task bundle "));
    assert_eq!(read_json(&dir.join("state.json"))["stop_hold"]["blocks"], 1);
}

#[test]
fn hook_stop_does_not_hold_while_background_agents_run() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "background", "s-one");

    assert_eq!(
        stdout(&stop_as(&repo, "s-one", &["--background-agents", "1"])),
        ""
    );
    assert!(read_json(&dir.join("state.json"))["stop_hold"].is_null());
    assert!(
        stdout(&stop_as(&repo, "s-one", &["--background-agents", "0"])).starts_with("Task bundle ")
    );
}

#[test]
fn hook_stop_holds_when_the_transcript_cannot_be_read() {
    let repo = temp_repo();
    let _dir = owned_bundle(&repo, "no-transcript", "s-one");
    let scratch = tempfile::tempdir().unwrap();
    let missing = scratch.path().join("absent.jsonl");

    let output = stop_as(&repo, "s-one", &["--transcript", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stdout(&output).starts_with("Task bundle "));
    assert!(
        stderr(&output).starts_with("exuno task hook: "),
        "{}",
        stderr(&output)
    );
}

#[test]
fn hook_stop_holds_each_session_on_its_own_bundle() {
    let repo = temp_repo();
    let first = owned_bundle(&repo, "first", "s-one");
    let second = owned_bundle(&repo, "second", "s-two");

    let one = stdout(&stop_as(&repo, "s-one", &[]));
    assert!(
        one.starts_with(&format!(
            "Task bundle {} ",
            common::canonical_engine_path(&first)
        )),
        "{one}"
    );
    let two = stdout(&stop_as(&repo, "s-two", &[]));
    assert!(
        two.starts_with(&format!(
            "Task bundle {} ",
            common::canonical_engine_path(&second)
        )),
        "{two}"
    );
    assert_eq!(stdout(&stop_as(&repo, "s-three", &[])), "");
}

#[test]
fn hook_stop_combines_the_handoff_nudge_with_the_hold() {
    let repo = temp_repo();
    repo.git(&["switch", "--quiet", "-c", "feat/work"]);
    let dir = owned_bundle(&repo, "both", "s-one");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);
    complete_as(&dir, "s-one", "1");
    let before = read_json(&dir.join("state.json"))["version"]
        .as_u64()
        .unwrap();

    let text = stdout(&stop_as(
        &repo,
        "s-one",
        &["--transcript", big.to_str().unwrap()],
    ));
    assert_eq!(
        text,
        format!(
            "{}{}",
            nudge_text(&dir, 230),
            hold_text(
                &dir,
                1,
                "Checkpoint task 1: exuno task checkpoint --task 1 --message \"First\" --paths <files task 1 changed>"
            )
        )
    );
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["version"].as_u64().unwrap(), before + 1);
    assert_eq!(state["nudged_for"], "1");
    assert_eq!(state["stop_hold"]["blocks"], 1);
    let last = last_journal(&dir);
    assert_eq!(last["cmd"], "stop-hold");
    assert_eq!(
        last["detail"],
        serde_json::json!({ "blocks": 1, "session": "s-one", "tokens": 230_000 })
    );
}

#[test]
fn hook_stop_nudge_after_the_cap_keeps_the_hold_quiet() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "capped", "s-one");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);
    complete_as(&dir, "s-one", "1");
    for _ in 0..3 {
        assert!(stdout(&stop_as(&repo, "s-one", &[])).starts_with("Task bundle "));
    }

    let text = stdout(&stop_as(
        &repo,
        "s-one",
        &["--transcript", big.to_str().unwrap()],
    ));
    assert!(text.starts_with("Context is at 230k tokens."), "{text}");
    assert!(!text.contains("Task bundle "), "{text}");
    assert_eq!(last_journal(&dir)["cmd"], "handoff-nudge");
    assert_eq!(read_json(&dir.join("state.json"))["stop_hold"]["blocks"], 3);

    assert_eq!(stdout(&stop_as(&repo, "s-one", &[])), "");
}

#[test]
fn hook_stop_nudge_on_an_owned_bundle_skips_another_session() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "nudge-owner", "s-one");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);
    complete_as(&dir, "s-one", "1");

    assert_eq!(
        stdout(&stop_as(
            &repo,
            "s-two",
            &["--transcript", big.to_str().unwrap()]
        )),
        ""
    );
    assert!(read_json(&dir.join("state.json"))["nudged_for"].is_null());

    let text = stdout(&stop(&repo, &big));
    assert!(text.starts_with("Context is at 230k tokens."), "{text}");
    assert!(!text.contains("Task bundle "), "{text}");
    assert!(read_json(&dir.join("state.json"))["stop_hold"].is_null());
}

fn top_level_keys(state_json: &str) -> Vec<String> {
    state_json
        .lines()
        .filter(|line| line.starts_with("  \""))
        .map(|line| line[3..].split('"').next().unwrap().to_owned())
        .collect()
}

#[test]
fn a_bundle_written_by_agent_task_0_2_0_is_continued_without_migration() {
    let repo = temp_repo();
    git_in(repo.path(), &["checkout", "--quiet", "-b", "feat/demo"]);
    let dir = repo.join(".agent-work/ai-task--20261201T100000Z--demo--0a1b2c3d");
    fs::create_dir_all(&dir).unwrap();
    for name in ["state.json", "journal.jsonl", "plan.md", "spec.md"] {
        fs::copy(fixture("bundle-0.2.0").join(name), dir.join(name)).unwrap();
    }
    fs::write(repo.join(".agent-work/.gitignore"), "*\n").unwrap();
    let before = fs::read_to_string(dir.join("state.json")).unwrap();
    let journal_before = fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    assert_eq!(
        git_hash(repo.path(), &dir.join("plan.md")),
        "e9e290ce88805c5338fc2453b16a016c051eb667"
    );

    let output = run(&dir, &["status"]);
    assert_eq!(
        stdout(&output),
        "ai-task--20261201T100000Z--demo--0a1b2c3d\texecuting\t2\n",
        "{}",
        stderr(&output)
    );
    assert!(resume_text(&dir).contains("\nCurrent task: 2 — Second\n"));
    assert_eq!(fs::read_to_string(dir.join("state.json")).unwrap(), before);

    assert_eq!(run(&dir, &["verify"]).status.code(), Some(0));
    let after = fs::read_to_string(dir.join("state.json")).unwrap();
    assert_eq!(top_level_keys(&after), top_level_keys(&before));
    let state = read_json(&dir.join("state.json"));
    assert_eq!(state["version"], 10);
    assert_eq!(state["last_verify"]["exit_code"], 0);
    assert_eq!(
        state["tasks"][0]["commit"],
        "0123456789abcdef0123456789abcdef01234567"
    );
    assert_eq!(state["sessions"], serde_json::json!(["s-old"]));
    let journal = fs::read_to_string(dir.join("journal.jsonl")).unwrap();
    assert!(journal.starts_with(&journal_before));
    assert!(
        journal[journal_before.len()..].starts_with("{\"cmd\":\"verify\",\"detail\":{"),
        "{journal}"
    );

    assert_eq!(run(&dir, &["done", "2"]).status.code(), Some(0));
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_push_approval"
    );
    assert_eq!(stdout(&run(&dir, &["approve", "push"])), "done\n");
}

/// A documented hook payload from `tests/fixtures/task/hooks/`, pointed at `cwd`.
fn payload(name: &str, cwd: &Path) -> Value {
    let mut value = read_json(&fixture(&format!("hooks/{name}.json")));
    value["cwd"] = Value::from(cwd.to_str().unwrap());
    value
}

/// `exuno task hook <host>` with `stdin` as the payload.
fn host_hook(host: &str, stdin: &str) -> Output {
    task()
        .args(["hook", host])
        .write_stdin(stdin)
        .output()
        .unwrap()
}

/// The one JSON object a host hook printed, on one line.
fn response(output: &Output) -> Value {
    assert_eq!(output.status.code(), Some(0), "{}", stderr(output));
    let text = stdout(output);
    assert!(
        text.ends_with('\n') && !text[..text.len() - 1].contains('\n'),
        "{text:?}"
    );
    serde_json::from_str(&text).unwrap()
}

fn silent(output: &Output, case: &str) {
    assert_eq!(output.status.code(), Some(0), "{case}");
    assert_eq!(stdout(output), "", "{case}");
    assert_eq!(stderr(output), "", "{case}");
}

const FIRST_STEP: &str = "Continue task 1: implement it, run \"exuno task verify\", then \"exuno task done 1\" and \"exuno task checkpoint\".";

const SUPERVISE: &[&str] = &["supervise", "--host", "claude", "--budget-cents", "500"];

#[test]
fn supervise_validates_the_host_and_budget_before_plan_submission() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "settings");
    for (host, budget) in [("codex", "1"), ("claude", "0"), ("unknown", "0")] {
        let out = run(
            &dir,
            &["supervise", "--host", host, "--budget-cents", budget],
        );
        assert!(!out.status.success(), "{host} {budget}");
        assert_eq!(read_json(&dir.join("state.json"))["schema_version"], 1);
    }
    let out = run(
        &dir,
        &["supervise", "--host", "codex", "--budget-cents", "0"],
    );
    assert!(out.status.success(), "{}", stderr(&out));
    let submitted = run(&dir, &["submit-plan"]);
    assert!(stdout(&submitted).contains("subscription without a dollar cap"));
}

#[test]
fn supervised_budget_extension_keeps_the_push_gate_until_reapproval() {
    let repo = temp_repo();
    let dir = bundle(&repo, "terms");
    let state = || read_json(&dir.join("state.json"));
    let ok = |args: &[&str]| {
        let out = run(&dir, args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
        stdout(&out)
    };
    let higher = &["supervise", "--host", "claude", "--budget-cents", "550"];
    fs::write(dir.join("plan.md"), THREE).unwrap();
    assert_eq!(run(&dir, SUPERVISE).status.code(), Some(3));
    assert_eq!(state()["schema_version"], 1);
    repo.git(&["switch", "-c", "feature"]);
    ok(SUPERVISE);
    assert_eq!(
        state()["execution"],
        serde_json::json!({
            "host": "claude", "branch": "feature", "budget": 500, "launch": false,
            "limits": {"max_calls": 500, "max_fixes": 15, "max_restarts": 5,
                       "agent_timeout": 1200, "verify_timeout": 3600}
        })
    );
    assert!(ok(&["submit-plan"]).contains("500 cents total"));
    repo.git(&["switch", "-c", "wrong"]);
    assert_eq!(run(&dir, &["approve", "plan"]).status.code(), Some(3));
    repo.git(&["switch", "feature"]);
    ok(&["approve", "plan"]);
    let initial = state()["plan_hash"].clone();
    assert_eq!(run(&dir, higher).status.code(), Some(3));
    ok(&["block", "--reason", "exhausted budget"]);
    assert_eq!(run(&dir, SUPERVISE).status.code(), Some(3));
    assert_eq!(
        run(
            &dir,
            &["supervise", "--host", "codex", "--budget-cents", "0"]
        )
        .status
        .code(),
        Some(3)
    );
    repo.git(&["switch", "wrong"]);
    assert_eq!(run(&dir, higher).status.code(), Some(3));
    repo.git(&["switch", "feature"]);
    ok(higher);
    assert_eq!(state()["phase"], "awaiting_plan_approval");
    assert_eq!(state()["plan_hash"], initial);
    assert_eq!(state()["execution"]["budget"], 550);
    assert!(ok(&["resume-context"]).contains("550 cents total"));
    assert!(stdout(&hook(&repo, &["pre-push"])).contains("changed plan"));
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    ok(&["approve", "plan"]);
    assert_ne!(state()["plan_hash"], initial);
    ok(&["next"]);
}

#[test]
fn supervised_execution_settings_cannot_change_after_approval() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "settings");
    fs::write(dir.join("plan.md"), THREE).unwrap();
    assert!(run(&dir, SUPERVISE).status.success());
    assert!(run(&dir, &["submit-plan"]).status.success());
    let path = dir.join("state.json");
    let approved = read_json(&path)["execution"].clone();
    for (key, change) in [
        ("host", Value::from("codex")),
        ("branch", Value::from("other")),
        ("launch", Value::from(true)),
        ("budget", Value::from(501)),
    ] {
        let mut pending = read_json(&path);
        pending["execution"] = approved.clone();
        fs::write(&path, pending.to_string()).unwrap();
        assert!(run(&dir, &["approve", "plan"]).status.success());
        let mut changed = read_json(&path);
        changed["execution"][key] = change;
        fs::write(&path, changed.to_string()).unwrap();
        assert_eq!(run(&dir, &["next"]).status.code(), Some(3), "{key}");
        assert_eq!(read_json(&path)["phase"], "awaiting_plan_approval");
    }
}

#[test]
fn project_limits_are_overridden_by_flags_and_frozen_for_recovery() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "project-limits");
    fs::write(dir.join("plan.md"), THREE).unwrap();
    let config = ".ai/exuno.yaml";
    repo.write(config, "tasks:\n  limits:\n    max_calls: many\n");
    let invalid = run(&dir, SUPERVISE);
    assert!(!invalid.status.success());
    assert!(stderr(&invalid).contains("tasks.limits.max_calls"));
    repo.write(config, "tasks:\n  limits:\n    max_calls: 20\n    max_fixes: 2\n    max_restarts: 0\n    verify_timeout: 123\n    agent_timeout: 456\n");
    let mut args = SUPERVISE.to_vec();
    args.extend(["--max-calls", "10"]);
    assert!(run(&dir, &args).status.success());
    let limits = serde_json::json!({
        "max_calls": 10, "max_fixes": 2, "max_restarts": 0,
        "verify_timeout": 123, "agent_timeout": 456
    });
    assert_eq!(
        read_json(&dir.join("state.json"))["execution"]["limits"],
        limits
    );
    assert!(run(&dir, &["submit-plan"]).status.success());
    assert!(run(&dir, &["approve", "plan"]).status.success());
    repo.write(config, "tasks:\n  limits:\n    max_calls: 900\n");
    assert!(run(&dir, &["next"]).status.success());
    assert_eq!(
        read_json(&dir.join("state.json"))["execution"]["limits"],
        limits
    );
}

#[test]
fn role_models_come_from_the_project_and_flags_and_bind_approval() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "role-models");
    fs::write(dir.join("plan.md"), THREE).unwrap();
    let supervise = |models: &[&str]| {
        let mut args = SUPERVISE.to_vec();
        args.extend(models);
        run(&dir, &args)
    };
    let config = ".ai/exuno.yaml";
    repo.write(config, "tasks:\n  models:\n    reviewer: two words\n");
    let invalid = supervise(&[]);
    assert!(!invalid.status.success());
    assert!(stderr(&invalid).contains("tasks.models.reviewer requires a model name"));
    repo.write(
        config,
        "tasks:\n  models:\n    builder: sonnet\n    reviewer: haiku\n",
    );
    let refused = supervise(&["--builder-model", "-p"]);
    assert_eq!(refused.status.code(), Some(2));
    assert!(stderr(&refused).contains("--builder-model requires a model name"));
    let chosen = &["--reviewer-model", "sonnet", "--final-review-model", "opus"];
    assert!(supervise(chosen).status.success());
    let path = dir.join("state.json");
    assert_eq!(
        read_json(&path)["execution"]["models"],
        serde_json::json!({"builder": "sonnet", "reviewer": "sonnet", "final_review": "opus"})
    );
    assert!(
        stdout(&run(&dir, &["submit-plan"]))
            .contains("Models: builder sonnet, reviewer sonnet, final review opus")
    );
    assert!(run(&dir, &["approve", "plan"]).status.success());
    assert!(
        run(&dir, &["block", "--reason", "wrong tier"])
            .status
            .success()
    );
    assert_eq!(supervise(chosen).status.code(), Some(3));
    let changed = &["--builder-model", "opus", "--reviewer-model", "default"];
    assert!(supervise(changed).status.success());
    let state = read_json(&path);
    assert_eq!(state["phase"], "awaiting_plan_approval");
    assert_eq!(
        state["execution"]["models"],
        serde_json::json!({"builder": "opus", "final_review": "opus"})
    );
    assert!(
        stdout(&run(&dir, &["resume-context"]))
            .contains("Models: builder opus, reviewer host default, final review opus")
    );
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    let cleared = &[
        "--builder-model",
        "default",
        "--final-review-model",
        "default",
    ];
    assert!(supervise(cleared).status.success());
    assert!(read_json(&path)["execution"].get("models").is_none());
}

#[test]
fn web_research_starts_off_binds_approval_and_keeps_its_setting_until_changed() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "web-research");
    fs::write(dir.join("plan.md"), THREE).unwrap();
    let supervise = |extra: &[&str]| {
        let mut args = SUPERVISE.to_vec();
        args.extend(extra);
        run(&dir, &args)
    };
    let path = dir.join("state.json");
    assert!(supervise(&[]).status.success());
    assert!(read_json(&path)["execution"].get("web_research").is_none());
    assert!(stdout(&run(&dir, &["submit-plan"])).contains("Builder web research disabled."));
    assert!(supervise(&["--web-research", "on"]).status.success());
    assert_eq!(read_json(&path)["execution"]["web_research"], true);
    assert!(stdout(&run(&dir, &["resume-context"])).contains("Builder web research enabled."));
    assert!(run(&dir, &["approve", "plan"]).status.success());
    assert!(run(&dir, &["block", "--reason", "stuck"]).status.success());
    let unchanged = supervise(&[]);
    assert_eq!(unchanged.status.code(), Some(3));
    assert!(stderr(&unchanged).contains("models or web research"));
    assert_eq!(read_json(&path)["execution"]["web_research"], true);
    assert!(supervise(&["--web-research", "off"]).status.success());
    let state = read_json(&path);
    assert_eq!(state["phase"], "awaiting_plan_approval");
    assert!(state["execution"].get("web_research").is_none());
}

#[test]
fn custom_limits_bind_approval_and_control_capacity() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "custom-limits");
    fs::write(dir.join("plan.md"), THREE).unwrap();
    let configure = |calls: &str| {
        run(
            &dir,
            &[
                "supervise",
                "--host",
                "codex",
                "--budget-cents",
                "0",
                "--max-calls",
                calls,
                "--max-fixes",
                "0",
                "--max-restarts",
                "2",
                "--verify-timeout",
                "900",
                "--agent-timeout",
                "1800",
            ],
        )
    };
    assert!(!configure("0").status.success());
    assert!(configure("6").status.success());
    assert!(run(&dir, &["submit-plan"]).status.success());
    assert!(stderr(&run(&dir, &["approve", "plan"])).contains("only 6 remain"));
    let path = dir.join("state.json");
    assert!(configure("7").status.success());
    let summary = stdout(&run(&dir, &["resume-context"]));
    for term in ["7 calls", "0 fixes", "2 restarts", "900s", "1800s"] {
        assert!(summary.contains(term), "{summary}");
    }
    assert!(run(&dir, &["approve", "plan"]).status.success());
    assert!(!configure("8").status.success());
    let mut state = read_json(&path);
    state["execution"]["limits"]["max_calls"] = Value::from(8);
    fs::write(&path, state.to_string()).unwrap();
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
}

#[test]
fn supervised_approval_reserves_calls_for_every_worker_reviewer_and_final_review() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "limits");
    let plan = (1..=249)
        .map(|id| format!("### Task {id}: Change\n"))
        .collect::<String>();
    fs::write(dir.join("plan.md"), format!("{plan}### Task 250: More\n")).unwrap();
    assert!(run(&dir, SUPERVISE).status.success());
    assert!(run(&dir, &["submit-plan"]).status.success());
    let rejected = run(&dir, &["approve", "plan"]);
    assert_eq!(rejected.status.code(), Some(2));
    assert!(stderr(&rejected).contains("501 agent calls"));
    assert_eq!(
        read_json(&dir.join("state.json"))["phase"],
        "awaiting_plan_approval"
    );
    fs::write(dir.join("plan.md"), plan).unwrap();
    assert!(run(&dir, &["approve", "plan"]).status.success());
}

#[test]
fn supervised_approval_binds_spec_and_verification_command() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "inputs");
    let state_path = dir.join("state.json");
    let state = || read_json(&state_path);
    let ok = |args: &[&str]| {
        let out = run(&dir, args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    };
    fs::write(dir.join("plan.md"), THREE).unwrap();
    ok(SUPERVISE);
    ok(&["submit-plan"]);
    ok(&["approve", "plan"]);
    let initial = state()["plan_hash"].clone();
    fs::write(dir.join("spec.md"), "Updated scope").unwrap();
    assert_eq!(run(&dir, &["next"]).status.code(), Some(3));
    assert_eq!(state()["phase"], "awaiting_plan_approval");
    ok(&["approve", "plan"]);
    let revised = state()["plan_hash"].clone();
    assert_ne!(initial, revised);
    let mut changed = state();
    changed["verify_command"] = Value::from("echo changed");
    fs::write(&state_path, changed.to_string()).unwrap();
    assert_eq!(run(&dir, &["verify"]).status.code(), Some(3));
    assert_eq!(state()["phase"], "awaiting_plan_approval");
    assert!(!dir.join("verify").exists());
    ok(&["approve", "plan"]);
    assert_ne!(state()["plan_hash"], revised);
    ok(&["next"]);
}

#[test]
fn revised_order_never_assigns_unfinished_edits_to_a_prerequisite() {
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "reorder");
    fs::write(dir.join("plan.md"), THREE).unwrap();
    for args in [SUPERVISE, &["submit-plan"], &["approve", "plan"], &["next"]] {
        assert!(run(&dir, args).status.success());
    }
    fs::write(dir.join("plan.md"), format!("### Task 0: Setup\n{THREE}")).unwrap();
    assert!(!run(&dir, &["next"]).status.success());
    repo.write("README.md", "unfinished\n");
    assert!(!run(&dir, &["approve", "plan"]).status.success());
    repo.write("README.md", "demo\n");
    assert!(run(&dir, &["approve", "plan"]).status.success());
    let state: Value = serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert!(state["current_task"].is_null());
    assert_eq!(state["tasks"][1]["status"], "pending");
    assert!(run(&dir, &["next"]).status.success());
    let state: Value = serde_json::from_slice(&fs::read(dir.join("state.json")).unwrap()).unwrap();
    assert_eq!(state["current_task"], "0");
}

#[test]
fn supervised_reapproval_invalidates_review_and_next_requires_checkpoint() {
    use exuno::task::{Call, supervised};
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "reapproval");
    let mut call = Call {
        cwd: repo.path(),
        bundle: Some(&dir),
        warn: &mut Vec::new(),
    };
    let ok = |args: &[&str]| {
        let out = run(&dir, args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    };
    fs::write(dir.join("plan.md"), THREE).unwrap();
    ok(SUPERVISE);
    ok(&["submit-plan"]);
    ok(&["approve", "plan"]);
    ok(&["next"]);
    repo.write("README.md", "new\n");
    ok(&["verify"]);
    supervised::reviewed(&mut call, "1", "worker", "reviewer").unwrap();
    fs::write(dir.join("plan.md"), format!("{THREE}\nRevised\n")).unwrap();
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(3));
    ok(&["approve", "plan"]);
    ok(&["verify"]);
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(5));
    supervised::reviewed(&mut call, "1", "worker", "another").unwrap();
    ok(&["done", "1"]);
    repo.git(&["switch", "-c", "other-feature"]);
    assert_eq!(
        run(
            &dir,
            &[
                "checkpoint",
                "--task",
                "1",
                "--message",
                "Initial",
                "--paths",
                "README.md"
            ]
        )
        .status
        .code(),
        Some(3)
    );
    repo.git(&["switch", "feature"]);
    assert_eq!(run(&dir, &["next"]).status.code(), Some(5));
    ok(&[
        "checkpoint",
        "--task",
        "1",
        "--message",
        "Initial",
        "--paths",
        "README.md",
    ]);
    ok(&["next"]);
}

#[test]
fn supervised_review_covers_the_exact_branch_task_and_tree() {
    use exuno::task::{Call, supervised};
    let repo = temp_repo();
    repo.git(&["switch", "-c", "feature"]);
    let dir = bundle(&repo, "supervised");
    let mut call = Call {
        cwd: repo.path(),
        bundle: Some(&dir),
        warn: &mut Vec::new(),
    };
    let state = || read_json(&dir.join("state.json"));
    let ok = |args: &[&str]| {
        let out = run(&dir, args);
        assert!(out.status.success(), "{args:?}: {}", stderr(&out));
    };
    fs::write(dir.join("plan.md"), "### Task 1: Initial\n").unwrap();
    ok(SUPERVISE);
    assert_eq!(state()["schema_version"], 2);
    ok(&["submit-plan"]);
    ok(&["approve", "plan"]);
    ok(&["next"]);
    assert_eq!(run(&dir, SUPERVISE).status.code(), Some(3));
    repo.write("README.md", "new\n");
    ok(&["verify"]);
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(5));
    assert!(supervised::reviewed(&mut call, "1", "same", "same").is_err());
    assert!(supervised::reviewed(&mut call, "final", "worker", "reviewer").is_err());
    supervised::reviewed(&mut call, "1", "worker", "reviewer").unwrap();
    repo.write("README.md", "changed again\n");
    ok(&["verify"]);
    assert_eq!(run(&dir, &["done", "1"]).status.code(), Some(5));
    supervised::reviewed(&mut call, "1", "worker", "another").unwrap();
    assert!(run_as(&dir, "owner", &["done", "1"]).status.success());
    assert_eq!(state()["phase"], "finalizing");
    assert!(stdout(&stop_as(&repo, "owner", &[])).contains("still finalizing"));
    assert_eq!(run(&dir, &["approve", "push"]).status.code(), Some(3));
    ok(&["block", "--reason", "pending"]);
    assert!(stdout(&run(&dir, &["resume-context"])).contains("exuno task resume --bundle"));
    assert!(stdout(&stop_as(&repo, "owner", &[])).is_empty());
    assert!(stdout(&hook(&repo, &["pre-push"])).contains("blocked during finalization"));
    ok(&["resume"]);
    assert_eq!(state()["phase"], "finalizing");
    assert!(supervised::finalize(&mut call).is_err());
    ok(&[
        "checkpoint",
        "--task",
        "1",
        "--message",
        "Initial",
        "--paths",
        "README.md",
    ]);
    ok(&["verify"]);
    assert!(supervised::finalize(&mut call).is_err());
    supervised::reviewed(&mut call, "final", "worker", "fresh").unwrap();
    supervised::finalize(&mut call).unwrap();
    assert_eq!(state()["phase"], "awaiting_push_approval");
    repo.git(&["remote", "add", "origin", "../fixture.git"]);
    repo.git(&["switch", "-c", "wrong-branch"]);
    assert_eq!(run(&dir, &["approve", "push"]).status.code(), Some(5));
    repo.git(&["switch", "feature"]);
    fs::write(dir.join("plan.md"), "### Task 1: Initial\n\nRevised\n").unwrap();
    assert_eq!(run(&dir, &["approve", "push"]).status.code(), Some(3));
    assert_eq!(state()["phase"], "awaiting_plan_approval");
    assert!(state()["review"].is_null());
    assert!(state()["last_verify"].is_null());
    let reapprove = |call: &mut Call, label: &str| {
        ok(&["approve", "plan"]);
        assert_eq!(state()["phase"], "executing");
        assert_eq!(state()["tasks"][0]["status"], "pending");
        assert!(state()["tasks"][0]["commit"].is_null());
        assert!(state()["tasks"][0]["done_at"].is_null());
        ok(&["next"]);
        repo.write("README.md", label);
        ok(&["verify"]);
        supervised::reviewed(call, "1", "worker", label).unwrap();
        ok(&["done", "1"]);
        ok(&[
            "checkpoint",
            "--task",
            "1",
            "--message",
            label,
            "--paths",
            "README.md",
        ]);
        assert_eq!(state()["phase"], "finalizing");
    };
    reapprove(&mut call, "Revised");
    ok(&["verify"]);
    supervised::reviewed(&mut call, "final", "worker", "last").unwrap();
    supervised::finalize(&mut call).unwrap();
    fs::write(dir.join("spec.md"), "Updated scope").unwrap();
    assert_eq!(run(&dir, &["approve", "push"]).status.code(), Some(3));
    assert_eq!(state()["phase"], "awaiting_plan_approval");
    reapprove(&mut call, "Updated");
    ok(&["verify"]);
    supervised::reviewed(&mut call, "final", "worker", "updated").unwrap();
    supervised::finalize(&mut call).unwrap();
    assert!(stdout(&run(&dir, &["resume-context"])).contains("only approval"));
    ok(&["approve", "push"]);
    assert_eq!(state()["phase"], "awaiting_push_approval");
    assert!(stdout(&run(&dir, &["resume-context"])).contains("exuno task publish --bundle"));
}

#[test]
fn session_start_chooses_the_owner_even_when_another_bundle_is_newer() {
    let repo = temp_repo();
    let first = owned_bundle(&repo, "first", "owner-a");
    let mut unrelated = payload("claude-session-start", repo.path());
    unrelated["session_id"] = Value::from("unrelated");
    unrelated["source"] = Value::from("compact");
    silent(&host_hook("claude", &unrelated.to_string()), "unrelated");
    let second = owned_bundle(&repo, "second", "owner-b");
    for host in ["claude", "codex"] {
        for source in ["compact", "startup", "resume", "clear"] {
            let mut event = payload(&format!("{host}-session-start"), repo.path());
            event["source"] = Value::from(source);
            event["session_id"] = Value::from("owner-a");
            let answer = response(&host_hook(host, &event.to_string()));
            let text = answer["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap();
            assert!(
                text.contains(&common::canonical_engine_path(&first)),
                "{text}"
            );
            assert!(!text.contains(&common::canonical_engine_path(&second)));
            event["session_id"] = Value::from("unrelated");
            silent(&host_hook(host, &event.to_string()), "unrelated");
        }
    }
}

#[test]
fn host_hook_session_start_wraps_the_engine_text_for_both_hosts() {
    let repo = temp_repo();
    let _dir = verified_bundle(&repo, "hostsession", PASS);
    for host in ["claude", "codex"] {
        for source in ["compact", "startup", "resume", "clear", "fork"] {
            let mut event = payload(&format!("{host}-session-start"), repo.path());
            event["source"] = Value::from(source);
            let output = host_hook(host, &event.to_string());
            let text = stdout(&hook(&repo, &["session-start", "--source", source]));
            assert!(!text.is_empty(), "{source}");
            assert_eq!(
                response(&output),
                serde_json::json!({
                    "hookSpecificOutput": {
                        "hookEventName": "SessionStart",
                        "additionalContext": text.strip_suffix('\n').unwrap(),
                    }
                }),
                "{host} {source}"
            );
            assert_eq!(stderr(&output), "", "{host} {source}");
        }
    }
    let padded = format!("  {}\r\n", payload("claude-session-start", repo.path()));
    assert_eq!(
        response(&host_hook("claude", &padded))["hookSpecificOutput"]["hookEventName"],
        "SessionStart"
    );
}

#[test]
fn host_hook_session_start_is_silent_when_there_is_nothing_to_say() {
    let repo = temp_repo();
    let plain = tempfile::tempdir().unwrap();
    for host in ["claude", "codex"] {
        for cwd in [repo.path(), plain.path()] {
            let event = payload(&format!("{host}-session-start"), cwd);
            silent(&host_hook(host, &event.to_string()), host);
        }
    }
    let _dir = verified_bundle(&repo, "hostquiet", PASS);
    let mut event = payload("claude-session-start", repo.path());
    event["source"] = Value::from("unknown");
    silent(&host_hook("claude", &event.to_string()), "unknown source");
}

#[test]
fn host_hook_stop_blocks_the_owning_session_on_both_hosts() {
    for host in ["claude", "codex"] {
        let repo = temp_repo();
        let dir = owned_bundle(&repo, "hoststop", "s-one");
        let before = read_json(&dir.join("state.json"))["version"]
            .as_u64()
            .unwrap();
        let mut event = payload(&format!("{host}-stop"), repo.path());
        event["session_id"] = Value::from("s-one");
        event["transcript_path"] = Value::Null;
        event["stop_hook_active"] = Value::from(true);
        event.as_object_mut().unwrap().remove("background_tasks");

        let output = host_hook(host, &event.to_string());
        assert_eq!(
            response(&output),
            serde_json::json!({
                "decision": "block",
                "reason": hold_text(&dir, 0, FIRST_STEP).trim_end_matches('\n'),
            }),
            "{host}"
        );
        assert_eq!(stderr(&output), "", "{host}");
        assert_eq!(
            read_json(&dir.join("state.json"))["stop_hold"],
            serde_json::json!({ "at_version": before + 1, "blocks": 1 }),
            "{host}"
        );
        assert_eq!(
            last_journal(&dir)["detail"],
            serde_json::json!({ "blocks": 1, "session": "s-one" }),
            "{host}"
        );
    }
}

#[test]
fn host_hook_stop_counts_background_agents_on_claude_only() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "hostagents", "s-one");
    let stop_with = |host: &str, tasks: Value| {
        let mut event = payload(&format!("{host}-stop"), repo.path());
        event["session_id"] = Value::from("s-one");
        event["transcript_path"] = Value::Null;
        event["background_tasks"] = tasks;
        host_hook(host, &event.to_string())
    };
    let agents = serde_json::json!([
        { "type": "subagent" },
        { "type": "shell" },
        { "type": "workflow" }
    ]);

    silent(&stop_with("claude", agents.clone()), "two agents");
    silent(
        &stop_with("claude", serde_json::json!([{ "type": "teammate" }])),
        "a teammate",
    );
    assert!(read_json(&dir.join("state.json"))["stop_hold"].is_null());

    let shells =
        serde_json::json!([{ "type": "shell" }, { "type": "monitor" }, { "id": "untyped" }, 7]);
    assert_eq!(response(&stop_with("claude", shells))["decision"], "block");
    assert_eq!(
        response(&stop_with("claude", Value::from("many")))["decision"],
        "block"
    );
    assert_eq!(response(&stop_with("codex", agents))["decision"], "block");
}

fn stop_event(repo: &Project, tasks: Value) -> String {
    let mut event = payload("claude-stop", repo.path());
    event["session_id"] = Value::from("s-one");
    event["transcript_path"] = Value::Null;
    event["background_tasks"] = tasks;
    event.to_string()
}

#[test]
fn host_hook_stop_waits_for_a_background_verify_or_run() {
    let repo = temp_repo();
    let dir = owned_bundle(&repo, "waits", "s-one");
    for command in [
        "exuno task verify",
        "exuno task run --bundle \"/work/b\"",
        "cd /work && /opt/bin/exuno task --bundle /work/b verify --timeout 900 2>&1 | tail -5",
        "\"C:\\\\bin\\\\exuno.exe\" task verify",
        "exuno task --bundle=/work/b run; echo \"exit $?\"",
    ] {
        let tasks = serde_json::json!([
            { "type": "shell", "command": "npm start" },
            { "type": "shell", "command": command },
        ]);
        silent(&host_hook("claude", &stop_event(&repo, tasks)), command);
    }
    assert!(read_json(&dir.join("state.json"))["stop_hold"].is_null());
}

#[test]
fn host_hook_stop_holds_once_while_another_command_runs_in_the_background() {
    for task in [
        serde_json::json!({ "type": "shell", "command": "npm run dev" }),
        serde_json::json!({ "type": "shell", "command": "exuno task status && npm run verify" }),
        serde_json::json!({ "type": "shell", "command": "exuno task verify; npm run dev" }),
        serde_json::json!({ "type": "shell", "command": "npm run dev & exuno task verify" }),
        serde_json::json!({ "type": "shell", "command": "echo \"$(sleep 3600); exuno task verify\"" }),
        serde_json::json!({ "type": "shell", "command": "exuno task verify --timeout `serve`" }),
        serde_json::json!({ "type": "shell", "command": "exuno task verify | tee >(serve)" }),
        serde_json::json!({ "type": "shell", "command": "exuno task verify; tail -f app.log" }),
        serde_json::json!({ "type": "shell", "command": "exuno task verify; tail '-f' app.log" }),
        serde_json::json!({ "type": "shell", "command": format!("exuno task verify; echo {}", "x".repeat(976)) }),
        serde_json::json!({ "type": "shell", "command": format!("exuno task verify; echo {}", "🙂".repeat(488)) }),
        serde_json::json!({ "type": "shell", "command": "while ! exuno task verify; do sleep 60; done" }),
        serde_json::json!({ "type": "shell", "command": "rg \"exuno task run\" ." }),
        serde_json::json!({ "type": "shell", "command": "exuno task block --reason \"cannot run\"" }),
        serde_json::json!({ "type": "shell" }),
        serde_json::json!({ "type": "monitor", "command": "tail -f build.log" }),
    ] {
        let repo = temp_repo();
        let dir = owned_bundle(&repo, "server", "s-one");
        let busy = stop_event(&repo, serde_json::json!([task]));

        assert_eq!(
            response(&host_hook("claude", &busy))["reason"],
            format!(
                "{}If you are waiting for a background command to finish, end the turn again: its exit wakes this session.",
                hold_text(&dir, 0, FIRST_STEP)
            ),
            "{task}"
        );
        silent(&host_hook("claude", &busy), "the second stop");

        let idle = stop_event(&repo, serde_json::json!([]));
        assert_eq!(
            response(&host_hook("claude", &idle))["reason"],
            hold_text(&dir, 0, FIRST_STEP).trim_end_matches('\n'),
            "{task}"
        );
    }
}

#[test]
fn host_hook_stop_passes_the_transcript_for_the_handoff_nudge() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hostnudge");
    complete(&dir, "1");
    let scratch = tempfile::tempdir().unwrap();
    let big = transcript_with(&scratch, 230_000);
    let mut event = payload("claude-stop", repo.path());
    event["transcript_path"] = Value::from(big.to_str().unwrap());

    let output = host_hook("claude", &event.to_string());
    assert_eq!(
        response(&output),
        serde_json::json!({
            "decision": "block",
            "reason": nudge_text(&dir, 230).trim_end_matches('\n'),
        })
    );
    silent(&host_hook("claude", &event.to_string()), "nudged once");
}

#[test]
fn host_hook_stop_is_silent_when_nothing_holds_the_session() {
    let repo = temp_repo();
    let plain = tempfile::tempdir().unwrap();
    for host in ["claude", "codex"] {
        for cwd in [repo.path(), plain.path()] {
            let event = payload(&format!("{host}-stop"), cwd);
            silent(&host_hook(host, &event.to_string()), host);
        }
    }
    let dir = three_task_bundle(&repo, "hostfree");
    complete(&dir, "1");
    silent(
        &host_hook("codex", &payload("codex-stop", repo.path()).to_string()),
        "no transcript",
    );
    let mut absent = payload("codex-stop", repo.path());
    absent.as_object_mut().unwrap().remove("transcript_path");
    silent(
        &host_hook("codex", &absent.to_string()),
        "no transcript_path key",
    );
    let mut event = payload("codex-stop", repo.path());
    event["transcript_path"] = Value::from(7);
    event["session_id"] = Value::from(5);
    silent(
        &host_hook("codex", &event.to_string()),
        "fields of the wrong type",
    );
}

#[test]
fn host_hook_lets_the_host_continue_on_a_payload_it_cannot_use() {
    let repo = temp_repo();
    let _dir = verified_bundle(&repo, "hostbroken", PASS);
    let cwd = repo.path().to_str().unwrap();
    let cases = [
        (String::new(), "the payload is not a JSON object"),
        ("{ not json".to_owned(), "the payload is not a JSON object"),
        (
            serde_json::json!({ "cwd": cwd }).to_string(),
            "the payload has no hook_event_name",
        ),
        (
            serde_json::json!({ "hook_event_name": "PostToolUse", "cwd": cwd }).to_string(),
            "no answer for the event PostToolUse",
        ),
        (
            serde_json::json!({ "hook_event_name": "SessionStart", "source": "compact" })
                .to_string(),
            "the payload has no cwd",
        ),
        (
            serde_json::json!({ "hook_event_name": "SessionStart", "cwd": cwd }).to_string(),
            "the SessionStart payload has no source",
        ),
    ];
    for host in ["claude", "codex"] {
        for (stdin, line) in &cases {
            let output = host_hook(host, stdin);
            assert_eq!(output.status.code(), Some(0), "{stdin}");
            assert_eq!(stdout(&output), "", "{stdin}");
            assert_eq!(
                stderr(&output),
                format!("exuno task hook: {line}\n"),
                "{stdin}"
            );
        }
    }
}

#[test]
fn host_hook_ignores_everything_after_the_host_word_and_exits_0() {
    for extra in [
        vec!["--json"],
        vec!["--cwd"],
        vec!["--help"],
        vec!["--bundle", "x", "--bundle", "y"],
        vec!["later"],
    ] {
        let output = task()
            .args(["hook", "claude"])
            .args(&extra)
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(0), "{extra:?}");
        assert_eq!(stdout(&output), "", "{extra:?}");
        assert_eq!(
            stderr(&output),
            format!("exuno task hook: unexpected argument: {}\n", extra[0]),
            "{extra:?}"
        );
    }
    let before = task().args(["--json", "hook", "codex"]).output().unwrap();
    assert_eq!(before.status.code(), Some(2));
    assert_eq!(stdout(&before), "");
    assert_eq!(
        stderr(&before),
        "Error: usage: write the host hook as \"exuno task hook codex\", with no option before the host word\n"
    );
}

#[test]
fn host_hook_fails_open_on_corrupt_state() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hostcorrupt");
    fs::write(dir.join("state.json"), "{ not json").unwrap();
    for (host, name) in [("claude", "claude-session-start"), ("codex", "codex-stop")] {
        let output = host_hook(host, &payload(name, repo.path()).to_string());
        assert_eq!(output.status.code(), Some(0), "{name}");
        assert_eq!(stdout(&output), "", "{name}");
        assert!(
            stderr(&output).starts_with("warning: skipping "),
            "{name}: {}",
            stderr(&output)
        );
        assert_eq!(stderr(&output).lines().count(), 1, "{name}");
    }
}

#[test]
fn task_help_lists_the_host_hook() {
    let help = stdout(&task().arg("--help").output().unwrap());
    assert!(
        help.contains("\n    exuno task hook claude|codex\n"),
        "{help}"
    );
    assert!(
        help.contains("    hook claude and hook codex read the host's hook payload on stdin and\n"),
        "{help}"
    );
}

/// A PreToolUse payload for `host` whose shell command is `command`, run in `cwd`.
fn push_event(host: &str, cwd: &Path, command: &str) -> String {
    let mut event = payload(&format!("{host}-pre-tool-use"), cwd);
    event["tool_input"]["command"] = Value::from(command);
    event.to_string()
}

fn gate(decision: &str, reason: &str) -> Value {
    serde_json::json!({
        "hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }
    })
}

const EXECUTING: &str = "A task bundle is executing; pushing needs the user's approval.";

#[test]
fn host_hook_pre_tool_use_asks_on_claude_and_denies_on_codex() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hostpush");
    for (host, decision) in [("claude", "ask"), ("codex", "deny")] {
        let event = payload(&format!("{host}-pre-tool-use"), repo.path());
        let output = host_hook(host, &event.to_string());
        assert_eq!(response(&output), gate(decision, EXECUTING), "{host}");
        assert_eq!(stderr(&output), "", "{host}");
    }

    for id in ["1", "2", "3"] {
        complete(&dir, id);
    }
    assert_eq!(
        response(&host_hook(
            "claude",
            &push_event("claude", repo.path(), "git push")
        )),
        gate("ask", &awaiting_push_text(&dir))
    );

    assert!(run(&dir, &["approve", "push"]).status.success());
    silent(
        &host_hook("claude", &push_event("claude", repo.path(), "git push")),
        "after approve push",
    );
}

#[test]
fn host_hook_pre_tool_use_is_silent_without_a_push_or_a_bundle() {
    let repo = temp_repo();
    let plain = tempfile::tempdir().unwrap();
    for host in ["claude", "codex"] {
        silent(
            &host_hook(host, &push_event(host, repo.path(), "git push")),
            "no bundle",
        );
        silent(
            &host_hook(host, &push_event(host, plain.path(), "git push")),
            "no repository",
        );
    }

    let _dir = three_task_bundle(&repo, "hostother");
    for command in [
        "git status",
        "echo git pushover",
        "git log --grep push",
        "git push-foo",
        "git stash push",
        "",
    ] {
        silent(
            &host_hook("claude", &push_event("claude", repo.path(), command)),
            command,
        );
    }
    for input in [
        serde_json::json!({ "file_path": "notes.txt", "content": "git push" }),
        serde_json::json!({ "command": 7 }),
        serde_json::json!("git push"),
        Value::Null,
    ] {
        let mut event = payload("claude-pre-tool-use", repo.path());
        event["tool_input"] = input;
        let stdin = event.to_string();
        silent(&host_hook("claude", &stdin), &stdin);
    }
}

#[test]
fn host_hook_pre_tool_use_checks_the_directory_the_push_names() {
    let repo = temp_repo();
    let _dir = three_task_bundle(&repo, "hostdir");
    let session = tempfile::tempdir().unwrap();
    let other = tempfile::tempdir().unwrap();
    let native = repo.path().to_str().unwrap();
    let slashed = common::engine_path(repo.path());
    let parent = repo.path().parent().unwrap();
    let name = repo.path().file_name().unwrap().to_str().unwrap();
    let elsewhere = other.path().to_str().unwrap();

    for command in [
        format!("git -C \"{native}\" push"),
        format!("git -C '{native}' push origin main"),
        format!("git -C \"{slashed}\" push"),
        format!("git -C \"{}\" -C {name} push", parent.to_str().unwrap()),
        format!("git -C \"{elsewhere}\" status && git -C \"{native}\" push"),
        format!("git push && git -C \"{native}\" push"),
        format!("git -C \"{native}\" push && git push"),
    ] {
        let output = host_hook("claude", &push_event("claude", session.path(), &command));
        assert_eq!(response(&output), gate("ask", EXECUTING), "{command}");
    }
    let relative = host_hook(
        "codex",
        &push_event("codex", parent, &format!("git -C {name} push")),
    );
    assert_eq!(response(&relative), gate("deny", EXECUTING));

    for command in [
        format!("git -C \"{native}\" status"),
        format!("git -C \"{elsewhere}\" push"),
        format!("git -C \"{native}\" status && git push"),
    ] {
        silent(
            &host_hook("claude", &push_event("claude", session.path(), &command)),
            &command,
        );
    }

    let outer = tempfile::tempdir().unwrap();
    let spaced = outer.path().join("with space");
    fs::create_dir(&spaced).unwrap();
    git_in(&spaced, &["init", "--quiet"]);
    let init = task()
        .args(["init", "--slug", "hostspace", "--verify", PASS, "--cwd"])
        .arg(&spaced)
        .output()
        .unwrap();
    assert!(init.status.success(), "{}", stderr(&init));
    let spaced_dir = PathBuf::from(stdout(&init).trim());
    fs::write(spaced_dir.join("plan.md"), THREE).unwrap();
    for args in [vec!["submit-plan"], vec!["approve", "plan"]] {
        assert!(run(&spaced_dir, &args).status.success(), "{args:?}");
    }
    let spaced_text = spaced.to_str().unwrap();
    let command = format!("git -C \"{spaced_text}\" push");
    let output = host_hook("claude", &push_event("claude", session.path(), &command));
    assert_eq!(response(&output), gate("ask", EXECUTING), "{command}");

    let start = host_hook(
        "claude",
        &payload("claude-session-start", &spaced).to_string(),
    );
    assert!(
        response(&start)["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
}

#[test]
fn host_hook_pre_tool_use_falls_back_to_the_session_directory() {
    let repo = temp_repo();
    let _dir = three_task_bundle(&repo, "hostfallback");
    for command in [
        "git -C \"$PWD\" push",
        "git -C \"$(git rev-parse --show-toplevel)\" push",
        "git -C /exuno-task-tests-absent-directory push",
    ] {
        let output = host_hook("claude", &push_event("claude", repo.path(), command));
        assert_eq!(response(&output), gate("ask", EXECUTING), "{command}");
    }
}

#[test]
fn host_hook_pre_tool_use_reads_a_tilde_from_the_home_directory() {
    let repo = temp_repo();
    let _dir = three_task_bundle(&repo, "hosthome");
    let session = tempfile::tempdir().unwrap();
    let parent = repo.path().parent().unwrap();
    let name = repo.path().file_name().unwrap().to_str().unwrap();
    let at_home = |home: &Path, command: &str| {
        task()
            .args(["hook", "claude"])
            .env("HOME", home)
            .env_remove("MSYSTEM")
            .write_stdin(push_event("claude", session.path(), command))
            .output()
            .unwrap()
    };

    for command in [
        format!("git -C ~/{name} push"),
        format!("git -C \"~/{name}\" push"),
    ] {
        assert_eq!(
            response(&at_home(parent, &command)),
            gate("ask", EXECUTING),
            "{command}"
        );
    }
    assert_eq!(
        response(&at_home(repo.path(), "git -C ~ push")),
        gate("ask", EXECUTING)
    );
    silent(
        &at_home(session.path(), &format!("git -C ~/{name} push")),
        "another home",
    );
}

#[test]
fn host_hook_pre_tool_use_asks_when_the_state_cannot_be_read() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hostunreadable");
    fs::write(dir.join("state.json"), "{ not json").unwrap();
    let answer = response(&host_hook(
        "codex",
        &push_event("codex", repo.path(), "git push"),
    ));
    assert_eq!(answer["hookSpecificOutput"]["permissionDecision"], "deny");
    let reason = answer["hookSpecificOutput"]["permissionDecisionReason"]
        .as_str()
        .unwrap();
    assert!(
        reason.starts_with("exuno task could not read the task state ("),
        "{reason}"
    );
    assert!(
        reason.ends_with("); pushing needs the user's approval."),
        "{reason}"
    );
}

#[test]
fn host_hook_stop_names_a_transcript_that_does_not_exist_and_lets_the_host_continue() {
    let repo = temp_repo();
    let dir = three_task_bundle(&repo, "hostmissing");
    complete(&dir, "1");
    let output = host_hook("claude", &payload("claude-stop", repo.path()).to_string());
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(stdout(&output), "");
    let text = stderr(&output);
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.starts_with("exuno task hook: "), "{text}");
}

#[test]
fn host_hook_reads_a_payload_up_to_8_mib_and_lets_a_larger_one_through() {
    let limit = 8 * 1024 * 1024;
    let repo = temp_repo();
    let _dir = verified_bundle(&repo, "hostlimit", PASS);
    let event = payload("claude-session-start", repo.path()).to_string();
    let expected = response(&host_hook("claude", &event));

    let full = format!("{event}{}", " ".repeat(limit - event.len()));
    assert_eq!(full.len(), limit);
    assert_eq!(response(&host_hook("claude", &full)), expected);

    let over = format!("{full} ");
    assert_eq!(over.len(), limit + 1);
    let output = host_hook("claude", &over);
    assert_eq!(output.status.code(), Some(0));
    assert_eq!(stdout(&output), "");
    assert_eq!(
        stderr(&output),
        "exuno task hook: the payload is larger than 8 MiB\n"
    );
}
