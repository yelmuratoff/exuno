//! `exuno task`: carry a planned agent task across context resets. Reads its
//! own options, runs the engine in `crate::task`, and prints text or the JSON
//! envelope.

use std::io::Write;
use std::path::PathBuf;

use serde_json::json;

use crate::Error;
use crate::output::help::{Help, Section};
use crate::output::style::Style;
use crate::task::{API_VERSION, Call, Output, lifecycle, transcript};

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
    let output = execute(parsed.action, &mut call)?;
    render(&output, parsed.json, out)?;
    Ok(output.code)
}

fn execute(action: Action, call: &mut Call) -> Result<Output, Error> {
    match action {
        Action::Help => unreachable!("run prints the help before it executes anything"),
        Action::Init { slug, verify } => lifecycle::init(call, &slug, &verify),
        Action::Status => lifecycle::status(call),
        Action::ContextUsage { transcript: file } => transcript::command(&file),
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
    #[test]
    fn task_is_not_a_notice_command() {
        assert!(!crate::cli::notice::wants_notice("task"));
    }
}
