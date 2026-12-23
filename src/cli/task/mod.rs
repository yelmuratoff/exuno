//! `exuno task`: carry a planned agent task across context resets. Reads its
//! own options, runs the engine in `crate::task`, and prints text or the JSON
//! envelope.

use std::io::Write;
use std::path::PathBuf;

use serde_json::json;

use crate::Error;
use crate::output::help::{Help, Section};
use crate::output::style::Style;
use crate::task::host::{self, Host};
use crate::task::{
    self, API_VERSION, Call, Output, checkpoint, hook, lifecycle, resume, transcript, verify,
};

use super::put;

mod args;

use args::Action;

pub const HELP: Help = Help {
    command: "task",
    tagline: "carry a planned agent task across context resets",
    synopsis: &[
        "task init --slug <slug> --verify <command>",
        "task supervise --bundle <dir> --host claude|codex --budget-cents <n> [--launch-agent] [limits] [models] [--web-research on|off]",
        "task run --bundle <dir>",
        "task recover",
        "task status",
        "task submit-plan",
        "task approve plan|push",
        "task publish --bundle <dir>",
        "task next",
        "task verify [--timeout <seconds>]",
        "task done <task-id>",
        "task checkpoint --task <id> --message <subject> --paths <path>...",
        "task checkpoint --task <id> --message <subject>",
        "task block --reason <text>",
        "task resume",
        "task abandon --reason <text>",
        "task resume-context",
        "task context-usage --transcript <file>",
        "task hook claude|codex",
        "task hook session-start [--source <source>]",
        "task hook pre-push",
        "task hook stop [--transcript <file>] [--session <id>] [--background-agents <n>]",
    ],
    description: &[
        "Owns state.json in a .agent-work/<bundle>/ directory. A supervised\ntask enters finalizing after execution. Only a verified, independently\nreviewed branch can then enter awaiting_push_approval.",
        "On a clean feature branch, set the host, budget and recovery with\nsupervise before submit-plan. Claude needs a positive cent allowance.\nCodex requires 0 and a subscription without a dollar cap. On macOS,\n--launch-agent enables the installed recovery service. --web-research on\nlets builders search and read the web; reviewers stay offline. After\napproval, run uses the approved settings on every start.",
        "verify runs the bundle's verify command and exits with its status.\ndone needs a passing verify on the unchanged working tree. The hook\ncommands print text for a host hook and exit 0 whatever they find.",
        "checkpoint without --paths gives a blocked supervised task's checkpoint\na new subject after the commit-msg hook refused it. resume, then run,\ncommits the reviewed changes under that subject.",
        "hook claude and hook codex read the host's hook payload on stdin and\nprint that host's response JSON, or nothing. They exit 0 whatever the\npayload holds.",
    ],
    sections: &[
        Section {
            title: "OPTIONS",
            entries: &[
                (
                    "--json",
                    "Print one JSON envelope on stdout instead of text",
                ),
                (
                    "--bundle <dir>",
                    "The bundle to act on; default: the newest active one",
                ),
                (
                    "--cwd <dir>",
                    "Where to look for the repository; default: the working directory",
                ),
                ("-h, --help", "Show this help"),
            ],
        },
        Section {
            title: "SUPERVISE LIMITS",
            entries: &[
                (
                    "--max-calls <n>",
                    "Total calls per bundle, including retries (default 500)",
                ),
                (
                    "--max-fixes <n>",
                    "Fixes per task and final review (default 15)",
                ),
                (
                    "--max-restarts <n>",
                    "Restarts per task and final review (default 5)",
                ),
                (
                    "--verify-timeout <seconds>",
                    "Time per verification (default 3600)",
                ),
                (
                    "--agent-timeout <seconds>",
                    "Time per agent call (default 1200)",
                ),
            ],
        },
        Section {
            title: "SUPERVISE MODELS",
            entries: &[
                (
                    "--builder-model <name>",
                    "Model for builders and fixers; \"default\" returns to the host's own",
                ),
                (
                    "--reviewer-model <name>",
                    "Model for the reviewer of each task; \"default\" as above",
                ),
                (
                    "--final-review-model <name>",
                    "Model for the whole-branch review; \"default\" as above",
                ),
            ],
        },
        Section {
            title: "EXIT STATUS",
            entries: &[
                ("0", "Success"),
                (
                    "1",
                    "Internal error, unreadable state.json, unsupported schema version, or a run that stopped on a limit, a repeated failure or a builder's BLOCKED",
                ),
                ("2", "Usage error"),
                ("3", "Illegal transition"),
                ("4", "Lock busy or stale state version"),
                ("5", "Proof missing"),
                ("6", "No bundle found"),
                ("124", "verify: the command outlived --timeout"),
            ],
        },
    ],
    examples: &[
        "task init --slug add-search --verify \"cargo test\"",
        "task approve plan",
        "task verify --timeout 600",
        "task checkpoint --task 1 --message \"Add search\" --paths src tests",
    ],
};

