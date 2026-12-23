//! A host's hook payload, read from stdin, and the response JSON that host expects.

use std::io::Write;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::error::Error;
use crate::task::bundle::repo_root;
use crate::task::hook::{self, Background, StopRequest};
use crate::task::{Call, push};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Host {
    Claude,
    Codex,
}

impl Host {
    /// `claude` or `codex`, as written after `exuno task hook`.
    pub fn from_word(word: &str) -> Option<Self> {
        match word {
            "claude" => Some(Self::Claude),
            "codex" => Some(Self::Codex),
            _ => None,
        }
    }
}

enum Event<'a> {
    SessionStart { source: &'a str },
    Stop,
}

const AGENT_TYPES: [&str; 3] = ["subagent", "workflow", "teammate"];
const COMMAND_TYPES: [&str; 2] = ["shell", "monitor"];

fn refuse(to: &mut dyn Write, line: &str) -> Option<Value> {
    crate::task::warn(to, &format!("exuno task hook: {line}"));
    None
}

fn text_field<'a>(payload: &'a Map<String, Value>, name: &str) -> Option<&'a str> {
    payload
        .get(name)
        .and_then(Value::as_str)
        .filter(|text| !text.is_empty())
}

/// Whether `words`, the arguments of `exuno`, start `task verify` or `task run`,
/// which both have a time limit.
fn is_bounded_task<'a>(mut words: impl Iterator<Item = &'a str>) -> bool {
    if words.next() != Some("task") {
        return false;
    }
    while let Some(word) = words.next() {
        match word {
            "verify" | "run" => return true,
            "--bundle" => {
                words.next();
            }
            _ if word.starts_with("--bundle=") => {}
            _ => return false,
        }
    }
    false
}

/// Claude Code cuts a `command` in `background_tasks` to this many characters.
const COMMAND_CHARS: usize = 1000;

/// Whether `command` runs `exuno task verify` or `exuno task run` and nothing
/// that could keep the shell alive after it.
fn ends_with_the_task(command: &str) -> bool {
    if command.encode_utf16().count() >= COMMAND_CHARS
        || ["$(", "`", "<(", ">("]
            .iter()
            .any(|mark| command.contains(mark))
    {
        return false;
    }
    let command = command.replace("2>&1", "");
    let mut found = false;
    for part in command.split(['&', '|', ';', '\n']) {
        let mut words = part
            .split_whitespace()
            .map(|word| word.trim_matches(['"', '\'']));
        let Some(program) = words.next() else {
            continue;
        };
        match program.rsplit(['/', '\\']).next() {
            Some("exuno" | "exuno.exe") if is_bounded_task(&mut words) => found = true,
            Some("cd" | "echo" | "tee") => {}
            Some("tail")
                if !words.any(|word| word.starts_with('-') && word.contains(['f', 'F'])) => {}
            _ => return false,
        }
    }
    found
}

fn background(host: Host, payload: &Map<String, Value>) -> Background {
    if host == Host::Codex {
        return Background::Nothing;
    }
    let Some(tasks) = payload.get("background_tasks").and_then(Value::as_array) else {
        return Background::Nothing;
    };
    let field = |task: &Value, name: &str| task.get(name)?.as_str().map(str::to_owned);
    tasks
        .iter()
        .map(|task| match field(task, "type") {
            Some(kind) if AGENT_TYPES.contains(&kind.as_str()) => Background::Pending,
            Some(kind) if COMMAND_TYPES.contains(&kind.as_str()) => match field(task, "command") {
                Some(command) if ends_with_the_task(&command) => Background::Pending,
                _ => Background::Command,
            },
            _ => Background::Nothing,
        })
        .max()
        .unwrap_or(Background::Nothing)
}

fn pre_tool_use(
    host: Host,
    payload: &Map<String, Value>,
    cwd: &str,
    home: &dyn Fn() -> Option<String>,
) -> Option<Value> {
    let command = payload.get("tool_input")?.get("command")?.as_str()?;
    let pushes = push::pushes(command);
    if pushes.is_empty() {
        return None;
    }
    let mut directories: Vec<String> = Vec::new();
    for directory in pushes
        .iter()
        .filter_map(|found| push::directory(cwd, found, home))
        .chain([cwd.to_owned()])
    {
        if !directories.contains(&directory) {
            directories.push(directory);
        }
    }
    let mut result = None;
    for directory in &directories {
        let (text, deny) = hook::pre_push_decision(Path::new(directory));
        if !text.is_empty() {
            let decision = if deny || host == Host::Codex {
                "deny"
            } else {
                "ask"
            };
            result = Some(json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": decision,
                    "permissionDecisionReason": text,
                }
            }));
            if decision == "deny" {
                break;
            }
        }
    }
    result
}

