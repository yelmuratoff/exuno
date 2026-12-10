//! `exuno task`: the lifecycle of one planned agent task, through the binary.

mod common;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;

use assert_cmd::Command;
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