/// The largest payload a host hook reads.
pub const PAYLOAD_LIMIT: usize = 8 * 1024 * 1024;

/// What `main` supplies from the process.
pub struct Env<'a> {
    pub cwd: Option<PathBuf>,
    pub var: &'a dyn Fn(&str) -> Option<String>,
    /// Reads the hook payload from stdin, at most `PAYLOAD_LIMIT + 1` bytes.
    pub payload: &'a dyn Fn() -> std::io::Result<Vec<u8>>,
    /// The user's home directory, resolved only when asked.
    pub home: &'a dyn Fn() -> Option<String>,
}

pub fn run(
    args: &[String],
    env: &Env,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Error> {
    if let Some(host) = args::host_word(args) {
        return host_hook(host, &args[2..], env, out, err);
    }
    let parsed = args::parse(args)?;
    if parsed.action == Action::Help {
        put(out, HELP.render(style).as_bytes())?;
        return Ok(0);
    }
    let cwd = parsed
        .cwd
        .or_else(|| env.cwd.clone())
        .ok_or_else(|| Error::task_internal("the working directory cannot be read; pass --cwd"))?;
    let mut call = Call {
        cwd: &cwd,
        bundle: parsed.bundle.as_deref(),
        warn: err,
    };
    let child = (env.var)("EXUNO_TASK_CHILD").as_deref() == Some("1");
    if child
        && !matches!(
            parsed.action,
            Action::Status | Action::ResumeContext | Action::HookPrePush
        )
    {
        return Err(Error::TaskUsage(
            "a supervised child cannot control a task".into(),
        ));
    }
    let claiming = claims(&parsed.action);
    let output = match parsed.action {
        Action::ApprovePlan => task::runner::approve(&mut call, (env.home)(), (env.var)("PATH"))?,
        Action::Run {
            host,
            cents,
            launch,
        } => task::runner::run(
            &mut call,
            (env.home)(),
            (env.var)("PATH"),
            task::runner::Options {
                sessions: host_sessions(env.var),
                host,
                cents,
                launch,
            },
        )?,
        Action::Recover => task::runner::recover(
            (env.home)(),
            call.warn,
            (env.var)("XPC_SERVICE_NAME").as_deref() == Some("com.exuno.task-recovery"),
        )?,
        Action::Checkpoint {
            task,
            message,
            paths: None,
        } => task::runner::rename_checkpoint(&mut call, (env.home)(), &task, &message)?,
        action => execute(action, &mut call)?,
    };
    if claiming && let Err(error) = lifecycle::claim(&mut call, &host_sessions(env.var)) {
        task::warn(
            call.warn,
            &format!("warning: the session was not recorded on the bundle: {error}"),
        );
    }
    render(&output, parsed.json, out)?;
    Ok(output.code)
}

fn host_hook(
    host: Host,
    rest: &[String],
    env: &Env,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Error> {
    if let Some(word) = rest.first() {
        task::warn(
            err,
            &format!(
                "exuno task hook: unexpected argument: {}",
                word.escape_debug()
            ),
        );
        return Ok(0);
    }
    let bytes = match (env.payload)() {
        Ok(bytes) => bytes,
        Err(error) => {
            task::warn(
                err,
                &format!("exuno task hook: the payload could not be read: {error}"),
            );
            return Ok(0);
        }
    };
    if bytes.len() > PAYLOAD_LIMIT {
        task::warn(err, "exuno task hook: the payload is larger than 8 MiB");
        return Ok(0);
    }
    if (env.var)("EXUNO_TASK_CHILD").as_deref() == Some("1")
        && serde_json::from_slice::<serde_json::Value>(&bytes)
            .is_ok_and(|v| matches!(v["hook_event_name"].as_str(), Some("Stop" | "SessionStart")))
    {
        return Ok(0);
    }
    if let Some(response) = host::respond(host, &bytes, env.home, err) {
        put(out, format!("{response}\n").as_bytes())?;
    }
    Ok(0)
}

const SESSION_VARS: [&str; 3] = [
    "CLAUDE_CODE_SESSION_ID",
    "CODEX_SESSION_ID",
    "CODEX_THREAD_ID",
];

fn host_sessions(var: &dyn Fn(&str) -> Option<String>) -> Vec<String> {
    let mut sessions: Vec<String> = Vec::new();
    for name in SESSION_VARS {
        if let Some(id) = var(name)
            && !id.is_empty()
            && !sessions.contains(&id)
        {
            sessions.push(id);
        }
    }
    sessions
}

fn claims(action: &Action) -> bool {
    matches!(
        action,
        Action::SubmitPlan
            | Action::ApprovePlan
            | Action::Next
            | Action::Block { .. }
            | Action::Resume
            | Action::Verify { .. }
            | Action::Done { .. }
            | Action::Checkpoint { .. }
    )
}

fn execute(action: Action, call: &mut Call) -> Result<Output, Error> {
    match action {
        Action::Help => unreachable!("run prints the help before it executes anything"),
        Action::Supervise {
            limits,
            models,
            web_research,
            host,
            cents,
            launch,
        } => task::supervised::enable(
            call,
            task::supervised::Settings {
                host,
                cents,
                launch,
                limits,
                models,
                web_research,
            },
        ),
        Action::ApprovePlan | Action::Run { .. } | Action::Recover => {
            unreachable!("run handles the process environment")
        }
        Action::Init { slug, verify } => lifecycle::init(call, &slug, &verify),
        Action::Status => lifecycle::status(call),
        Action::SubmitPlan => lifecycle::submit_plan(call),
        Action::Publish => task::publication::publish(call),
        Action::ApprovePush => lifecycle::approve_push(call),
        Action::Next => lifecycle::next_task(call),
        Action::Verify { timeout } => verify::verify(call, timeout),
        Action::Done { id } => verify::done(call, &id),
        Action::Checkpoint {
            task,
            message,
            paths: Some(paths),
        } => checkpoint::checkpoint(call, &task, &message, &paths),
        Action::Checkpoint { paths: None, .. } => {
            unreachable!("run renames a checkpoint with the runner's registry")
        }
        Action::Block { reason } => lifecycle::block(call, &reason),
        Action::Resume => lifecycle::resume(call),
        Action::Abandon { reason } => lifecycle::abandon(call, &reason),
        Action::ResumeContext => resume::command(call),
        Action::ContextUsage { transcript: file } => transcript::command(&file),
        Action::HookSessionStart { source } => Ok(hook::session_start(call, source.as_deref())),
        Action::HookPrePush => Ok(hook::pre_push(call)),
        Action::HookStop {
            transcript,
            session,
            background_agents,
        } => Ok(hook::stop(
            call,
            &hook::StopRequest {
                transcript: transcript.as_deref(),
                session: session.as_deref().filter(|id| !id.is_empty()),
                background: if background_agents > 0 {
                    hook::Background::Pending
                } else {
                    hook::Background::Nothing
                },
            },
        )),
    }
}

fn render(output: &Output, json: bool, out: &mut dyn Write) -> Result<(), Error> {
    if json {
        let envelope = json!({
            "apiVersion": API_VERSION,
            "type": output.kind,
            "data": output.data,
        });
        return put(out, format!("{envelope}\n").as_bytes());
    }
    if output.text.is_empty() {
        return Ok(());
    }
    put(out, format!("{}\n", output.text).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::{Env, PAYLOAD_LIMIT, host_hook, host_sessions};
    use crate::task::host::Host;

    fn no_var(_: &str) -> Option<String> {
        None
    }

    fn no_home() -> Option<String> {
        None
    }

    #[test]
    fn a_host_hook_with_a_stray_argument_reads_nothing_and_exits_0() {
        let payload = || -> std::io::Result<Vec<u8>> { panic!("the payload was read") };
        let env = Env {
            cwd: None,
            var: &no_var,
            payload: &payload,
            home: &no_home,
        };
        for word in ["--json", "--cwd", "--help", "extra"] {
            let mut out: Vec<u8> = Vec::new();
            let mut err: Vec<u8> = Vec::new();
            let rest = [word.to_owned(), "more".to_owned()];
            let status = host_hook(Host::Claude, &rest, &env, &mut out, &mut err).unwrap();
            assert_eq!(status, 0, "{word}");
            assert!(out.is_empty(), "{word}");
            assert_eq!(
                String::from_utf8(err).unwrap(),
                format!("exuno task hook: unexpected argument: {word}\n")
            );
        }
    }

    fn let_through(payload: &dyn Fn() -> std::io::Result<Vec<u8>>) -> String {
        let env = Env {
            cwd: None,
            var: &no_var,
            payload,
            home: &no_home,
        };
        let mut out: Vec<u8> = Vec::new();
        let mut err: Vec<u8> = Vec::new();
        let status = host_hook(Host::Codex, &[], &env, &mut out, &mut err).unwrap();
        assert_eq!(status, 0);
        assert!(out.is_empty());
        String::from_utf8(err).unwrap()
    }

    #[test]
    fn a_payload_that_cannot_be_read_or_is_too_large_is_let_through() {
        let broken = || -> std::io::Result<Vec<u8>> { Err(std::io::Error::other("closed")) };
        let huge = || -> std::io::Result<Vec<u8>> { Ok(vec![b' '; PAYLOAD_LIMIT + 1]) };
        assert_eq!(
            let_through(&broken),
            "exuno task hook: the payload could not be read: closed\n"
        );
        assert_eq!(
            let_through(&huge),
            "exuno task hook: the payload is larger than 8 MiB\n"
        );
    }

    #[test]
    fn host_sessions_keeps_the_order_and_drops_empty_and_repeated_ids() {
        let var = |name: &str| match name {
            "CLAUDE_CODE_SESSION_ID" => Some("outer".to_owned()),
            "CODEX_SESSION_ID" | "CODEX_THREAD_ID" => Some("inner".to_owned()),
            _ => None,
        };
        assert_eq!(host_sessions(&var), ["outer", "inner"]);
        let empty = |_: &str| Some(String::new());
        assert!(host_sessions(&empty).is_empty());
    }

    #[test]
    fn host_sessions_reads_each_variable_on_its_own() {
        for only in [
            "CLAUDE_CODE_SESSION_ID",
            "CODEX_SESSION_ID",
            "CODEX_THREAD_ID",
        ] {
            let var = |name: &str| (name == only).then(|| format!("{only}-id"));
            assert_eq!(host_sessions(&var), [format!("{only}-id")], "{only}");
        }
    }

    #[test]
    fn the_help_lists_the_model_option_of_every_role() {
        let models = super::HELP
            .sections
            .iter()
            .find(|section| section.title == "SUPERVISE MODELS")
            .unwrap();
        for role in crate::task::state::Role::ALL {
            assert!(
                models
                    .entries
                    .iter()
                    .any(|(option, _)| option.starts_with(role.flag())),
                "{}",
                role.flag()
            );
        }
    }

    #[test]
    fn task_is_not_a_notice_command() {
        assert!(!crate::cli::notice::wants_notice("task"));
    }
}
