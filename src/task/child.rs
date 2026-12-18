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

pub struct Request<'a> {
    pub cwd: &'a Path,
    pub pid_path: &'a Path,
    pub binary: &'a Path,
    pub host: &'a str,
    pub review: bool,
    pub model: Option<&'a str>,
    pub web: bool,
    pub prompt: &'a str,
    pub cents: u32,
    pub timeout: u64,
}

pub fn run(request: Request<'_>) -> Result<Reply, Error> {
    if request.timeout == 0 || request.prompt.trim().is_empty() {
        return Err(Error::TaskUsage(
            "an agent needs a prompt and a positive timeout".into(),
        ));
    }
    let mut cmd = command(&request)?;
    cmd.current_dir(request.cwd)
        .env("EXUNO_TASK_CHILD", "1")
        .env_remove("CLAUDE_CODE_SESSION_ID")
        .env_remove("CODEX_THREAD_ID")
        .env_remove("CODEX_SESSION_ID");
    exchange(cmd, &request)
}

fn parse_output(bytes: &[u8], request: &Request<'_>) -> Result<Reply, Error> {
    match request.host {
        "claude" => claude_reply(bytes, request.cents),
        "codex" => codex_reply(bytes),
        _ => unreachable!("command validates the host"),
    }
}

fn command(request: &Request<'_>) -> Result<Command, Error> {
    let &Request {
        binary,
        host,
        review,
        model,
        web,
        cents,
        ..
    } = request;
    let web = web && !review;
    let mut cmd = Command::new(binary);
    match host {
        "claude" if cents == 0 => {
            return Err(Error::TaskUsage("Claude requires a positive budget".into()));
        }
        "claude" => {
            let tools = match (review, web) {
                (true, _) => "Read,Grep,Glob",
                (false, false) => "Read,Grep,Glob,Edit,Write",
                (false, true) => "Read,Grep,Glob,Edit,Write,WebSearch,WebFetch",
            };
            if web {
                cmd.args(["--allowedTools", "WebSearch,WebFetch"]);
            }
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
            if let Some(model) = model {
                cmd.args(["--model", model]);
            }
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
                if web {
                    "web_search=\"live\""
                } else {
                    "web_search=\"disabled\""
                },
                "-c",
                "mcp_servers={}",
            ]);
            if let Some(model) = model {
                cmd.args(["--model", model]);
            }
            cmd.arg("-");
        }
        _ => {
            return Err(Error::TaskUsage(
                "expected agent host claude or codex".into(),
            ));
        }
    }
    Ok(cmd)
}

