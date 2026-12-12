//! The `tasks:` feature of `exuno.yaml`: whether a project turns long tasks on, and the hook entries a tool's files take when it does.

use crate::config::tool::Tool;
use crate::config::yaml_subset;

/// The name of the shipped skill and command, which `exuno task resume-context` prints.
pub const NAME: &str = "long-task";

/// Whether the project config turns long tasks on; only the literal `true` does.
pub fn enabled(config: &str) -> bool {
    yaml_subset::value(config, "tasks.enabled") == "true"
}

/// Which of a tool's files takes the task hooks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wiring {
    Settings,
    Hooks,
}

impl Wiring {
    /// The target key that file belongs to.
    pub fn target(self) -> &'static str {
        match self {
            Self::Settings => "settings",
            Self::Hooks => "hooks",
        }
    }
}

/// `targets.tasks.wiring` of `tool`: `None` for a tool that takes no task
/// hooks, `Err` with the value when it names no file.
pub fn wiring(tool: &Tool) -> Result<Option<Wiring>, String> {
    if tool.flag("targets.tasks.enabled") == Some(false) {
        return Ok(None);
    }
    match tool.value("targets.tasks.wiring").as_str() {
        "" => Ok(None),
        "settings" => Ok(Some(Wiring::Settings)),
        "hooks" => Ok(Some(Wiring::Hooks)),
        other => Err(other.to_string()),
    }
}

/// The error line for a `targets.tasks.wiring` value that names no file, as
/// `wiring` returns it for the tool shown as `display`.
pub fn unknown_wiring(display: &str, value: &str) -> String {
    format!("Unknown targets.tasks.wiring for {display}: {value} (expected settings or hooks)")
}

/// The shipped `lib/templates/tasks/<slug>.json` of `tool`, or of the tool it
/// is a variant of.
pub fn fragment(tool: &Tool) -> Option<&'static str> {
    tool.base_payload("tasks")?.contents_utf8()
}

