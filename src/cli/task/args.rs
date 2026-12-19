//! The option grammar of `exuno task`, read by hand: options may stand on
//! either side of the command words, as `--name value` or `--name=value`.

use std::path::PathBuf;

use crate::Error;
use crate::task::host::Host;
use crate::task::state::{ExecutionModels, Role};
use crate::task::supervised::LimitOverrides;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Parsed {
    pub json: bool,
    pub bundle: Option<PathBuf>,
    pub cwd: Option<PathBuf>,
    pub action: Action,
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Action {
    Help,
    Init {
        slug: String,
        verify: String,
    },
    Status,
    Supervise {
        limits: LimitOverrides,
        models: ExecutionModels,
        web_research: Option<bool>,
        host: String,
        cents: u32,
        launch: bool,
    },
    Run {
        host: Option<String>,
        cents: Option<u32>,
        launch: bool,
    },
    Recover,
    SubmitPlan,
    ApprovePlan,
    ApprovePush,
    Publish,
    Next,
    Verify {
        timeout: u64,
    },
    Done {
        id: String,
    },
    Checkpoint {
        task: String,
        message: String,
        /// `None` renames the unfinished checkpoint of a blocked supervised task.
        paths: Option<Vec<PathBuf>>,
    },
    Block {
        reason: String,
    },
    Resume,
    Abandon {
        reason: String,
    },
    ResumeContext,
    ContextUsage {
        transcript: PathBuf,
    },
    HookSessionStart {
        source: Option<String>,
    },
    HookPrePush,
    HookStop {
        transcript: Option<PathBuf>,
        session: Option<String>,
        background_agents: u32,
    },
}

enum Arity {
    Flag,
    One,
    Many,
}

fn arity(name: &str) -> Arity {
    match name {
        "--paths" => Arity::Many,
        "--bundle"
        | "--host"
        | "--budget-cents"
        | "--max-calls"
        | "--max-fixes"
        | "--max-restarts"
        | "--verify-timeout"
        | "--agent-timeout"
        | "--web-research"
        | "--cwd"
        | "--slug"
        | "--verify"
        | "--reason"
        | "--timeout"
        | "--task"
        | "--message"
        | "--transcript"
        | "--source"
        | "--session"
        | "--background-agents" => Arity::One,
        name if Role::ALL.iter().any(|role| role.flag() == name) => Arity::One,
        _ => Arity::Flag,
    }
}

type Options = Vec<(String, Vec<String>)>;

struct Tokens {
    words: Vec<String>,
    options: Options,
}

fn usage(message: impl Into<String>) -> Error {
    Error::TaskUsage(message.into())
}

impl Parsed {
    fn help() -> Self {
        Self {
            json: false,
            bundle: None,
            cwd: None,
            action: Action::Help,
        }
    }
}

/// The host of a command line whose first two words are `hook` and `claude` or `codex`.
pub(super) fn host_word(args: &[String]) -> Option<Host> {
    match args {
        [first, word, ..] if first == "hook" => Host::from_word(word),
        _ => None,
    }
}

pub(super) fn parse(args: &[String]) -> Result<Parsed, Error> {
    let Some(Tokens { words, mut options }) = split(args)? else {
        return Ok(Parsed::help());
    };
    let json = take_flag(&mut options, "--json");
    let bundle = take_one(&mut options, "--bundle").map(PathBuf::from);
    let cwd = take_one(&mut options, "--cwd").map(PathBuf::from);
    let Some((command, rest)) = words.split_first() else {
        if let Some((name, _)) = options.first() {
            return Err(usage(format!("unknown option: {name}")));
        }
        return Ok(Parsed::help());
    };
    let action = match command.as_str() {
        "publish" => {
            reject_leftovers(command, &options, rest)?;
            if bundle.is_none() {
                return Err(usage("publish requires --bundle"));
            }
            Action::Publish
        }
        "recover" => {
            reject_leftovers(command, &options, rest)?;
            Action::Recover
        }
        "supervise" | "run" => {
            let host = take_one(&mut options, "--host");
            let cents = take_one(&mut options, "--budget-cents")
                .map(|s| {
                    s.parse()
                        .map_err(|_| usage("--budget-cents requires a nonnegative integer"))
                })
                .transpose()?;
            let launch = take_flag(&mut options, "--launch-agent");
            if command == "supervise" {
                let mut limit = |name: &str| {
                    take_one(&mut options, name)
                        .map(|s| {
                            s.parse().map_err(|_| {
                                usage(format!("{name} requires a nonnegative integer"))
                            })
                        })
                        .transpose()
                };
                let limits = LimitOverrides {
                    max_calls: limit("--max-calls")?,
                    max_fixes: limit("--max-fixes")?,
                    max_restarts: limit("--max-restarts")?,
                    verify_timeout: limit("--verify-timeout")?,
                    agent_timeout: limit("--agent-timeout")?,
                };
                let mut models = ExecutionModels::default();
                for role in Role::ALL {
                    models.set(role, take_one(&mut options, role.flag()));
                }
                let web_research = match take_one(&mut options, "--web-research").as_deref() {
                    None => None,
                    Some("on") => Some(true),
                    Some("off") => Some(false),
                    Some(_) => return Err(usage("--web-research requires on or off")),
                };
                reject_leftovers(command, &options, rest)?;
                Action::Supervise {
                    limits,
                    models,
                    web_research,
                    host: host.ok_or_else(|| usage("supervise needs --host"))?,
                    cents: cents.ok_or_else(|| usage("supervise needs --budget-cents"))?,
                    launch,
                }
            } else {
                reject_leftovers(command, &options, rest)?;
                Action::Run {
                    host,
                    cents,
                    launch,
                }
            }
        }
        "init" => {
            let slug = take_one(&mut options, "--slug");
            let verify = take_one(&mut options, "--verify");
            reject_leftovers(command, &options, rest)?;
            Action::Init {
                slug: slug.ok_or_else(|| usage("init needs --slug"))?,
                verify: verify.ok_or_else(|| usage("init needs --verify"))?,
            }
        }
        "status" => {
            reject_leftovers(command, &options, rest)?;
            Action::Status
        }
        "submit-plan" => {
            reject_leftovers(command, &options, rest)?;
            Action::SubmitPlan
        }
        "approve" => {
            let action = match rest.first().map(String::as_str) {
                Some("plan") => Action::ApprovePlan,
                Some("push") => Action::ApprovePush,
                _ => return Err(usage("approve needs plan or push")),
            };
            reject_leftovers(command, &options, &rest[1..])?;
            action
        }
        "next" => {
            reject_leftovers(command, &options, rest)?;
            Action::Next
        }
        "resume" => {
            reject_leftovers(command, &options, rest)?;
            Action::Resume
        }
        "verify" => {
            let timeout = take_one(&mut options, "--timeout");
            reject_leftovers(command, &options, rest)?;
            let timeout = match timeout {
                Some(value) => value
                    .parse()
                    .map_err(|_| usage(format!("--timeout needs a whole number, got {value}")))?,
                None => crate::task::verify::DEFAULT_TIMEOUT_SECS,
            };
            Action::Verify { timeout }
        }
        "done" => {
            let Some((id, extra)) = rest.split_first() else {
                return Err(usage("done needs a task id"));
            };
            reject_leftovers(command, &options, extra)?;
            Action::Done { id: id.clone() }
        }
        "checkpoint" => {
            let task = take_one(&mut options, "--task");
            let message = take_one(&mut options, "--message");
            let paths = take_many(&mut options, "--paths");
            reject_leftovers(command, &options, rest)?;
            Action::Checkpoint {
                task: task.ok_or_else(|| usage("checkpoint needs --task"))?,
                message: message.ok_or_else(|| usage("checkpoint needs --message"))?,
                paths: paths.map(|paths| paths.into_iter().map(PathBuf::from).collect()),
            }
        }
        "block" => {
            let reason = take_one(&mut options, "--reason");
            reject_leftovers(command, &options, rest)?;
            Action::Block {
                reason: reason.ok_or_else(|| usage("block needs --reason"))?,
            }
        }
        "abandon" => {
            let reason = take_one(&mut options, "--reason");
            reject_leftovers(command, &options, rest)?;
            Action::Abandon {
                reason: reason.ok_or_else(|| usage("abandon needs --reason"))?,
            }
        }
        "resume-context" => {
            reject_leftovers(command, &options, rest)?;
            Action::ResumeContext
        }
        "context-usage" => {
            let transcript = take_one(&mut options, "--transcript");
            reject_leftovers(command, &options, rest)?;
            let transcript = transcript.ok_or_else(|| usage("context-usage needs --transcript"))?;
            Action::ContextUsage {
                transcript: PathBuf::from(transcript),
            }
        }
        "hook" => {
            let action = match rest.first().map(String::as_str) {
                Some("session-start") => Action::HookSessionStart {
                    source: take_one(&mut options, "--source"),
                },
                Some("pre-push") => Action::HookPrePush,
                Some("stop") => {
                    let transcript = take_one(&mut options, "--transcript").map(PathBuf::from);
                    let session = take_one(&mut options, "--session");
                    let background_agents = take_one(&mut options, "--background-agents");
                    Action::HookStop {
                        transcript,
                        session,
                        background_agents: match background_agents {
                            Some(value) => value.parse().map_err(|_| {
                                usage(format!(
                                    "--background-agents needs a whole number, got {value}"
                                ))
                            })?,
                            None => 0,
                        },
                    }
                }
                Some(word @ ("claude" | "codex")) => {
                    return Err(usage(format!(
                        "write the host hook as \"exuno task hook {word}\", with no option before the host word"
                    )));
                }
                _ => {
                    return Err(usage(
                        "hook needs claude, codex, session-start, pre-push or stop",
                    ));
                }
            };
            reject_leftovers(&format!("hook {}", rest[0]), &options, &rest[1..])?;
            action
        }
        other => return Err(usage(format!("unknown command: {other}"))),
    };
    Ok(Parsed {
        json,
        bundle,
        cwd,
        action,
    })
}

/// Command words and options in order of appearance; `None` when help was asked for.
fn split(args: &[String]) -> Result<Option<Tokens>, Error> {
    let mut words = Vec::new();
    let mut options: Options = Vec::new();
    let mut tokens = args.iter().peekable();
    while let Some(token) = tokens.next() {
        if !token.starts_with('-') || token == "-" {
            words.push(token.clone());
            continue;
        }
        let (name, inline) = match token.split_once('=') {
            Some((name, value))
                if token.starts_with("--") && !matches!(arity(name), Arity::Flag) =>
            {
                (name, Some(value))
            }
            _ => (token.as_str(), None),
        };
        match arity(name) {
            Arity::Flag => {
                if matches!(name, "-h" | "--help") {
                    return Ok(None);
                }
                options.push((name.to_string(), Vec::new()));
            }
            Arity::One => {
                let value = match inline {
                    Some(value) => value,
                    None => tokens
                        .next()
                        .map(String::as_str)
                        .ok_or_else(|| usage(format!("{name} needs a value")))?,
                };
                if options.iter().any(|(seen, _)| seen == name) {
                    return Err(usage(format!("{name} given more than once")));
                }
                options.push((name.to_string(), vec![value.to_string()]));
            }
            Arity::Many => {
                let mut values: Vec<String> = inline.map(str::to_string).into_iter().collect();
                if inline.is_none() {
                    while let Some(value) = tokens.next_if(|next| !next.starts_with('-')) {
                        values.push(value.clone());
                    }
                }
                if values.is_empty() {
                    return Err(usage(format!("{name} needs a value")));
                }
                match options.iter_mut().find(|(seen, _)| seen == name) {
                    Some((_, joined)) => joined.extend(values),
                    None => options.push((name.to_string(), values)),
                }
            }
        }
    }
    Ok(Some(Tokens { words, options }))
}

fn take_flag(options: &mut Options, name: &str) -> bool {
    let before = options.len();
    options.retain(|(seen, _)| seen != name);
    options.len() != before
}

fn take_one(options: &mut Options, name: &str) -> Option<String> {
    let at = options.iter().position(|(seen, _)| seen == name)?;
    options.remove(at).1.pop()
}

fn take_many(options: &mut Options, name: &str) -> Option<Vec<String>> {
    let at = options.iter().position(|(seen, _)| seen == name)?;
    Some(options.remove(at).1)
}

fn reject_leftovers(command: &str, options: &Options, words: &[String]) -> Result<(), Error> {
    if let Some((name, _)) = options.first() {
        return Err(usage(format!("unknown option for {command}: {name}")));
    }
    if let Some(word) = words.first() {
        return Err(usage(format!("unexpected argument: {word}")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| arg.to_string()).collect()
    }

    fn refused(args: &[&str]) -> String {
        match parse(&words(args)) {
            Err(Error::TaskUsage(message)) => message,
            other => panic!("{args:?} gave {other:?}"),
        }
    }

    #[test]
    fn no_command_and_a_help_flag_ask_for_help() {
        for args in [
            &[][..],
            &["--help"],
            &["-h"],
            &["--json"],
            &["context-usage", "--help"],
        ] {
            assert_eq!(
                parse(&words(args)).unwrap().action,
                Action::Help,
                "{args:?}"
            );
        }
    }

    #[test]
    fn global_options_are_read_on_either_side_of_the_command() {
        let parsed = parse(&words(&[
            "--json",
            "--cwd",
            "/r",
            "context-usage",
            "--transcript",
            "t",
            "--bundle",
            "/b",
        ]))
        .unwrap();
        assert!(parsed.json);
        assert_eq!(parsed.cwd, Some(PathBuf::from("/r")));
        assert_eq!(parsed.bundle, Some(PathBuf::from("/b")));
        assert_eq!(
            parsed.action,
            Action::ContextUsage {
                transcript: PathBuf::from("t")
            }
        );
    }

    #[test]
    fn a_value_is_read_after_a_space_or_an_equals_sign() {
        let parsed = parse(&words(&["context-usage", "--transcript=a=b"])).unwrap();
        assert_eq!(
            parsed.action,
            Action::ContextUsage {
                transcript: PathBuf::from("a=b")
            }
        );
    }

    #[test]
    fn a_value_that_looks_like_an_option_is_still_the_value() {
        let parsed = parse(&words(&["context-usage", "--transcript", "--help"])).unwrap();
        assert_eq!(
            parsed.action,
            Action::ContextUsage {
                transcript: PathBuf::from("--help")
            }
        );
    }

    #[test]
    fn init_needs_both_options() {
        assert_eq!(refused(&["init", "--slug", "a"]), "init needs --verify");
        assert_eq!(refused(&["init", "--verify", "x"]), "init needs --slug");
        let parsed = parse(&words(&[
            "init", "--slug", "a", "--verify", "exit 0", "--cwd", "/r",
        ]))
        .unwrap();
        assert_eq!(
            parsed.action,
            Action::Init {
                slug: "a".to_owned(),
                verify: "exit 0".to_owned()
            }
        );
        assert_eq!(parsed.cwd, Some(PathBuf::from("/r")));
    }

    #[test]
    fn a_command_without_options_refuses_one() {
        assert_eq!(
            refused(&["status", "--reason", "x"]),
            "unknown option for status: --reason"
        );
        assert_eq!(refused(&["status", "extra"]), "unexpected argument: extra");
    }

    #[test]
    fn approve_and_hook_need_their_second_word() {
        assert_eq!(refused(&["approve"]), "approve needs plan or push");
        assert_eq!(refused(&["approve", "later"]), "approve needs plan or push");
        assert_eq!(
            parse(&words(&["approve", "push"])).unwrap().action,
            Action::ApprovePush
        );
        assert_eq!(
            parse(&words(&["approve", "plan"])).unwrap().action,
            Action::ApprovePlan
        );
        let hook = "hook needs claude, codex, session-start, pre-push or stop";
        assert_eq!(refused(&["hook"]), hook);
        assert_eq!(refused(&["hook", "later"]), hook);
    }

    #[test]
    fn a_host_hook_is_named_by_the_first_two_words_only() {
        assert_eq!(host_word(&words(&["hook", "claude"])), Some(Host::Claude));
        assert_eq!(
            host_word(&words(&["hook", "codex", "--nope"])),
            Some(Host::Codex)
        );
        for args in [
            &[][..],
            &["hook"],
            &["hook", "stop"],
            &["hook", "Claude"],
            &["--json", "hook", "claude"],
            &["hook", "--json", "claude"],
            &["status"],
        ] {
            assert_eq!(host_word(&words(args)), None, "{args:?}");
        }
        assert_eq!(
            refused(&["--json", "hook", "claude"]),
            "write the host hook as \"exuno task hook claude\", with no option before the host word"
        );
        assert_eq!(
            refused(&["hook", "--json", "claude"]),
            "write the host hook as \"exuno task hook claude\", with no option before the host word"
        );
    }

    #[test]
    fn hook_stop_reads_its_three_options() {
        let parsed = parse(&words(&[
            "hook",
            "stop",
            "--session",
            "s",
            "--transcript",
            "t",
            "--background-agents",
            "2",
            "--cwd",
            "/r",
        ]))
        .unwrap();
        assert_eq!(
            parsed.action,
            Action::HookStop {
                transcript: Some(PathBuf::from("t")),
                session: Some("s".to_owned()),
                background_agents: 2,
            }
        );
        assert_eq!(parsed.cwd, Some(PathBuf::from("/r")));
        assert_eq!(
            parse(&words(&["hook", "stop"])).unwrap().action,
            Action::HookStop {
                transcript: None,
                session: None,
                background_agents: 0,
            }
        );
        assert_eq!(
            refused(&["hook", "stop", "--background-agents", "many"]),
            "--background-agents needs a whole number, got many"
        );
    }

    #[test]
    fn hook_session_start_reads_its_source() {
        assert_eq!(
            parse(&words(&["hook", "session-start", "--source", "compact"]))
                .unwrap()
                .action,
            Action::HookSessionStart {
                source: Some("compact".to_owned())
            }
        );
        assert_eq!(
            parse(&words(&["hook", "pre-push"])).unwrap().action,
            Action::HookPrePush
        );
        assert_eq!(
            refused(&["hook", "pre-push", "--source", "x"]),
            "unknown option for hook pre-push: --source"
        );
    }

    #[test]
    fn supervise_reads_a_model_for_each_role() {
        let parsed = parse(&words(&[
            "supervise",
            "--host",
            "claude",
            "--budget-cents",
            "500",
            "--builder-model",
            "sonnet",
            "--final-review-model=opus",
        ]))
        .unwrap();
        assert_eq!(
            parsed.action,
            Action::Supervise {
                limits: LimitOverrides::default(),
                models: ExecutionModels {
                    builder: Some("sonnet".to_owned()),
                    reviewer: None,
                    final_review: Some("opus".to_owned()),
                },
                web_research: None,
                host: "claude".to_owned(),
                cents: 500,
                launch: false,
            }
        );
        assert_eq!(
            refused(&["run", "--builder-model", "sonnet"]),
            "unknown option for run: --builder-model"
        );
    }

    #[test]
    fn supervise_reads_web_research_as_on_or_off() {
        let research = |value: &str| match parse(&words(&[
            "supervise",
            "--host",
            "codex",
            "--budget-cents",
            "0",
            "--web-research",
            value,
        ]))
        .unwrap()
        .action
        {
            Action::Supervise { web_research, .. } => web_research,
            other => panic!("{other:?}"),
        };
        assert_eq!(research("on"), Some(true));
        assert_eq!(research("off"), Some(false));
        assert_eq!(
            refused(&[
                "supervise",
                "--host",
                "codex",
                "--budget-cents",
                "0",
                "--web-research",
                "yes"
            ]),
            "--web-research requires on or off"
        );
        assert_eq!(
            refused(&["run", "--web-research", "on"]),
            "unknown option for run: --web-research"
        );
    }

    #[test]
    fn block_and_abandon_need_a_reason() {
        assert_eq!(refused(&["block"]), "block needs --reason");
        assert_eq!(refused(&["abandon"]), "abandon needs --reason");
        assert_eq!(
            parse(&words(&["block", "--reason", ""])).unwrap().action,
            Action::Block {
                reason: String::new()
            }
        );
    }

    #[test]
    fn verify_reads_its_timeout() {
        assert_eq!(
            parse(&words(&["verify"])).unwrap().action,
            Action::Verify { timeout: 3600 }
        );
        assert_eq!(
            parse(&words(&["verify", "--timeout", "30"]))
                .unwrap()
                .action,
            Action::Verify { timeout: 30 }
        );
        assert_eq!(
            refused(&["verify", "--timeout", "soon"]),
            "--timeout needs a whole number, got soon"
        );
    }

    #[test]
    fn done_takes_exactly_one_id() {
        assert_eq!(refused(&["done"]), "done needs a task id");
        assert_eq!(refused(&["done", "1", "2"]), "unexpected argument: 2");
        let parsed = parse(&words(&["done", "2.1", "--json"])).unwrap();
        assert_eq!(
            parsed.action,
            Action::Done {
                id: "2.1".to_owned()
            }
        );
        assert!(parsed.json);
    }

    #[test]
    fn paths_takes_every_token_up_to_the_next_option() {
        let parsed = parse(&words(&[
            "checkpoint",
            "--task",
            "1",
            "--message",
            "m",
            "--paths",
            "a",
            "b/c",
            "--json",
        ]))
        .unwrap();
        assert_eq!(
            parsed.action,
            Action::Checkpoint {
                task: "1".to_owned(),
                message: "m".to_owned(),
                paths: Some(vec![PathBuf::from("a"), PathBuf::from("b/c")]),
            }
        );
        assert!(parsed.json);
    }

    #[test]
    fn paths_given_twice_join_and_an_equals_sign_gives_one() {
        let parsed = parse(&words(&[
            "checkpoint",
            "--task",
            "1",
            "--message",
            "m",
            "--paths",
            "a",
            "--paths=b",
        ]))
        .unwrap();
        assert_eq!(
            parsed.action,
            Action::Checkpoint {
                task: "1".to_owned(),
                message: "m".to_owned(),
                paths: Some(vec![PathBuf::from("a"), PathBuf::from("b")]),
            }
        );
    }

    #[test]
    fn checkpoint_needs_a_task_and_a_message_and_paths_only_with_a_value() {
        assert_eq!(
            parse(&words(&["checkpoint", "--task", "1", "--message", "m"]))
                .unwrap()
                .action,
            Action::Checkpoint {
                task: "1".to_owned(),
                message: "m".to_owned(),
                paths: None,
            }
        );
        assert_eq!(
            refused(&[
                "checkpoint",
                "--task",
                "1",
                "--message",
                "m",
                "--paths",
                "--json"
            ]),
            "--paths needs a value"
        );
        assert_eq!(
            refused(&["checkpoint", "--message", "m", "--paths", "a"]),
            "checkpoint needs --task"
        );
        assert_eq!(
            refused(&["checkpoint", "--task", "1", "--paths", "a"]),
            "checkpoint needs --message"
        );
    }

    #[test]
    fn usage_errors_name_the_problem() {
        assert_eq!(refused(&["bogus"]), "unknown command: bogus");
        assert_eq!(refused(&["--nope"]), "unknown option: --nope");
        assert_eq!(
            refused(&["context-usage"]),
            "context-usage needs --transcript"
        );
        assert_eq!(
            refused(&["context-usage", "--nope"]),
            "unknown option for context-usage: --nope"
        );
        assert_eq!(
            refused(&["context-usage", "--transcript"]),
            "--transcript needs a value"
        );
        assert_eq!(
            refused(&["context-usage", "--transcript", "a", "--transcript", "b"]),
            "--transcript given more than once"
        );
        assert_eq!(
            refused(&["context-usage", "--transcript", "a", "extra"]),
            "unexpected argument: extra"
        );
    }
}
