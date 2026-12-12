//! A host's hook payload, read from stdin, and the response JSON that host expects.

use std::io::Write;
use std::path::Path;

use serde_json::{Map, Value, json};

use crate::error::Error;
use crate::task::bundle::repo_root;
use crate::task::hook::{self, StopRequest};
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

fn background_agents(host: Host, payload: &Map<String, Value>) -> u32 {
    if host == Host::Codex {
        return 0;
    }
    let Some(tasks) = payload.get("background_tasks").and_then(Value::as_array) else {
        return 0;
    };
    let agents = tasks
        .iter()
        .filter(|task| {
            task.get("type")
                .and_then(Value::as_str)
                .is_some_and(|kind| AGENT_TYPES.contains(&kind))
        })
        .count();
    u32::try_from(agents).unwrap_or(u32::MAX)
}

fn pre_tool_use(
    host: Host,
    payload: &Map<String, Value>,
    cwd: &str,
    home: &dyn Fn() -> Option<String>,
    warn: &mut dyn Write,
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
    let decision = match host {
        Host::Claude => "ask",
        Host::Codex => "deny",
    };
    for directory in &directories {
        let mut call = Call {
            cwd: Path::new(directory),
            bundle: None,
            warn: &mut *warn,
        };
        let text = hook::pre_push(&mut call).text;
        if !text.is_empty() {
            return Some(json!({
                "hookSpecificOutput": {
                    "hookEventName": "PreToolUse",
                    "permissionDecision": decision,
                    "permissionDecisionReason": text,
                }
            }));
        }
    }
    None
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
        return pre_tool_use(host, &payload, cwd, home, warn);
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
                background_agents: background_agents(host, &payload),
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
