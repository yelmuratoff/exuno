//! What a host hook asks `exuno task`: text for session start, a pre-push
//! check, and the decision to hold or release a stopping session.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::json;

use crate::error::Error;
use crate::paths::DiskText;
use crate::task::bundle::{Bundle, repo_root};
use crate::task::lifecycle::{journal, load_guarded};
use crate::task::resume::{next_command, resume_context};
use crate::task::state::{Phase, State, StopHold, Task, TaskStatus};
use crate::task::{Call, Output, clock, transcript, warn};

const COMPACT_LEAD: &str = "If this session was working on the task below, continue it from this state; otherwise ignore this block.";
const MAX_STALLED_BLOCKS: u32 = 3;

fn session_start_text(
    call: &mut Call,
    source: &str,
    session: Option<&str>,
) -> Result<String, Error> {
    if !matches!(source, "compact" | "startup" | "resume" | "clear" | "fork") {
        return Ok(String::new());
    }
    let active = Bundle::active(call.cwd, call.warn)?;
    let selected = match session {
        Some(id) => {
            let mut selected = None;
            for bundle in &active {
                if bundle.load()?.sessions.iter().any(|owner| owner == id) {
                    if selected.is_some() {
                        return Ok(String::new());
                    }
                    selected = Some(bundle);
                }
            }
            selected.or_else(|| (active.len() == 1).then(|| &active[0]))
        }
        None => (active.len() == 1).then(|| &active[0]),
    };
    let Some(bundle) = selected else {
        return Ok(String::new());
    };
    let state = load_guarded(bundle)?.into_state();
    let owned = session.is_some_and(|id| state.sessions.iter().any(|owner| owner == id));
    if source == "compact" && session.is_some() && !owned && !state.sessions.is_empty() {
        return Ok(String::new());
    }
    if source == "compact" || owned {
        return Ok(format!(
            "{COMPACT_LEAD}\n{}",
            resume_context(&state, bundle)
        ));
    }
    Ok(format!(
        "Active task {}: phase {}, task {}. Run \"exuno task resume-context\" to continue it.",
        state.slug,
        state.phase.as_str(),
        state.current_task.as_deref().unwrap_or("none")
    ))
}

pub(super) fn pre_push_decision(cwd: &Path) -> (String, bool) {
    let Ok(root) = repo_root(cwd) else {
        return (String::new(), false);
    };
    let entries = match fs::read_dir(root.join(".agent-work")) {
        Ok(entries) => entries,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (String::new(), false),
        Err(err) => return (unreadable(&err), true),
    };
    let mut gated: Option<(PushGate, Bundle)> = None;
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(err) => return (unreadable(&err), true),
        };
        let bundle = Bundle::at(entry.path());
        if !bundle.dir().join("state.json").is_file() {
            continue;
        }
        let state = match bundle.load() {
            Ok(state) => state,
            Err(err) => return (unreadable(&err), true),
        };
        let gate = PushGate::of(&state);
        if state.supervised()
            && let Some(gate) = gate
        {
            let dir = bundle.dir().disk_text();
            let text = match gate {
                PushGate::Awaiting | PushGate::BlockedAwaiting => format!(
                    "Direct push is disabled for supervised work. Check exuno task resume-context --bundle \"{dir}\" and use exuno task publish after approval."
                ),
                _ => gate.reason(&dir),
            };
            return (text, true);
        }
        if let Some(gate) = gate
            && gated.as_ref().is_none_or(|(held, _)| gate > *held)
        {
            gated = Some((gate, bundle));
        }
    }
    let text = gated
        .map(|(gate, bundle)| gate.reason(&bundle.dir().disk_text()))
        .unwrap_or_default();
    (text, false)
}

/// Why a bundle holds back a push, from the least to the most pressing.
/// A blocked bundle keeps the gate of the phase `resume` returns it to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum PushGate {
    BlockedAwaiting,
    Awaiting,
    BlockedReplanning,
    Replanning,
    BlockedExecuting,
    Executing,
    BlockedFinalizing,
    Finalizing,
}

