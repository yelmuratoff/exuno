use std::io::{BufRead, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::Error;
use crate::engine::staging::write_beside;
use crate::task::shell;

const OUTPUT_LIMIT: u64 = 8 * 1024 * 1024;
const POLL: Duration = Duration::from_millis(20);

pub struct Reply {
    pub id: String,
    pub text: String,
    pub cents: u32,
}

pub fn run(
    (cwd, pid_path): (&Path, &Path),
    binary: &Path,
    host: &str,
    review: bool,
    prompt: &str,
    cents: u32,
    timeout: u64,
) -> Result<Reply, Error> {
    if timeout == 0 || prompt.trim().is_empty() {
        return Err(Error::TaskUsage(
            "an agent needs a prompt and a positive timeout".into(),
        ));
    }
    let mut cmd = command(binary, host, review, cents)?;
    cmd.current_dir(cwd)
        .env("EXUNO_TASK_CHILD", "1")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CODEX_SESSION_ID");
    let bytes = exchange(cmd, prompt, Duration::from_secs(timeout), pid_path, cents)?;
    match host {
        "claude" => claude_reply(&bytes, cents),
        "codex" => codex_reply(&bytes),
        _ => unreachable!("command validates the host"),
    }
}

fn command(binary: &Path, host: &str, review: bool, cents: u32) -> Result<Command, Error> {
    let mut cmd = Command::new(binary);
    match host {
        "claude" if cents == 0 => {
            return Err(Error::TaskUsage("Claude requires a positive budget".into()));
        }
        "claude" => {
            let tools = if review {
                "Read,Grep,Glob"
            } else {
                "Read,Grep,Glob,Edit,Write"
            };
            cmd.args([
                "-p",
                "--output-format",
                "json",
                "--restricted",
                "--strict-mcp-config",
                "--no-session-persistence",
                "--tools",
                tools,
                "--permission-mode",
                if review { "dontAsk" } else { "acceptEdits" },
                "--permission-prompts",
                "none",
                "--max-budget-usd",
            ])
            .arg(format!("{}.{:02}", cents / 100, cents % 100));
        }
        "codex" if cents != 0 => {
            return Err(Error::TaskUsage(
                "codex exec cannot enforce a dollar budget".into(),
            ));
        }
        "codex" => {
            cmd.env_remove("OPENAI_API_KEY").env_remove("CODEX_API_KEY");
            cmd.args([
                "exec",
                "--ephemeral",
                "--json",
                "--sandbox",
                if review {
                    "read-only"
                } else {
                    "workspace-write"
                },
                "--disable",
                "apps",
                "--disable",
                "multi_agent",
                "--disable",
                "multi_agent_v2",
                "-c",
                "model_provider=\"openai\"",
                "-c",
                "forced_login_method=\"chatgpt\"",
                "-c",
                "approval_policy=\"never\"",
                "-c",
                "sandbox_workspace_write.network_access=false",
                "-c",
                "web_search=\"disabled\"",
                "-c",
                "mcp_servers={}",
                "-",
            ]);
        }
        _ => {
            return Err(Error::TaskUsage(
                "expected agent host claude or codex".into(),
            ));
        }
    }
    Ok(cmd)
}

fn exchange(
    mut cmd: Command,
    prompt: &str,
    timeout: Duration,
    pid_path: &Path,
    cents: u32,
) -> Result<Vec<u8>, Error> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| Error::task_internal(format!("could not start agent: {e}")))?;
    let result = write_beside(pid_path, child.id().to_string().as_bytes())
        .and_then(|()| communicate(&mut child, prompt, timeout, cents));
    if result.is_err() && !matches!(child.try_wait(), Ok(Some(_))) {
        if !shell::end_tree(&mut child) {
            child.kill().map_err(Error::task_internal)?;
        }
        child.wait().map_err(Error::task_internal)?;
    }
    result
}

fn read_output(reader: impl Read) -> Result<Vec<u8>, Error> {
    let mut output = Vec::new();
    reader
        .take(OUTPUT_LIMIT + 1)
        .read_to_end(&mut output)
        .map_err(Error::task_internal)?;
    if output.len() as u64 > OUTPUT_LIMIT {
        return Err(Error::task_internal("agent output exceeds 8 MiB"));
    }
    Ok(output)
}

