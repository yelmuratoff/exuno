//! `verify` and `done`: run the verify command, record its proof, and spend that proof on a task.

use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::json;

use crate::error::Error;
use crate::task::bundle::{Bundle, repo_root};
use crate::task::clock;
use crate::task::fingerprint::{fingerprint, head};
use crate::task::lifecycle::{journal, load_guarded, target};
use crate::task::phase::Command as PhaseCommand;
use crate::task::shell;
use crate::task::state::{TaskStatus, VerifyRecord};
use crate::task::{Call, Output, warn};

pub(crate) const DEFAULT_TIMEOUT_SECS: u64 = 3600;
const TAIL_LINES: usize = 20;
const TREE_CHANGED: &str = "the tree changed while verify ran; rerun verify";

fn open_log(bundle: &Bundle, secs: u64) -> Result<(File, String), Error> {
    let dir = bundle.dir().join("verify");
    fs::create_dir_all(&dir).map_err(Error::task_internal)?;
    let stamp = clock::compact(secs);
    for attempt in 0u32.. {
        let name = if attempt == 0 {
            format!("{stamp}.log")
        } else {
            format!("{stamp}-{attempt}.log")
        };
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(dir.join(&name))
        {
            Ok(file) => return Ok((file, format!("verify/{name}"))),
            Err(err) if err.kind() == ErrorKind::AlreadyExists => continue,
            Err(err) => return Err(Error::task_internal(err)),
        }
    }
    unreachable!("the attempt counter is unbounded")
}

fn log_tail(path: &Path) -> String {
    let text = fs::read(path)
        .map(|bytes| String::from_utf8_lossy(&bytes).into_owned())
        .unwrap_or_default();
    let lines: Vec<&str> = text.lines().collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// Runs the bundle's verify command and records the result with a fingerprint of
/// the tree it ran against. The output carries the command's exit code.
pub fn verify(call: &mut Call, timeout_secs: u64) -> Result<Output, Error> {
    tracked(call, timeout_secs, None)
}

pub fn tracked(
    call: &mut Call,
    timeout_secs: u64,
    pid_path: Option<&Path>,
) -> Result<Output, Error> {
    if timeout_secs == 0 {
        return Err(Error::TaskUsage(
            "--timeout must be at least 1 second".to_owned(),
        ));
    }
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    target(&state, PhaseCommand::Verify)?;
    let repo = repo_root(bundle.dir())?;

    let before = fingerprint(&repo)?;
    let started_secs = clock::now_secs();
    let (file, log) = open_log(&bundle, started_secs)?;
    let started = Instant::now();
    let code = shell::tracked(
        &state.verify_command,
        &repo,
        file,
        Duration::from_secs(timeout_secs),
        call.warn,
        pid_path,
    )?;
    let elapsed = started.elapsed();
    let after = fingerprint(&repo)?;
    let failure = (after != before).then(|| TREE_CHANGED.to_owned());

    let record = VerifyRecord {
        command: state.verify_command.clone(),
        exit_code: code,
        started_at: clock::rfc3339(started_secs),
        duration_ms: u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX),
        head: head(&repo)?,
        fingerprint: after,
        log: log.clone(),
        failure: failure.clone(),
    };
    let mut detail =
        json!({ "exit_code": code, "duration_ms": record.duration_ms, "log": record.log });
    if let Some(reason) = &failure {
        detail["failure"] = json!(reason);
    }

    let current = bundle.load()?;
    if state.supervised()
        && (state.phase != current.phase
            || state.current_task != current.current_task
            || state.plan_hash != current.plan_hash)
    {
        return Err(Error::TaskProofMissing(
            "the task changed during verification".to_owned(),
        ));
    }
    let mut next = current.clone();
    next.last_verify = Some(record.clone());
    bundle.commit(
        current.version,
        next,
        journal(
            PhaseCommand::Verify.name(),
            current.phase,
            current.phase,
            current.current_task.clone(),
            detail,
        ),
    )?;

    if code != 0 {
        let tail = log_tail(&bundle.dir().join(&log));
        if !tail.is_empty() {
            warn(call.warn, &tail);
        }
    }
    if let Some(reason) = failure {
        return Err(Error::TaskProofMissing(reason));
    }
    Ok(Output {
        kind: "verify",
        data: json!({
            "command": record.command,
            "exit_code": record.exit_code,
            "started_at": record.started_at,
            "duration_ms": record.duration_ms,
            "head": record.head,
            "fingerprint": record.fingerprint,
            "log": record.log,
        }),
        text: format!(
            "verify: exit {code} in {:.1}s, log {}",
            elapsed.as_secs_f64(),
            record.log
        ),
        code: u8::try_from(code).unwrap_or(1),
    })
}

/// Marks task `id` done. Needs a recorded passing verify whose fingerprint equals
/// the current one; otherwise fails with `Error::TaskProofMissing` naming the gap.
pub fn done(call: &mut Call, id: &str) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    target(&state, PhaseCommand::Done)?;
    let Some(task) = state.tasks.iter().find(|task| task.id == id) else {
        return Err(Error::TaskUsage(format!("no task {id} in this bundle")));
    };
    if task.status == TaskStatus::Done {
        return Err(Error::TaskUsage(format!("task {id} is already done")));
    }

    let record = passing_verify(&bundle, &state)?;
    if state.supervised() {
        super::supervised::require_review(&bundle, &state, id, record)?;
    }

    let mut next = state.clone();
    next.last_verify = None;
    if let Some(entry) = next.tasks.iter_mut().find(|task| task.id == id) {
        entry.status = TaskStatus::Done;
        entry.done_at = Some(clock::rfc3339(clock::now_secs()));
    }
    if next.current_task.as_deref() == Some(id) {
        next.current_task = None;
    }
    let remaining = next
        .tasks
        .iter()
        .filter(|task| task.status != TaskStatus::Done)
        .count();
    if remaining == 0 {
        next.phase = state.after_tasks();
    }
    let to = next.phase;
    bundle.commit(
        state.version,
        next,
        journal(
            PhaseCommand::Done.name(),
            state.phase,
            to,
            Some(id.to_owned()),
            json!({ "verify_log": record.log, "remaining": remaining }),
        ),
    )?;
    Ok(Output {
        kind: "done",
        data: json!({ "task": id, "phase": to.as_str(), "remaining": remaining }),
        text: format!("task {id} done; {remaining} remaining"),
        code: 0,
    })
}

pub(crate) fn passing_verify<'a>(
    bundle: &Bundle,
    state: &'a super::state::State,
) -> Result<&'a VerifyRecord, Error> {
    let record = state.last_verify.as_ref().ok_or_else(|| {
        Error::TaskProofMissing("no verify recorded; run `exuno task verify` first".to_owned())
    })?;
    if let Some(failure) = &record.failure {
        return Err(Error::TaskProofMissing(failure.clone()));
    }
    if record.exit_code != 0 {
        return Err(Error::TaskProofMissing(format!(
            "the last verify failed with exit code {}; fix it and run `exuno task verify` again",
            record.exit_code
        )));
    }
    let repo = repo_root(bundle.dir())?;
    if fingerprint(&repo)? != record.fingerprint {
        return Err(Error::TaskProofMissing(
            "the working tree changed since the last verify; run `exuno task verify` again"
                .to_owned(),
        ));
    }

    Ok(record)
}
