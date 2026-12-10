//! The bundle commands: `init` and `status`, and the guarded load every later
//! command starts from.

use std::fs;
use std::hash::BuildHasher;

use serde_json::{Value, json};

use crate::error::Error;
use crate::paths::DiskText;
use crate::task::bundle::{Bundle, repo_root};
use crate::task::clock;
use crate::task::plan::plan_hash;
use crate::task::state::{JournalEntry, Phase, State};
use crate::task::{Call, Output};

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
}

/// Loads the bundle; an executing bundle whose `plan.md` no longer matches the
/// approved hash is first committed back to `awaiting_plan_approval`.
pub(crate) fn load_guarded(bundle: &Bundle) -> Result<Loaded, Error> {
    let state = bundle.load()?;
    let (Phase::Executing, Some(approved)) = (state.phase, state.plan_hash.clone()) else {
        return Ok(Loaded::Ready(state));
    };
    let plan = bundle.dir().join("plan.md");
    let found = if plan.is_file() {
        plan_hash(&plan)?
    } else {
        "missing".to_owned()
    };
    if found == approved {
        return Ok(Loaded::Ready(state));
    }
    let mut next = state.clone();
    next.phase = Phase::AwaitingPlanApproval;
    bundle.commit(
        state.version,
        next,
        journal(
            "plan-changed",
            state.phase,
            Phase::AwaitingPlanApproval,
            state.current_task.clone(),
            json!({ "approved_hash": approved, "found_hash": found }),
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