/// The response for one hook payload, or `None` when the host should carry on.
///
/// Never fails: a payload it cannot use puts one `exuno task hook: ...` line on
/// `warn` and gives `None`. `home` is asked only when a `git push` in a
/// `PreToolUse` command names a `-C` directory that is `~` or starts with `~/`.
pub fn respond(
    host: Host,
    payload: &[u8],
    home: &dyn Fn() -> Option<String>,
    warn: &mut dyn Write,
) -> Option<Value> {
    let Ok(Value::Object(payload)) = serde_json::from_slice::<Value>(payload) else {
        return refuse(warn, "the payload is not a JSON object");
    };
    let Some(name) = text_field(&payload, "hook_event_name") else {
        return refuse(warn, "the payload has no hook_event_name");
    };
    if !matches!(name, "SessionStart" | "Stop" | "PreToolUse") {
        return refuse(
            warn,
            &format!("no answer for the event {}", name.escape_debug()),
        );
    }
    let Some(cwd) = text_field(&payload, "cwd") else {
        return refuse(warn, "the payload has no cwd");
    };
    if name == "PreToolUse" {
        return pre_tool_use(host, &payload, cwd, home);
    }
    let event = match (name, payload.get("source").and_then(Value::as_str)) {
        ("Stop", _) => Event::Stop,
        (_, Some(source)) => Event::SessionStart { source },
        (_, None) => return refuse(warn, "the SessionStart payload has no source"),
    };
    let cwd = Path::new(cwd);
    if let Err(Error::TaskNoBundle(_)) = repo_root(cwd) {
        return None;
    }
    let mut call = Call {
        cwd,
        bundle: None,
        warn,
    };
    match event {
        Event::SessionStart { source } => {
            let text = hook::session_start_for(
                &mut call,
                Some(source),
                text_field(&payload, "session_id"),
            )
            .text;
            (!text.is_empty()).then(|| {
                json!({
                    "hookSpecificOutput": {
                        "hookEventName": "SessionStart",
                        "additionalContext": text,
                    }
                })
            })
        }
        Event::Stop => {
            let request = StopRequest {
                transcript: text_field(&payload, "transcript_path").map(Path::new),
                session: text_field(&payload, "session_id"),
                background: background(host, &payload),
            };
            let text = hook::stop(&mut call, &request).text;
            (!text.is_empty()).then(|| json!({ "decision": "block", "reason": text }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_home() -> Option<String> {
        None
    }

    fn refused(payload: &[u8]) -> String {
        let mut warn = Vec::new();
        assert_eq!(respond(Host::Claude, payload, &no_home, &mut warn), None);
        String::from_utf8(warn).unwrap()
    }

    #[test]
    fn a_host_is_named_in_lower_case_only() {
        assert_eq!(Host::from_word("claude"), Some(Host::Claude));
        assert_eq!(Host::from_word("codex"), Some(Host::Codex));
        for word in ["Claude", "CODEX", "claude ", "", "stop"] {
            assert_eq!(Host::from_word(word), None, "{word:?}");
        }
    }

    #[test]
    fn respond_names_what_is_wrong_with_a_payload_and_answers_nothing() {
        let cases: &[(&str, &str)] = &[
            ("", "the payload is not a JSON object"),
            ("not json", "the payload is not a JSON object"),
            ("[]", "the payload is not a JSON object"),
            ("\"text\"", "the payload is not a JSON object"),
            ("\u{feff}{}", "the payload is not a JSON object"),
            ("{}", "the payload has no hook_event_name"),
            (
                r#"{"hook_event_name":7,"cwd":"/w"}"#,
                "the payload has no hook_event_name",
            ),
            (
                r#"{"hook_event_name":"","cwd":"/w"}"#,
                "the payload has no hook_event_name",
            ),
            (
                r#"{"hook_event_name":"PostToolUse","cwd":"/w"}"#,
                "no answer for the event PostToolUse",
            ),
            (
                r#"{"hook_event_name":"PostToolUse"}"#,
                "no answer for the event PostToolUse",
            ),
            (
                r#"{"hook_event_name":"Pre\nTool","cwd":"/w"}"#,
                "no answer for the event Pre\\nTool",
            ),
            (
                r#"{"hook_event_name":"SessionStart","source":"startup"}"#,
                "the payload has no cwd",
            ),
            (
                r#"{"hook_event_name":"Stop","cwd":""}"#,
                "the payload has no cwd",
            ),
            (
                r#"{"hook_event_name":"Stop","cwd":null}"#,
                "the payload has no cwd",
            ),
            (
                r#"{"hook_event_name":"SessionStart","cwd":"/w"}"#,
                "the SessionStart payload has no source",
            ),
            (
                r#"{"hook_event_name":"SessionStart","cwd":"/w","source":7}"#,
                "the SessionStart payload has no source",
            ),
        ];
        for (payload, line) in cases {
            assert_eq!(
                refused(payload.as_bytes()),
                format!("exuno task hook: {line}\n"),
                "{payload}"
            );
        }
        assert_eq!(
            refused(&[0xff, 0xfe]),
            "exuno task hook: the payload is not a JSON object\n"
        );
    }

    #[test]
    fn a_pre_tool_use_payload_without_a_push_answers_nothing_and_says_nothing() {
        for payload in [
            r#"{"hook_event_name":"PreToolUse","cwd":"/w"}"#,
            r#"{"hook_event_name":"PreToolUse","cwd":"/w","tool_input":null}"#,
            r#"{"hook_event_name":"PreToolUse","cwd":"/w","tool_input":{"command":7}}"#,
            r#"{"hook_event_name":"PreToolUse","cwd":"/w","tool_input":{"command":"git status"}}"#,
            r#"{"hook_event_name":"PreToolUse","cwd":"/w","tool_input":{"file_path":"a","content":"git push"}}"#,
        ] {
            assert_eq!(refused(payload.as_bytes()), "", "{payload}");
        }
        assert_eq!(
            refused(br#"{"hook_event_name":"PreToolUse","tool_input":{"command":"git push"}}"#),
            "exuno task hook: the payload has no cwd\n"
        );
    }
}