impl PushGate {
    fn of(state: &State) -> Option<Self> {
        let approved_before = state.plan_hash.is_some();
        match (state.phase, state.blocked_from) {
            (Phase::Executing, _) => Some(Self::Executing),
            (Phase::Finalizing, _) => Some(Self::Finalizing),
            (Phase::Blocked, Some(Phase::Finalizing)) => Some(Self::BlockedFinalizing),
            (Phase::AwaitingPlanApproval, _) if approved_before => Some(Self::Replanning),
            (Phase::AwaitingPushApproval, _) => Some(Self::Awaiting),
            (Phase::Blocked, Some(Phase::Executing)) => Some(Self::BlockedExecuting),
            (Phase::Blocked, Some(Phase::AwaitingPlanApproval)) if approved_before => {
                Some(Self::BlockedReplanning)
            }
            (Phase::Blocked, Some(Phase::AwaitingPushApproval)) => Some(Self::BlockedAwaiting),
            _ => None,
        }
    }

    fn reason(self, dir: &str) -> String {
        match self {
            Self::Executing => "A task bundle is executing; pushing needs the user's approval.".to_owned(),
            Self::Finalizing => "A task bundle is finalizing. Finish the branch review before requesting push approval.".to_owned(),
            Self::BlockedFinalizing => "A task bundle is blocked during finalization. Resolve the blocker and finish review before requesting push approval.".to_owned(),
            Self::Replanning => "A task bundle waits for its changed plan to be approved; pushing needs the user's approval.".to_owned(),
            Self::BlockedReplanning => "A task bundle is blocked while its changed plan waits for approval; pushing needs the user's approval.".to_owned(),
            Self::BlockedExecuting => "A task bundle is blocked while executing; pushing needs the user's approval.".to_owned(),
            Self::Awaiting => format!("Task bundle {dir} is awaiting_push_approval; pushing needs the user's approval. After the user approves, run \"exuno task approve push --bundle {dir}\" and push again."),
            Self::BlockedAwaiting => format!("Task bundle {dir} is blocked while awaiting_push_approval; pushing needs the user's approval. After the user approves, run \"exuno task resume --bundle {dir}\", then \"exuno task approve push --bundle {dir}\", and push again."),
        }
    }
}

fn unreadable(err: &dyn std::fmt::Display) -> String {
    format!("exuno task could not read the task state ({err}); pushing needs the user's approval.")
}

/// What the stopping session left running, from the least to the most reason to
/// let it stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Background {
    Nothing,
    /// A command that may never exit, such as a development server.
    Command,
    /// Work that ends by itself and then wakes the session.
    Pending,
}

impl Background {
    fn max_blocks(self) -> u32 {
        match self {
            Self::Nothing => MAX_STALLED_BLOCKS,
            Self::Command => 1,
            Self::Pending => 0,
        }
    }
}

/// What the host says about the session that is stopping.
pub struct StopRequest<'a> {
    pub transcript: Option<&'a Path>,
    pub session: Option<&'a str>,
    pub background: Background,
}

struct Nudge {
    task: String,
    tokens: u64,
}

fn stop_bundle(call: &mut Call, session: Option<&str>) -> Result<Option<(Bundle, bool)>, Error> {
    let active = Bundle::active(call.cwd, call.warn)?;
    if let Some(session) = session {
        for bundle in &active {
            if bundle.load()?.sessions.iter().any(|id| id == session) {
                return Ok(Some((bundle.clone(), true)));
            }
        }
    }
    let Some(newest) = active.into_iter().next() else {
        return Ok(None);
    };
    if session.is_some() && !newest.load()?.sessions.is_empty() {
        return Ok(None);
    }
    Ok(Some((newest, false)))
}