pub(crate) fn home_fragment(fragment: &str) -> String {
    fragment.replace(
        "exuno task hook ",
        r#"PATH=\"${HOME:?}/.local/bin${PATH:+:$PATH}\" exuno task hook "#,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::catalog;
    use serde_json::Value;

    fn tool(slug: &str) -> Tool {
        Tool::new(slug, None)
    }

    fn with(slug: &str, yaml: &str) -> Tool {
        Tool::new(slug, Some(yaml.to_string()))
    }

    fn doc(slug: &str) -> Value {
        serde_json::from_str(fragment(&tool(slug)).unwrap()).unwrap()
    }

    fn commands(doc: &Value, event: &str) -> Vec<String> {
        doc["hooks"][event]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|group| group["hooks"].as_array().unwrap())
            .map(|hook| {
                assert_eq!(hook["type"], "command");
                hook["command"].as_str().unwrap().to_string()
            })
            .collect()
    }

    const EVENTS: [&str; 3] = ["PreToolUse", "SessionStart", "Stop"];

    #[test]
    fn only_the_literal_true_turns_tasks_on() {
        assert!(enabled("tasks:\n  enabled: true\n"));
        for off in [
            "",
            "tasks:\n  enabled: false\n",
            "tasks:\n  enabled: yes\n",
            "tasks:\n  wiring: true\n",
            "memory:\n  enabled: true\n",
        ] {
            assert!(!enabled(off), "{off:?}");
        }
    }

    #[test]
    fn claude_takes_the_hooks_in_settings_and_codex_in_its_hooks_file() {
        assert_eq!(wiring(&tool("claude")), Ok(Some(Wiring::Settings)));
        assert_eq!(wiring(&tool("codex")), Ok(Some(Wiring::Hooks)));
        assert_eq!(wiring(&tool("cursor")), Ok(None));
        assert_eq!(Wiring::Settings.target(), "settings");
        assert_eq!(Wiring::Hooks.target(), "hooks");
    }

    #[test]
    fn a_variant_inherits_the_wiring_and_a_tool_can_opt_out_or_misname_it() {
        let hub = with("claude-hub", "base: claude\n");
        assert_eq!(wiring(&hub), Ok(Some(Wiring::Settings)));
        assert_eq!(fragment(&hub), fragment(&tool("claude")));
        assert_eq!(
            wiring(&with("claude", "targets:\n  tasks:\n    enabled: false\n")),
            Ok(None)
        );
        assert_eq!(
            wiring(&with("claude", "targets:\n  tasks:\n    wiring: plugin\n")),
            Err("plugin".to_string())
        );
    }

    #[test]
    fn every_shipped_wiring_has_its_fragment_and_no_fragment_is_orphaned() {
        for slug in catalog::base_tools() {
            let tool = tool(&slug);
            assert_eq!(
                wiring(&tool).unwrap().is_some(),
                fragment(&tool).is_some(),
                "{slug}"
            );
        }
    }

    #[test]
    fn each_fragment_calls_the_hook_with_exactly_the_host_words() {
        for slug in ["claude", "codex"] {
            let doc = doc(slug);
            let events: Vec<&str> = doc["hooks"]
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            assert_eq!(events, EVENTS, "{slug}");
            for event in EVENTS {
                assert_eq!(
                    commands(&doc, event),
                    [format!("exuno task hook {slug}")],
                    "{slug} {event}"
                );
                assert_eq!(doc["hooks"][event][0]["hooks"][0]["timeout"], 10);
            }
        }
    }

    #[test]
    fn pre_tool_use_is_kept_to_shell_tools_and_session_start_names_every_source() {
        let claude = doc("claude");
        assert_eq!(
            claude["hooks"]["PreToolUse"][0]["matcher"],
            "Bash|PowerShell"
        );
        assert_eq!(
            claude["hooks"]["SessionStart"][0]["matcher"],
            "startup|resume|clear|compact|fork"
        );
        assert!(claude["hooks"]["Stop"][0].get("matcher").is_none());
        assert_eq!(
            claude["permissions"]["ask"],
            serde_json::json!([
                "Bash(exuno task approve push*)",
                "Bash(exuno task * approve push*)",
                "Bash(exuno task approve * push*)",
                "PowerShell(exuno task approve push*)",
                "PowerShell(exuno task * approve push*)",
                "PowerShell(exuno task approve * push*)"
            ])
        );

        let codex = doc("codex");
        assert_eq!(codex["hooks"]["PreToolUse"][0]["matcher"], "Bash");
        assert_eq!(
            codex["hooks"]["SessionStart"][0]["matcher"],
            "^(startup|resume|clear|compact|fork)$"
        );
        assert!(codex["hooks"]["Stop"][0].get("matcher").is_none());
        assert!(codex.get("permissions").is_none());
    }

    const SKILL: &str = include_str!("../../lib/templates/tasks/src/skills/long-task/SKILL.md");
    const COMMAND: &str = include_str!("../../lib/templates/tasks/src/commands/long-task.md");

    #[test]
    fn the_shipped_skill_and_command_fit_what_resume_context_prints() {
        assert!(SKILL.starts_with(&format!("---\nname: {NAME}\n")));
        let push = SKILL
            .split_once("\n## 4. Push approval\n")
            .expect("section 4")
            .1;
        let first = push
            .lines()
            .find(|line| line.starts_with("1. "))
            .expect("step 1");
        assert!(first.contains("whole-branch final review"), "{first}");
        assert!(first.contains("final-review.md"), "{first}");
        assert!(!SKILL.contains("$ARGUMENTS"));
        assert!(COMMAND.contains("$ARGUMENTS"));
        assert!(COMMAND.contains(&format!("`{NAME}` skill")));
        assert!(!COMMAND.contains("disable-model-invocation"));
        for text in [SKILL, COMMAND] {
            assert!(text.contains("exuno task supervise --bundle <bundle path>"));
            assert!(text.contains("exuno task run --bundle <bundle path>"));
            assert!(text.contains("--host claude --budget-cents"));
            assert!(text.contains("--host codex --budget-cents 0"));
            assert!(text.contains("--launch-agent"));
            assert!(text.contains("exuno task approve push --bundle <bundle path>"));
            assert!(text.contains("exuno task publish --bundle <bundle path>"));
            for banned in [
                concat!("agent", "-task"),
                "~/",
                concat!("/usr", "/local"),
                concat!("/Us", "ers/"),
                "jq ",
            ] {
                assert!(!text.contains(banned), "{banned}");
            }
        }
    }
}