fn communicate(
    child: &mut Child,
    prompt: &str,
    timeout: Duration,
    cents: u32,
) -> Result<Vec<u8>, Error> {
    let start = Instant::now();
    let mut input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    let prompt = prompt.to_owned();
    let writer = thread::Builder::new()
        .spawn(move || input.write_all(prompt.as_bytes()))
        .map_err(Error::task_internal)?;
    let reader = thread::Builder::new()
        .spawn(move || read_output(output))
        .map_err(Error::task_internal)?;
    while !reader.is_finished() {
        if start.elapsed() >= timeout {
            return Err(Error::task_internal("agent timed out"));
        }
        thread::sleep(POLL);
    }
    let bytes = reader
        .join()
        .map_err(|_| Error::task_internal("agent reader panicked"))??;
    loop {
        if let Some(status) = child.try_wait().map_err(Error::task_internal)? {
            if !status.success() {
                if serde_json::from_slice::<Value>(&bytes).is_ok_and(|v| over_budget(&v, cents)) {
                    return Err(Error::TaskBudgetExceeded);
                }
                return Err(Error::task_internal(format!("agent failed with {status}")));
            }
            if writer.is_finished() {
                writer
                    .join()
                    .map_err(|_| Error::task_internal("agent writer panicked"))?
                    .map_err(Error::task_internal)?;
                return Ok(bytes);
            }
        }
        if start.elapsed() >= timeout {
            return Err(Error::task_internal("agent timed out"));
        }
        thread::sleep(POLL);
    }
}

fn reply(id: &str, text: &str, cents: u32) -> Result<Reply, Error> {
    if id.is_empty()
        || id.len() > 128
        || !id
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        || text.trim().is_empty()
    {
        return Err(Error::task_internal(
            "missing or invalid agent session ID or reply",
        ));
    }
    Ok(Reply {
        id: id.into(),
        text: text.into(),
        cents,
    })
}

fn over_budget(data: &Value, cap: u32) -> bool {
    data["subtype"] == "error_max_budget_usd"
        || data["total_cost_usd"]
            .as_f64()
            .is_some_and(|cost| cost > f64::from(cap) / 100.0)
}

fn claude_reply(bytes: &[u8], cap: u32) -> Result<Reply, Error> {
    let data: Value = serde_json::from_slice(bytes)
        .map_err(|_| Error::task_internal("invalid Claude result JSON"))?;
    if over_budget(&data, cap) {
        return Err(Error::TaskBudgetExceeded);
    }
    let dollars = data["total_cost_usd"]
        .as_f64()
        .filter(|cost| *cost >= 0.0)
        .ok_or_else(|| Error::task_internal("missing or invalid Claude cost"))?;
    if data["type"] != "result" || data["subtype"] != "success" || data["is_error"] != false {
        return Err(Error::task_internal("Claude did not complete successfully"));
    }
    reply(
        data["session_id"].as_str().unwrap_or_default(),
        data["result"].as_str().unwrap_or_default(),
        (dollars * 100.0).ceil() as u32,
    )
}