fn handoff_nudge(
    bundle: &Bundle,
    state: &State,
    transcript: Option<&Path>,
    to: &mut dyn Write,
) -> Option<Nudge> {
    let usage = match transcript::context_usage(transcript?) {
        Ok(usage) => usage?,
        Err(err) => {
            warn(to, &format!("exuno task hook: {err}"));
            return None;
        }
    };
    if usage.tokens < state.handoff_threshold_tokens {
        return None;
    }
    let (done_at, task) = state
        .tasks
        .iter()
        .filter_map(|task| {
            let done_at = clock::parse_rfc3339(task.done_at.as_deref()?)?;
            Some((done_at, task))
        })
        .fold(None, |best: Option<(u64, &Task)>, item| match best {
            Some(current) if current.0 > item.0 => Some(current),
            _ => Some(item),
        })?;
    if state.nudged_for.as_deref() == Some(task.id.as_str()) {
        return None;
    }
    let handoff = bundle.dir().join("handoff.md");
    if let Ok(modified) = fs::metadata(&handoff).and_then(|meta| meta.modified()) {
        let modified = modified
            .duration_since(UNIX_EPOCH)
            .map_or(0, |elapsed| elapsed.as_secs());
        if modified >= done_at {
            return None;
        }
    }
    Some(Nudge {
        task: task.id.clone(),
        tokens: usage.tokens,
    })
}

fn hold_text(state: &State, bundle: &Bundle) -> String {
    let dir = bundle.dir().disk_text();
    let done = state
        .tasks
        .iter()
        .filter(|task| task.status == TaskStatus::Done)
        .count();
    format!(
        "Task bundle {dir} is still {} ({done} of {} tasks done), and this session is the one working on it, so the turn continues here. Next: {}\nIf only the user can unblock the work, run \"exuno task --bundle {dir} block --reason '<what you need>'\" and then ask them. A blocked bundle lets the turn end.",
        state.phase.as_str(),
        state.tasks.len(),
        next_command(state, bundle, &dir)
    )
}

fn stop_text(call: &mut Call, request: &StopRequest) -> Result<String, Error> {
    let Some((bundle, owned)) = stop_bundle(call, request.session)? else {
        return Ok(String::new());
    };
    let state = load_guarded(&bundle)?.into_state();
    if !matches!(state.phase, Phase::Executing | Phase::Finalizing) {
        return Ok(String::new());
    }
    let nudge = if state.supervised() {
        None
    } else {
        handoff_nudge(&bundle, &state, request.transcript, call.warn)
    };
    let stalled = state
        .stop_hold
        .filter(|hold| hold.at_version == state.version)
        .map_or(0, |hold| hold.blocks);
    let holds = owned && stalled < request.background.max_blocks();
    if nudge.is_none() && !holds {
        return Ok(String::new());
    }

    let blocks = stalled + u32::from(holds);
    let mut next = state.clone();
    if let Some(nudge) = &nudge {
        next.nudged_for = Some(nudge.task.clone());
    }
    if blocks > 0 {
        next.stop_hold = Some(StopHold {
            at_version: state.version + 1,
            blocks,
        });
    }
    let entry = match (&nudge, holds) {
        (Some(nudge), false) => journal(
            "handoff-nudge",
            state.phase,
            state.phase,
            Some(nudge.task.clone()),
            json!({ "tokens": nudge.tokens }),
        ),
        (nudge, _) => {
            let mut detail = json!({ "blocks": blocks, "session": request.session });
            if let Some(nudge) = nudge {
                detail["tokens"] = json!(nudge.tokens);
            }
            journal(
                "stop-hold",
                state.phase,
                state.phase,
                state.current_task.clone(),
                detail,
            )
        }
    };
    bundle.commit(state.version, next, entry)?;

    let mut lines = Vec::new();
    if let Some(nudge) = &nudge {
        lines.push(format!(
            "Context is at {}k tokens. Before continuing, update {}/handoff.md with the goal and current state, next steps, what was tried and failed, open questions, and how to verify. Then continue with \"exuno task next\".",
            nudge.tokens / 1000,
            bundle.dir().disk_text()
        ));
    }
    if holds {
        lines.push(hold_text(&state, &bundle));
        if request.background == Background::Command {
            lines.push(
                "If you are waiting for a background command to finish, end the turn again: its exit wakes this session."
                    .to_owned(),
            );
        }
    }
    Ok(lines.join("\n"))
}

