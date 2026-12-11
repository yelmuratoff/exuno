//! `exuno task`: carry a planned agent task across context resets. Reads its
//! own options, runs the engine in `crate::task`, and prints text or the JSON
//! envelope.

use std::io::Write;
use std::path::PathBuf;

use serde_json::json;

use crate::Error;
use crate::output::help::{Help, Section};
use crate::output::style::Style;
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
        "task status",
        "task submit-plan",
        "task approve plan|push",
        "task next",
        "task verify [--timeout <seconds>]",
        "task done <task-id>",
        "task checkpoint --task <id> --message <subject> --paths <path>...",
        "task block --reason <text>",
        "task resume",
        "task abandon --reason <text>",
        "task resume-context",
        "task context-usage --transcript <file>",
        "task hook session-start [--source <source>]",
        "task hook pre-push",
        "task hook stop [--transcript <file>] [--session <id>] [--background-agents <n>]",
    ],
    description: &[
        "Owns state.json in a .agent-work/<bundle>/ directory and moves the\ntask's phase only through these commands: planning,\nawaiting_plan_approval, executing, awaiting_push_approval, done, with\nblocked and abandoned beside them.",
        "verify runs the bundle's verify command and exits with its status.\ndone needs a passing verify on the unchanged working tree. The hook\ncommands print text for a host hook and exit 0 whatever they find.",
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
            title: "EXIT STATUS",
            entries: &[
                ("0", "Success"),
                (
                    "1",
                    "Internal error, unreadable state.json, or unsupported schema version",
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

/// What `main` supplies from the process.
pub struct Env<'a> {
    pub cwd: Option<PathBuf>,
    pub var: &'a dyn Fn(&str) -> Option<String>,
}

pub fn run(
    args: &[String],
    env: &Env,
    style: &Style,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> Result<u8, Error> {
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
    let claiming = claims(&parsed.action);
    let output = execute(parsed.action, &mut call)?;
    if claiming && let Err(error) = lifecycle::claim(&mut call, &host_sessions(env.var)) {
        task::warn(
            call.warn,
            &format!("warning: the session was not recorded on the bundle: {error}"),
        );
    }
    render(&output, parsed.json, out)?;
    Ok(output.code)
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
        Action::Init { slug, verify } => lifecycle::init(call, &slug, &verify),
        Action::Status => lifecycle::status(call),
        Action::SubmitPlan => lifecycle::submit_plan(call),
        Action::ApprovePlan => lifecycle::approve_plan(call),
        Action::ApprovePush => lifecycle::approve_push(call),
        Action::Next => lifecycle::next_task(call),
        Action::Verify { timeout } => verify::verify(call, timeout),
        Action::Done { id } => verify::done(call, &id),
        Action::Checkpoint {
            task,
            message,
            paths,
        } => checkpoint::checkpoint(call, &task, &message, &paths),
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
                background_agents,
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
    use super::host_sessions;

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
    fn task_is_not_a_notice_command() {
        assert!(!crate::cli::notice::wants_notice("task"));
    }
}
