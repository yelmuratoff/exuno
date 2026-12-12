//! The bundle commands: `init`, `status`, the phase transitions, and the
//! session claim, and the guarded load every command starts from.

use std::fs;
use std::hash::BuildHasher;

use serde_json::{Value, json};

use crate::error::Error;
use crate::paths::DiskText;
use crate::task::bundle::{Bundle, repo_root};
use crate::task::clock;
use crate::task::phase::Command;
use crate::task::plan::{parse_tasks, plan_hash};
use crate::task::state::{JournalEntry, Phase, State, Task, TaskStatus};
use crate::task::{Call, Output};
use crate::transaction::manifest::sha256_hex;

const PLAN_CHANGED: &str = "plan.md changed since approval; ask the user to approve it again";

fn valid_slug(slug: &str) -> bool {
    !slug.is_empty()
        && !slug.starts_with('-')
        && !slug.ends_with('-')
        && !slug.contains("--")
        && slug
            .chars()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

fn random_hex() -> String {
    format!(
        "{:08x}",
        std::hash::RandomState::new().hash_one(clock::now_secs()) as u32
    )
}

pub fn init(call: &mut Call, slug: &str, verify: &str) -> Result<Output, Error> {
    if !valid_slug(slug) {
        return Err(Error::TaskUsage(format!(
            "slug {slug:?} must be lowercase letters, digits and single hyphens"
        )));
    }
    if verify.trim().is_empty() {
        return Err(Error::TaskUsage("--verify must not be empty".to_owned()));
    }
    let work = repo_root(call.cwd)?.join(".agent-work");
    let id = random_hex();
    let name = format!(
        "ai-task--{}--{slug}--{id}",
        clock::compact(clock::now_secs())
    );
    fs::create_dir_all(&work).map_err(Error::task_internal)?;
    let ignore = work.join(".gitignore");
    if !ignore.exists() {
        fs::write(&ignore, "*\n").map_err(Error::task_internal)?;
    }
    let dir = work.join(name);
    fs::create_dir(&dir).map_err(Error::task_internal)?;

    fs::write(
        dir.join("spec.md"),
        format!("# {slug}\n\n## Goal\n\nTODO: state the goal.\n"),
    )
    .map_err(Error::task_internal)?;
    fs::write(dir.join("plan.md"), format!("# {slug} plan\n")).map_err(Error::task_internal)?;

    let bundle = Bundle::at(&dir);
    bundle.commit(
        0,
        State::new(&id, slug, verify),
        JournalEntry {
            cmd: "init".to_owned(),
            from: None,
            to: Phase::Planning,
            task: None,
            detail: json!({ "slug": slug }),
        },
    )?;
    Ok(Output {
        kind: "init",
        data: json!({
            "bundle": dir.disk_text(),
            "id": id,
            "slug": slug,
            "phase": Phase::Planning.as_str(),
        }),
        text: dir.disk_text(),
        code: 0,
    })
}

pub fn status(call: &mut Call) -> Result<Output, Error> {
    let bundles = if call.bundle.is_some() {
        vec![Bundle::resolve(call)?]
    } else {
        Bundle::active(call.cwd, call.warn)?
    };
    let mut rows = Vec::new();
    let mut lines = Vec::new();
    for bundle in &bundles {
        let state = load_guarded(bundle)?.into_state();
        let name = bundle
            .dir()
            .file_name()
            .map_or_else(String::new, |n| n.to_string_lossy().into_owned());
        lines.push(format!(
            "{name}\t{}\t{}",
            state.phase.as_str(),
            state.current_task.as_deref().unwrap_or("-")
        ));
        rows.push(json!({
            "bundle": bundle.dir().disk_text(),
            "id": state.id,
            "slug": state.slug,
            "phase": state.phase.as_str(),
            "version": state.version,
            "current_task": state.current_task,
        }));
    }
    let text = if lines.is_empty() {
        "no active bundles".to_owned()
    } else {
        lines.join("\n")
    };
    Ok(Output {
        kind: "status",
        data: json!({ "bundles": rows }),
        text,
        code: 0,
    })
}

pub(crate) enum Loaded {
    Ready(State),
    Reverted(State),
}

impl Loaded {
    pub(crate) fn into_state(self) -> State {
        match self {
            Loaded::Ready(state) | Loaded::Reverted(state) => state,
        }
    }

    pub(crate) fn into_ready(self) -> Result<State, Error> {
        match self {
            Loaded::Ready(state) => Ok(state),
            Loaded::Reverted(state) if state.supervised() => Err(Error::TaskIllegalTransition(
                "The plan, spec, verification command or execution settings changed. Ask the user to approve the updated plan.".to_owned(),
            )),
            Loaded::Reverted(_) => Err(Error::TaskIllegalTransition(PLAN_CHANGED.to_owned())),
        }
    }
}

pub(super) fn supervised_hash(bundle: &Bundle, state: &State, plan: &str) -> Result<String, Error> {
    let spec = fs::read_to_string(bundle.dir().join("spec.md")).map_err(Error::task_internal)?;
    let inputs = (
        state.schema_version,
        plan,
        spec,
        &state.verify_command,
        &state.execution,
    );
    let bytes = serde_json::to_vec(&inputs).map_err(Error::task_internal)?;
    Ok(sha256_hex(&bytes))
}

/// Loads the bundle; an executing bundle whose `plan.md` no longer matches the
/// approved hash is first committed back to `awaiting_plan_approval`.
pub(crate) fn load_guarded(bundle: &Bundle) -> Result<Loaded, Error> {
    let state = bundle.load()?;
    let active = state.blocked_from.unwrap_or(state.phase);
    if state.phase != Phase::Executing
        && !(state.supervised()
            && matches!(
                active,
                Phase::Executing | Phase::Finalizing | Phase::AwaitingPushApproval
            ))
    {
        return Ok(Loaded::Ready(state));
    }
    if !state.supervised() && state.plan_hash.is_none() {
        return Ok(Loaded::Ready(state));
    }
    let plan = bundle.dir().join("plan.md");
    let found =
        if !plan.is_file() || (state.supervised() && !bundle.dir().join("spec.md").is_file()) {
            "missing".to_owned()
        } else if state.supervised() {
            let text = fs::read_to_string(plan).map_err(Error::task_internal)?;
            supervised_hash(bundle, &state, &text)?
        } else {
            plan_hash(&plan)?
        };
    if state.plan_hash.as_ref() == Some(&found) {
        return Ok(Loaded::Ready(state));
    }
    let mut next = state.clone();
    next.phase = Phase::AwaitingPlanApproval;
    next.blocked_from = None;
    if state.supervised() {
        next.review = None;
        next.last_verify = None;
    }
    bundle.commit(
        state.version,
        next,
        journal(
            "plan-changed",
            state.phase,
            Phase::AwaitingPlanApproval,
            state.current_task.clone(),
            json!({ "approved_hash": state.plan_hash, "found_hash": found }),
        ),
    )?;
    Ok(Loaded::Reverted(bundle.load()?))
}

pub(crate) fn journal(
    cmd: &str,
    from: Phase,
    to: Phase,
    task: Option<String>,
    detail: Value,
) -> JournalEntry {
    JournalEntry {
        cmd: cmd.to_owned(),
        from: Some(from),
        to,
        task,
        detail,
    }
}

pub(crate) fn target(state: &State, cmd: Command) -> Result<Phase, Error> {
    if !state.phase.allows(cmd) {
        let allowed: Vec<&str> = state
            .phase
            .allowed_commands()
            .into_iter()
            .map(Command::name)
            .collect();
        let allowed = if allowed.is_empty() {
            "none".to_owned()
        } else {
            allowed.join(", ")
        };
        return Err(Error::TaskIllegalTransition(format!(
            "{} is not allowed in phase {}; allowed: {allowed}",
            cmd.name(),
            state.phase.as_str()
        )));
    }
    state
        .phase
        .after(cmd, state.blocked_from)
        .ok_or_else(|| Error::task_internal("blocked bundle has no recorded previous phase"))
}

fn settle(state: &State, to: Phase, tasks: &[Task]) -> Phase {
    if to == Phase::Executing && tasks.iter().all(|task| task.status == TaskStatus::Done) {
        state.after_tasks()
    } else {
        to
    }
}

pub(crate) fn phase_output(kind: &'static str, phase: Phase) -> Output {
    Output {
        kind,
        data: json!({ "phase": phase.as_str() }),
        text: phase.as_str().to_owned(),
        code: 0,
    }
}

pub fn submit_plan(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let to = target(&state, Command::SubmitPlan)?;
    let mut output = phase_output("submit-plan", to);
    if state.supervised() {
        let terms = super::supervised::execution(&state)?;
        output.data["execution"] = json!(terms);
        output.text.push_str(&format!("\n{}", terms.summary()));
    }
    let mut next = state.clone();
    next.phase = to;
    bundle.commit(
        state.version,
        next,
        journal(
            Command::SubmitPlan.journal_name(),
            state.phase,
            to,
            None,
            json!({}),
        ),
    )?;
    Ok(output)
}

pub fn approve_plan(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let to = target(&state, Command::ApprovePlan)?;

    let plan = bundle.dir().join("plan.md");
    let (hash, text) = if state.supervised() {
        let terms = super::supervised::execution(&state)?;
        if terms.branch != super::supervised::branch(&bundle)? {
            return Err(Error::TaskIllegalTransition(format!(
                "approve this plan on branch {}",
                terms.branch
            )));
        }
        let text = fs::read_to_string(&plan).map_err(Error::task_internal)?;
        (supervised_hash(&bundle, &state, &text)?, text)
    } else {
        (
            plan_hash(&plan)?,
            fs::read_to_string(&plan).map_err(Error::task_internal)?,
        )
    };
    let parsed = parse_tasks(&text)?;
    if parsed.is_empty() {
        return Err(Error::TaskUsage(
            "no `### Task <id>:` headings were found in plan.md".to_owned(),
        ));
    }
    let mut tasks: Vec<Task> = Vec::new();
    for (id, title) in parsed {
        if tasks.iter().any(|task| task.id == id) {
            return Err(Error::TaskUsage(format!(
                "plan.md has more than one heading for Task {id}"
            )));
        }
        let earlier = state.tasks.iter().find(|task| task.id == id);
        tasks.push(Task {
            id,
            title,
            status: earlier.map_or(TaskStatus::Pending, |task| task.status),
            done_at: earlier.and_then(|task| task.done_at.clone()),
            commit: earlier.and_then(|task| task.commit.clone()),
        });
    }

    let to = settle(&state, to, &tasks);
    let mut next = state.clone();
    next.phase = to;
    next.plan_hash = Some(hash.clone());
    next.current_task = state
        .current_task
        .clone()
        .filter(|id| tasks.iter().any(|task| &task.id == id));
    let count = tasks.len();
    next.tasks = tasks;
    bundle.commit(
        state.version,
        next,
        journal(
            Command::ApprovePlan.journal_name(),
            state.phase,
            to,
            None,
            json!({ "plan_hash": hash, "tasks": count }),
        ),
    )?;
    Ok(Output {
        kind: "approve-plan",
        data: json!({ "phase": to.as_str(), "plan_hash": hash, "tasks": count }),
        text: format!("{} ({count} tasks)", to.as_str()),
        code: 0,
    })
}

pub fn approve_push(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let to = target(&state, Command::ApprovePush)?;
    if state.supervised() {
        super::supervised::require_final(&bundle, &state)?;
    }
    let mut next = state.clone();
    next.phase = to;
    bundle.commit(
        state.version,
        next,
        journal(
            Command::ApprovePush.journal_name(),
            state.phase,
            to,
            None,
            json!({}),
        ),
    )?;
    Ok(phase_output("approve-push", to))
}

pub fn next_task(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let phase = target(&state, Command::Next)?;
    if state.supervised() {
        super::supervised::require_checkpoints(&state)?;
    }
    let Some(task) = state
        .tasks
        .iter()
        .find(|task| task.status != TaskStatus::Done)
        .cloned()
    else {
        return Ok(Output {
            kind: "next",
            data: json!({ "task": null }),
            text: String::new(),
            code: 0,
        });
    };
    if task.status != TaskStatus::InProgress || state.current_task.as_deref() != Some(&task.id) {
        let mut next = state.clone();
        next.current_task = Some(task.id.clone());
        if let Some(entry) = next.tasks.iter_mut().find(|entry| entry.id == task.id) {
            entry.status = TaskStatus::InProgress;
        }
        bundle.commit(
            state.version,
            next,
            journal(
                Command::Next.name(),
                state.phase,
                phase,
                Some(task.id.clone()),
                json!({}),
            ),
        )?;
    }
    Ok(Output {
        kind: "next",
        data: json!({ "task": { "id": task.id, "title": task.title } }),
        text: task.id,
        code: 0,
    })
}

pub fn block(call: &mut Call, reason: &str) -> Result<Output, Error> {
    if reason.trim().is_empty() {
        return Err(Error::TaskUsage("--reason must not be empty".to_owned()));
    }
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let to = target(&state, Command::Block)?;
    let mut next = state.clone();
    next.phase = to;
    next.blocked_from = Some(state.phase);
    bundle.commit(
        state.version,
        next,
        journal(
            Command::Block.name(),
            state.phase,
            to,
            state.current_task.clone(),
            json!({ "reason": reason.trim() }),
        ),
    )?;
    Ok(phase_output("block", to))
}

/// Ends the bundle for good from any non-terminal phase, recording why. An
/// executing bundle whose `plan.md` changed is abandoned from the reverted phase.
pub fn abandon(call: &mut Call, reason: &str) -> Result<Output, Error> {
    if reason.trim().is_empty() {
        return Err(Error::TaskUsage("--reason must not be empty".to_owned()));
    }
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_state();
    let to = target(&state, Command::Abandon)?;
    let mut next = state.clone();
    next.phase = to;
    next.blocked_from = None;
    bundle.commit(
        state.version,
        next,
        journal(
            Command::Abandon.name(),
            state.phase,
            to,
            state.current_task.clone(),
            json!({ "reason": reason.trim() }),
        ),
    )?;
    Ok(phase_output("abandon", to))
}

/// Records `sessions` as the host session working on the resolved bundle.
/// Changes nothing without session ids, on a finished bundle, or when the
/// bundle already names the same session.
pub fn claim(call: &mut Call, sessions: &[String]) -> Result<(), Error> {
    if sessions.is_empty() {
        return Ok(());
    }
    let bundle = Bundle::resolve(call)?;
    let state = bundle.load()?;
    if state.phase.is_terminal() || state.sessions == sessions {
        return Ok(());
    }
    let mut next = state.clone();
    next.sessions = sessions.to_vec();
    bundle.commit(
        state.version,
        next,
        journal(
            "claim",
            state.phase,
            state.phase,
            state.current_task.clone(),
            json!({ "sessions": sessions }),
        ),
    )
}

pub fn resume(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let to = settle(&state, target(&state, Command::Resume)?, &state.tasks);
    let mut next = state.clone();
    next.phase = to;
    next.blocked_from = None;
    bundle.commit(
        state.version,
        next,
        journal(
            Command::Resume.name(),
            state.phase,
            to,
            state.current_task.clone(),
            json!({}),
        ),
    )?;
    Ok(phase_output("resume", to))
}