fn hook_output(text: String) -> Output {
    Output {
        kind: "hook",
        data: json!({ "text": text }),
        text,
        code: 0,
    }
}

fn fail_open(call: &mut Call, result: Result<String, Error>) -> Output {
    hook_output(result.unwrap_or_else(|err| {
        warn(call.warn, &format!("exuno task hook: {err}"));
        String::new()
    }))
}

pub fn session_start(call: &mut Call, source: Option<&str>) -> Output {
    session_start_for(call, source, None)
}

pub(crate) fn session_start_for(
    call: &mut Call,
    source: Option<&str>,
    session: Option<&str>,
) -> Output {
    let result = match source {
        Some(source) => session_start_text(call, source, session),
        None => Ok(String::new()),
    };
    fail_open(call, result)
}

/// Text for a pre-push hook. Unlike the other hooks it answers when the state
/// cannot be read: pushing then needs the user's approval.
pub fn pre_push(call: &mut Call) -> Output {
    hook_output(pre_push_decision(call.cwd).0)
}

/// Text for a `Stop` hook; the host blocks the stop when it is not empty. The
/// session recorded on an executing bundle is sent back to its next step, at
/// most three times in a row without a state change, once while a background
/// command runs, and never while its background agents, `exuno task verify` or
/// `exuno task run` do. The handoff instruction is added when the context is
/// large, at most once per done task.
pub fn stop(call: &mut Call, request: &StopRequest) -> Output {
    let result = stop_text(call, request);
    fail_open(call, result)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHASES: [Phase; 8] = [
        Phase::Planning,
        Phase::AwaitingPlanApproval,
        Phase::Executing,
        Phase::Finalizing,
        Phase::AwaitingPushApproval,
        Phase::Done,
        Phase::Blocked,
        Phase::Abandoned,
    ];

    fn gate(phase: Phase, blocked_from: Option<Phase>, approved: bool) -> Option<PushGate> {
        let mut state = State::new("id", "slug", "true");
        state.phase = phase;
        state.blocked_from = blocked_from;
        state.plan_hash = approved.then(|| "hash".to_owned());
        PushGate::of(&state)
    }

    #[test]
    fn a_push_is_gated_exactly_where_the_task_has_unapproved_work() {
        use PushGate::*;
        for approved in [false, true] {
            let gated_from = |p: Phase| match p {
                Phase::Executing => Some(BlockedExecuting),
                Phase::Finalizing => Some(BlockedFinalizing),
                Phase::AwaitingPlanApproval if approved => Some(BlockedReplanning),
                Phase::AwaitingPushApproval => Some(BlockedAwaiting),
                _ => None,
            };
            for phase in PHASES {
                for from in std::iter::once(None).chain(PHASES.map(Some)) {
                    let expected = match phase {
                        Phase::Executing => Some(Executing),
                        Phase::Finalizing => Some(Finalizing),
                        Phase::AwaitingPlanApproval if approved => Some(Replanning),
                        Phase::AwaitingPushApproval => Some(Awaiting),
                        Phase::Blocked => from.and_then(gated_from),
                        _ => None,
                    };
                    assert_eq!(
                        gate(phase, from, approved),
                        expected,
                        "{phase:?} from {from:?}, approved {approved}"
                    );
                }
            }
        }
    }

    #[test]
    fn an_unfinished_task_outranks_one_that_only_waits_for_the_push() {
        use PushGate::*;
        let order = [
            BlockedAwaiting,
            Awaiting,
            BlockedReplanning,
            Replanning,
            BlockedExecuting,
            Executing,
        ];
        assert!(order.windows(2).all(|pair| pair[0] < pair[1]));
        assert_eq!(None.max(Some(BlockedAwaiting)), Some(BlockedAwaiting));
    }
}