fn exchange(mut cmd: Command, request: &Request<'_>) -> Result<Reply, Error> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Error::task_internal(format!("could not start agent: {e}")))?;
    let result = write_beside(request.pid_path, child.id().to_string().as_bytes())
        .and_then(|()| communicate(&mut child, request));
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

fn login_required(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    [
        "authentication_error",
        "authentication failed",
        "failed to authenticate",
        "invalid authentication credentials",
        "run `codex login`",
        "not logged in",
        "not authenticated",
        "login required",
        "authentication required",
        "please run /login",
        "please sign in",
        "run codex login",
        "invalid api key",
        "incorrect api key",
        "invalid_api_key",
        "401 unauthorized",
        "status 401",
        "api error: 401",
        "token has expired",
        "token expired",
        "refresh_token_reused",
        "failed to refresh token",
        "could not be refreshed",
    ]
    .iter()
    .any(|marker| lower.contains(marker))
}

fn stderr_requires_login(mut reader: impl Read) -> std::io::Result<bool> {
    const OVERLAP: usize = 64;
    let mut buf = [0u8; 8192];
    let mut kept = 0;
    loop {
        let n = reader.read(&mut buf[kept..])?;
        if n == 0 {
            return Ok(false);
        }
        let end = kept + n;
        if login_required(&String::from_utf8_lossy(&buf[..end])) {
            std::io::copy(&mut reader, &mut std::io::sink())?;
            return Ok(true);
        }
        kept = end.min(OVERLAP);
        buf.copy_within(end - kept..end, 0);
    }
}

fn communicate(child: &mut Child, request: &Request<'_>) -> Result<Reply, Error> {
    let start = Instant::now();
    let timeout = Duration::from_secs(request.timeout);
    let mut input = child.stdin.take().expect("piped stdin");
    let output = child.stdout.take().expect("piped stdout");
    let diagnostics = child.stderr.take().expect("piped stderr");
    let prompt = request.prompt.to_owned();
    let writer = thread::Builder::new()
        .spawn(move || input.write_all(prompt.as_bytes()))
        .map_err(Error::task_internal)?;
    let reader = thread::Builder::new()
        .spawn(move || read_output(output))
        .map_err(Error::task_internal)?;
    let diagnostic = thread::Builder::new()
        .spawn(move || stderr_requires_login(diagnostics))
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
        if diagnostic.is_finished()
            && writer.is_finished()
            && let Some(status) = child.try_wait().map_err(Error::task_internal)?
        {
            let auth = diagnostic
                .join()
                .map_err(|_| Error::task_internal("agent diagnostic reader panicked"))?
                .map_err(Error::task_internal)?;
            let reply = parse_output(&bytes, request);
            if matches!(
                reply,
                Err(Error::TaskBudgetExceeded { .. } | Error::TaskAuthentication)
            ) {
                return reply;
            }
            if auth && (!status.success() || reply.is_err()) {
                return Err(Error::TaskAuthentication);
            }
            if !status.success() {
                return Err(Error::task_internal(format!("agent failed with {status}")));
            }
            writer
                .join()
                .map_err(|_| Error::task_internal("agent writer panicked"))?
                .map_err(Error::task_internal)?;
            return reply;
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
        let cents = data["total_cost_usd"]
            .as_f64()
            .filter(|v| *v >= 0.0)
            .map_or(cap, |v| (v * 100.0).ceil() as u32);
        return Err(Error::TaskBudgetExceeded { cents });
    }
    if data["api_error_status"] == 401
        || data["api_error_type"] == "authentication_error"
        || (data["is_error"] == true
            && (data["result"].as_str().is_some_and(login_required)
                || data["errors"].as_array().is_some_and(|errors| {
                    errors.iter().filter_map(Value::as_str).any(login_required)
                })))
    {
        return Err(Error::TaskAuthentication);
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
            Some("turn.failed" | "error")
                if event["error"]["status"] == 401 || login_required(&line) =>
            {
                return Err(Error::TaskAuthentication);
            }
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

    fn request(host: &str, review: bool, cents: u32) -> Request<'_> {
        Request {
            cwd: Path::new("."),
            pid_path: Path::new("child.pid"),
            binary: Path::new("agent"),
            host,
            review,
            model: None,
            web: false,
            prompt: "work",
            cents,
            timeout: 1,
        }
    }

    fn command(host: &str, review: bool, cents: u32) -> Result<Command, Error> {
        super::command(&request(host, review, cents))
    }

    fn args(cmd: &Command) -> Vec<&str> {
        cmd.get_args().map(|a| a.to_str().unwrap()).collect()
    }

    #[test]
    fn web_research_reaches_a_builder_and_never_a_reviewer() {
        for (host, cents) in [("claude", 100), ("codex", 0)] {
            for review in [false, true] {
                let cmd = super::command(&Request {
                    web: true,
                    ..request(host, review, cents)
                })
                .unwrap();
                let online = args(&cmd);
                let offline = command(host, review, cents).unwrap();
                let offline = args(&offline);
                if host == "claude" {
                    let tools = |args: &[&str]| {
                        args[args.iter().position(|a| *a == "--tools").unwrap() + 1].to_owned()
                    };
                    assert!(!tools(&offline).contains("Web"), "{host} {review}");
                    assert_eq!(
                        tools(&online).ends_with(",WebSearch,WebFetch"),
                        !review,
                        "{host} {review}"
                    );
                    assert_eq!(
                        online
                            .windows(2)
                            .any(|p| p == ["--allowedTools", "WebSearch,WebFetch"]),
                        !review,
                        "{host} {review}"
                    );
                } else {
                    assert!(offline.contains(&"web_search=\"disabled\""));
                    let search = if review { "disabled" } else { "live" };
                    assert!(
                        online.contains(&format!("web_search=\"{search}\"").as_str()),
                        "{review}"
                    );
                    assert!(online.contains(&"sandbox_workspace_write.network_access=false"));
                }
            }
        }
    }

    #[test]
    fn a_role_model_reaches_the_host_and_an_unset_one_adds_no_option() {
        for (host, cents) in [("claude", 100), ("codex", 0)] {
            let default = command(host, false, cents).unwrap();
            assert!(!default.get_args().any(|a| a == "--model"), "{host}");
            let named = super::command(&Request {
                model: Some("sonnet"),
                ..request(host, true, cents)
            })
            .unwrap();
            let args: Vec<_> = named.get_args().map(|a| a.to_str().unwrap()).collect();
            assert!(
                args.windows(2).any(|p| p == ["--model", "sonnet"]),
                "{host}"
            );
            if host == "codex" {
                assert_eq!(args.last(), Some(&"-"));
            }
        }
    }

    #[test]
    fn only_the_host_that_enforces_dollar_budgets_takes_a_positive_cap() {
        assert!(command("other", false, 500).is_err());
        assert!(command("codex", false, 500).is_err());
        assert!(command("claude", true, 0).is_err());

        for review in [false, true] {
            let claude = command("claude", review, 105).unwrap();
            let args: Vec<_> = claude.get_args().map(|a| a.to_str().unwrap()).collect();
            assert!(args.windows(2).any(|p| p == ["--max-budget-usd", "1.05"]));
            let tools = args.windows(2).find(|p| p[0] == "--tools").unwrap()[1];
            assert_eq!(tools.contains("Write"), !review);
            assert_eq!(tools.contains("Edit"), !review);
            assert!(!tools.contains("Bash") && !tools.contains("Agent"));
            let codex = command("codex", review, 0).unwrap();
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
    fn host_errors_identify_authentication_without_exposing_diagnostics() {
        for result in [
            claude_reply(br#"{"type":"result","subtype":"success","is_error":true,"api_error_status":401,"result":"private-marker"}"#, 100),
            claude_reply(br#"{"type":"result","is_error":true,"result":"Not logged in. Please run /login private-marker"}"#, 100),
            claude_reply(br#"{"type":"result","is_error":true,"errors":["Invalid API key private-marker"]}"#, 100),
            codex_reply(br#"{"type":"error","message":"unexpected status 401 Unauthorized private-marker"}"#),
            codex_reply(br#"{"type":"turn.failed","error":{"message":"refresh_token_reused private-marker"}}"#),
        ] {
            let Err(error) = result else { panic!("an authentication failure cannot yield a reply") };
            assert!(matches!(error, Error::TaskAuthentication), "{error}");
            assert!(!error.to_string().contains("private-marker"));
        }
        assert!(matches!(
            claude_reply(
                br#"{"is_error":true,"total_cost_usd":2,"result":"Invalid API key"}"#,
                100
            ),
            Err(Error::TaskBudgetExceeded { .. })
        ));
    }

    #[test]
    fn host_output_is_bounded() {
        assert!(read_output(std::io::repeat(b'x')).is_err());
        let mut noisy = vec![b'x'; 8190];
        noisy.extend_from_slice(b"401 Unauthorized");
        noisy.extend_from_slice(&[b'x'; 16384]);
        assert!(stderr_requires_login(noisy.as_slice()).unwrap());
        assert!(!stderr_requires_login("429 Too Many Requests".as_bytes()).unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn streams_a_large_prompt_and_stops_an_unresponsive_child() {
        let input = serde_json::json!({
            "type":"result", "subtype":"success", "is_error":false, "session_id":"worker-1",
            "result":format!("Not logged in {}", "x".repeat(512 * 1024)), "total_cost_usd":0.1
        })
        .to_string();
        let dir = tempfile::tempdir().unwrap();
        let pid = dir.path().join("child.pid");
        let request = Request {
            cwd: dir.path(),
            pid_path: &pid,
            binary: Path::new("/bin/cat"),
            host: "claude",
            review: false,
            model: None,
            web: false,
            prompt: &input,
            cents: 100,
            timeout: 1,
        };
        let output = exchange(Command::new(request.binary), &request).unwrap();
        assert!(
            std::fs::read_to_string(&pid)
                .unwrap()
                .parse::<u32>()
                .unwrap()
                > 0
        );
        assert_eq!(output.text.len(), 512 * 1024 + "Not logged in ".len());
        let mut failure = Command::new("/bin/ls");
        failure.arg(dir.path().join("Not logged in private-marker"));
        let err = exchange(failure, &request).err().unwrap();
        assert!(matches!(err, Error::TaskAuthentication));
        assert!(!err.to_string().contains("private-marker"));
        let mut sleeper = Command::new("/bin/sleep");
        sleeper.arg("20");
        let now = Instant::now();
        let err = exchange(sleeper, &request).err().unwrap();
        assert!(err.to_string().contains("timed out"));
        assert!(now.elapsed() < Duration::from_secs(7));
    }
}