fn codex_reply(bytes: &[u8]) -> Result<Reply, Error> {
    let mut id = None;
    let mut message = String::new();
    let mut complete = false;
    for line in bytes.lines() {
        let line = line.map_err(Error::task_internal)?;
        if line.trim().is_empty() {
            continue;
        }
        let event: Value = serde_json::from_str(&line)
            .map_err(|_| Error::task_internal("invalid Codex JSON event"))?;
        if complete {
            return Err(Error::task_internal("unexpected event after Codex turn"));
        }
        match event["type"].as_str() {
            Some("thread.started") if id.is_none() => {
                id = event["thread_id"].as_str().map(str::to_owned);
            }
            Some("item.completed") if event["item"]["type"] == "agent_message" => {
                message = event["item"]["text"].as_str().unwrap_or_default().into();
            }
            Some("turn.completed") => complete = true,
            Some("thread.started" | "turn.failed" | "error") | None => {
                return Err(Error::task_internal(
                    "Codex returned an error or invalid thread",
                ));
            }
            _ => {}
        }
    }
    if !complete {
        return Err(Error::task_internal("Codex did not complete the turn"));
    }
    reply(id.as_deref().unwrap_or_default(), &message, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_host_that_enforces_dollar_budgets_takes_a_positive_cap() {
        let bin = Path::new("agent");
        assert!(command(bin, "other", false, 500).is_err());
        assert!(command(bin, "codex", false, 500).is_err());
        assert!(command(bin, "claude", true, 0).is_err());

        for review in [false, true] {
            let claude = command(bin, "claude", review, 105).unwrap();
            let args: Vec<_> = claude.get_args().map(|a| a.to_str().unwrap()).collect();
            assert!(args.windows(2).any(|p| p == ["--max-budget-usd", "1.05"]));
            let tools = args.windows(2).find(|p| p[0] == "--tools").unwrap()[1];
            assert_eq!(tools.contains("Write"), !review);
            assert_eq!(tools.contains("Edit"), !review);
            assert!(!tools.contains("Bash") && !tools.contains("Agent"));
            let codex = command(bin, "codex", review, 0).unwrap();
            let args: Vec<_> = codex.get_args().map(|a| a.to_str().unwrap()).collect();
            let mode = if review {
                "read-only"
            } else {
                "workspace-write"
            };
            assert!(args.windows(2).any(|p| p == ["--sandbox", mode]));
            assert!(args.contains(&"sandbox_workspace_write.network_access=false"));
            assert!(args.contains(&"forced_login_method=\"chatgpt\""));
            assert!(args.contains(&"model_provider=\"openai\""));
            for key in ["OPENAI_API_KEY", "CODEX_API_KEY"] {
                assert!(
                    codex
                        .get_envs()
                        .any(|(name, value)| name == key && value.is_none())
                );
            }
        }
    }

    #[test]
    fn claude_requires_a_successful_result_with_a_cost_and_session() {
        let mut result = serde_json::json!({
            "type":"result", "subtype":"success", "is_error":false, "session_id":"worker-1",
            "result":"complete", "total_cost_usd":0.01001
        });
        let reply = claude_reply(result.to_string().as_bytes(), 100).unwrap();
        assert_eq!(reply.id, "worker-1");
        assert_eq!(reply.text, "complete");
        assert_eq!(reply.cents, 2);
        for (key, value) in [
            ("is_error", serde_json::json!(true)),
            ("total_cost_usd", serde_json::json!(1.01)),
            ("total_cost_usd", serde_json::json!(-1)),
            ("total_cost_usd", Value::Null),
            ("session_id", serde_json::json!("")),
            ("result", serde_json::json!("  ")),
            ("subtype", serde_json::json!("error_max_budget_usd")),
        ] {
            let original = result[key].take();
            result[key] = value;
            assert!(
                claude_reply(result.to_string().as_bytes(), 100).is_err(),
                "{key}"
            );
            result[key] = original;
        }
    }

    #[test]
    fn codex_takes_the_last_agent_message_of_one_completed_thread() {
        let events = r#"{"type":"thread.started","thread_id":"thread-1"}
{"type":"turn.started"}
{"type":"item.completed","item":{"type":"agent_message","text":"looking"}}
{"type":"item.completed","item":{"type":"command_execution","text":"ignore"}}
{"type":"item.completed","item":{"type":"agent_message","text":"review"}}
{"type":"turn.completed"}"#;
        let reply = codex_reply(events.as_bytes()).unwrap();
        assert_eq!(reply.id, "thread-1");
        assert_eq!(reply.text, "review");
        assert_eq!(reply.cents, 0);
        for bad in [
            events.replace("turn.completed", "turn.failed"),
            events.replace("thread.started", "unknown"),
            events.replace("agent_message", "command_execution"),
            events.replace("turn.completed", "item.started"),
            events.repeat(2),
            format!("{events}\n{{\"type\":\"error\"}}"),
        ] {
            assert!(codex_reply(bad.as_bytes()).is_err());
        }
    }

    #[test]
    fn host_output_is_bounded() {
        assert!(read_output(std::io::repeat(b'x')).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn streams_a_large_prompt_and_stops_an_unresponsive_child() {
        let input = "x".repeat(512 * 1024);
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("child.pid");
        let output = exchange(
            Command::new("/bin/cat"),
            &input,
            Duration::from_secs(5),
            &pid,
            0,
        )
        .unwrap();
        assert!(
            std::fs::read_to_string(&pid)
                .unwrap()
                .parse::<u32>()
                .unwrap()
                > 0
        );
        assert_eq!(output, input.as_bytes());
        let mut sleeper = Command::new("/bin/sleep");
        sleeper.arg("20");
        let now = Instant::now();
        let err = exchange(sleeper, &input, Duration::from_millis(100), &pid, 0).unwrap_err();
        assert!(err.to_string().contains("timed out"));
        assert!(now.elapsed() < Duration::from_secs(7));
    }
}
