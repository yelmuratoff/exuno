use super::bundle::{Bundle, repo_root};
use super::checkpoint::current_branch;
use super::fingerprint::{NO_HEAD, git};
use super::lifecycle::{journal, load_guarded, phase_output};
use super::state::{Phase, Review, SUPERVISED_SCHEMA, State, TaskStatus, VerifyRecord};
use super::verify::passing_verify;
use super::{Call, Output};
use crate::Error;
use serde_json::json;

pub fn enable(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let mut state = bundle.load()?;
    if state.phase != Phase::Planning {
        return Err(Error::TaskIllegalTransition(
            "supervise requires a planning bundle".into(),
        ));
    }
    if !state.supervised() {
        state.schema_version = SUPERVISED_SCHEMA;
        bundle.commit(
            state.version,
            state,
            journal(
                "supervise",
                Phase::Planning,
                Phase::Planning,
                None,
                json!({}),
            ),
        )?;
    }
    Ok(phase_output("supervise", Phase::Planning))
}

fn branch(bundle: &Bundle) -> Result<String, Error> {
    current_branch(&repo_root(bundle.dir())?)?
        .filter(|s| !matches!(s.as_str(), "main" | "master"))
        .ok_or_else(|| Error::TaskIllegalTransition("review requires a feature branch".into()))
}

pub fn reviewed(
    call: &mut Call,
    task: &str,
    worker: &str,
    reviewer: &str,
) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let mut state = load_guarded(&bundle)?.into_ready()?;
    let phase = state.phase;
    let expected = match phase {
        Phase::Executing => state.current_task.as_deref(),
        Phase::Finalizing => Some("final"),
        _ => None,
    };
    if !state.supervised() || Some(task) != expected {
        return Err(Error::TaskIllegalTransition(
            "review does not match the supervised task".into(),
        ));
    }
    if worker.trim().is_empty() || reviewer.trim().is_empty() || worker.trim() == reviewer.trim() {
        return Err(Error::TaskProofMissing(
            "review requires separate worker and reviewer sessions".into(),
        ));
    }
    require_checkpoints(&state)?;
    let record = passing_verify(&bundle, &state)?;
    let review = Review {
        task: task.into(),
        worker: worker.into(),
        reviewer: reviewer.into(),
        head: record.head.clone(),
        fingerprint: record.fingerprint.clone(),
        branch: branch(&bundle)?,
    };
    let entry = journal("review", phase, phase, Some(task.into()), review.detail());
    state.review = Some(review);
    bundle.commit(state.version, state, entry)?;
    Ok(phase_output("review", phase))
}

pub(crate) fn require_checkpoints(state: &State) -> Result<(), Error> {
    if let Some(task) = state
        .tasks
        .iter()
        .find(|t| t.status == TaskStatus::Done && t.commit.is_none())
    {
        return Err(Error::TaskProofMissing(format!(
            "checkpoint task {} first",
            task.id
        )));
    }
    Ok(())
}

pub(crate) fn require_review(
    bundle: &Bundle,
    state: &State,
    task: &str,
    record: &VerifyRecord,
) -> Result<(), Error> {
    let current = branch(bundle)?;
    if !state.review.as_ref().is_some_and(|r| {
        r.task == task
            && r.worker != r.reviewer
            && r.head == record.head
            && r.fingerprint == record.fingerprint
            && r.branch == current
    }) || state.verify_command != record.command
    {
        return Err(Error::TaskProofMissing(format!(
            "task {task} needs independent review of the verified tree"
        )));
    }
    Ok(())
}

pub(crate) fn require_final(bundle: &Bundle, state: &State) -> Result<(), Error> {
    require_checkpoints(state)?;
    let record = passing_verify(bundle, state)?;
    require_review(bundle, state, "final", record)?;
    if record.head == NO_HEAD
        || state.tasks.iter().any(|t| t.status != TaskStatus::Done)
        || !state
            .tasks
            .iter()
            .any(|t| t.commit.as_ref() == Some(&record.head))
    {
        return Err(Error::TaskProofMissing(
            "HEAD must be a task checkpoint and every task completed".into(),
        ));
    }
    let status = git(
        &repo_root(bundle.dir())?,
        &[
            "status",
            "--porcelain",
            "--untracked-files=all",
            "--",
            ".",
            ":(exclude).agent-work",
        ],
        None,
    )?;
    if !status.status.success() {
        return Err(Error::task_internal(
            "git status failed during final review",
        ));
    }
    if !status.stdout.is_empty() {
        return Err(Error::TaskProofMissing(
            "checkpoint remaining changes before finalizing".into(),
        ));
    }
    Ok(())
}

pub fn finalize(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let mut state = load_guarded(&bundle)?.into_ready()?;
    if !state.supervised() || state.phase != Phase::Finalizing {
        return Err(Error::TaskIllegalTransition(
            "finalize requires a supervised finalizing bundle".into(),
        ));
    }
    require_final(&bundle, &state)?;
    let to = Phase::AwaitingPushApproval;
    state.phase = to;
    bundle.commit(
        state.version,
        state,
        journal("finalize", Phase::Finalizing, to, None, json!({})),
    )?;
    Ok(phase_output("finalize", to))
}
