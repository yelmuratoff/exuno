use super::bundle::{Bundle, repo_root};
use super::checkpoint::current_branch;
use super::fingerprint::{NO_HEAD, git};
use super::lifecycle::{journal, load_guarded, phase_output};
use super::state::{
    ExecutionLimits, ExecutionModels, ExecutionTerms, Phase, Review, Role, SUPERVISED_SCHEMA,
    State, TaskStatus, VerifyRecord,
};
use super::verify::passing_verify;
use super::{Call, Output};
use crate::Error;
use serde_json::json;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct LimitOverrides {
    pub max_calls: Option<u64>,
    pub max_fixes: Option<u64>,
    pub max_restarts: Option<u64>,
    pub verify_timeout: Option<u64>,
    pub agent_timeout: Option<u64>,
}

impl LimitOverrides {
    fn from_config(config: &str) -> Result<Self, Error> {
        let read = |name: &str| {
            let key = format!("tasks.limits.{name}");
            crate::config::yaml_subset::found(config, &key)
                .map(|value| {
                    value
                        .parse()
                        .map_err(|_| Error::Config(format!("{key} requires a nonnegative integer")))
                })
                .transpose()
        };
        Ok(Self {
            max_calls: read("max_calls")?,
            max_fixes: read("max_fixes")?,
            max_restarts: read("max_restarts")?,
            verify_timeout: read("verify_timeout")?,
            agent_timeout: read("agent_timeout")?,
        })
    }

    fn resolve(self, previous: ExecutionLimits) -> ExecutionLimits {
        ExecutionLimits {
            max_calls: self.max_calls.unwrap_or(previous.max_calls),
            max_fixes: self.max_fixes.unwrap_or(previous.max_fixes),
            max_restarts: self.max_restarts.unwrap_or(previous.max_restarts),
            verify_timeout: self.verify_timeout.unwrap_or(previous.verify_timeout),
            agent_timeout: self.agent_timeout.unwrap_or(previous.agent_timeout),
        }
    }
}

const MODEL_NAME_MAX: usize = 128;

fn model_name_rule() -> String {
    format!(
        "a model name that starts with a letter or digit and holds only letters, digits and . _ - : / [ ], up to {MODEL_NAME_MAX} characters"
    )
}

fn model_name(name: &str) -> bool {
    name.len() <= MODEL_NAME_MAX
        && name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-:/[]".contains(&c))
}

fn models_from_config(config: &str) -> Result<ExecutionModels, Error> {
    let mut models = ExecutionModels::default();
    for role in Role::ALL {
        let key = format!("tasks.models.{}", role.key());
        let model = crate::config::yaml_subset::found(config, &key);
        if model.as_deref().is_some_and(|name| !model_name(name)) {
            return Err(Error::Config(format!(
                "{key} requires {}",
                model_name_rule()
            )));
        }
        models.set(role, model);
    }
    Ok(models)
}

pub struct Settings {
    pub host: String,
    pub cents: u32,
    pub launch: bool,
    pub limits: LimitOverrides,
    /// The models to change; see `ExecutionModels::over`.
    pub models: ExecutionModels,
    /// `None` keeps the previous setting, which starts disabled.
    pub web_research: Option<bool>,
}

pub fn enable(call: &mut Call, settings: Settings) -> Result<Output, Error> {
    let Settings {
        host,
        cents,
        launch,
        limits,
        models,
        web_research,
    } = settings;
    let bundle = Bundle::resolve(call)?;
    let mut state = load_guarded(&bundle)?.into_ready()?;
    let previous_research = state.execution.as_ref().is_some_and(|t| t.web_research);
    let (previous_limits, previous_models) = match &state.execution {
        Some(terms) => (
            terms.limits.unwrap_or_default(),
            terms.models.clone().unwrap_or_default(),
        ),
        None => {
            let project = crate::project::Project::configured(repo_root(bundle.dir())?)?;
            let config = project.config_text()?.unwrap_or_default();
            (
                LimitOverrides::from_config(&config)?.resolve(ExecutionLimits::default()),
                models_from_config(&config)?
                    .over(ExecutionModels::default())
                    .unwrap_or_default(),
            )
        }
    };
    let limits = limits.resolve(previous_limits);
    let terms = ExecutionTerms {
        limits: Some(limits),
        models: models.over(previous_models),
        host,
        budget: cents,
        launch,
        branch: branch(&bundle)?,
        web_research: web_research.unwrap_or(previous_research),
    };
    validate_terms(&terms)?;
    let from = state.phase;
    let blocked_run = from == Phase::Blocked
        && state.plan_hash.is_some()
        && matches!(
            state.blocked_from,
            Some(Phase::Executing | Phase::Finalizing)
        );
    let to = match from {
        Phase::Planning => Phase::Planning,
        Phase::AwaitingPlanApproval | Phase::Blocked
            if state.supervised() && (from == Phase::AwaitingPlanApproval || blocked_run) =>
        {
            let previous = execution(&state)?;
            if terms.host != previous.host
                || terms.launch != previous.launch
                || terms.branch != previous.branch
                || terms.budget < previous.budget
                || (terms.budget == previous.budget
                    && limits == previous_limits
                    && terms.models == previous.models
                    && terms.web_research == previous.web_research)
            {
                return Err(Error::TaskIllegalTransition(
                    "use a higher budget, changed limits, models or web research with the same host, launch setting and branch".into(),
                ));
            }
            state.blocked_from = None;
            state.review = None;
            state.last_verify = None;
            Phase::AwaitingPlanApproval
        }
        _ => {
            return Err(Error::TaskIllegalTransition(
                "supervise requires planning, pending plan approval or a blocked supervised run"
                    .into(),
            ));
        }
    };
    if state.execution.as_ref() != Some(&terms) || !state.supervised() {
        let detail = json!({"previous": state.execution, "execution": terms, "approved_hash": state.plan_hash});
        state.schema_version = SUPERVISED_SCHEMA;
        state.execution = Some(terms);
        state.phase = to;
        bundle.commit(
            state.version,
            state,
            journal("supervise", from, to, None, detail),
        )?;
    }
    Ok(phase_output("supervise", to))
}

fn validate_terms(terms: &ExecutionTerms) -> Result<(), Error> {
    let limits = terms.limits.unwrap_or_default();
    if limits.max_calls == 0 || limits.agent_timeout == 0 || limits.verify_timeout == 0 {
        return Err(Error::TaskUsage(
            "--max-calls, --agent-timeout and --verify-timeout must be positive".into(),
        ));
    }
    if !matches!(
        (terms.host.as_str(), terms.budget),
        ("claude", 1..) | ("codex", 0)
    ) {
        return Err(Error::TaskUsage("Claude requires a positive budget in cents. Codex requires a subscription and --budget-cents 0.".into()));
    }
    if terms.launch && !cfg!(target_os = "macos") {
        return Err(Error::TaskUsage("--launch-agent requires macOS".into()));
    }
    let models = terms.models.clone().unwrap_or_default();
    if let Some(role) = Role::ALL
        .into_iter()
        .find(|role| models.model(*role).is_some_and(|name| !model_name(name)))
    {
        return Err(Error::TaskUsage(format!(
            "{} requires {}",
            role.flag(),
            model_name_rule()
        )));
    }
    Ok(())
}

pub(super) fn execution(state: &State) -> Result<&ExecutionTerms, Error> {
    let terms = state.execution.as_ref().ok_or_else(|| {
        Error::TaskIllegalTransition("supervised task has no execution settings".into())
    })?;
    validate_terms(terms)?;
    Ok(terms)
}

pub(super) fn branch(bundle: &Bundle) -> Result<String, Error> {
    current_branch(&repo_root(bundle.dir())?)?
        .filter(|s| !matches!(s.as_str(), "" | "main" | "master"))
        .ok_or_else(|| Error::TaskIllegalTransition("supervision requires a feature branch".into()))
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
    let current = branch(&bundle)?;
    if execution(&state)?.branch != current {
        return Err(Error::TaskProofMissing(
            "review requires the approved branch".into(),
        ));
    }
    let review = Review {
        task: task.into(),
        worker: worker.into(),
        reviewer: reviewer.into(),
        head: record.head.clone(),
        fingerprint: record.fingerprint.clone(),
        branch: current,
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
        || execution(state)?.branch != current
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_project_role_set_to_default_stays_on_the_host_default() {
        let config = "tasks:\n  models:\n    builder: default\n    reviewer: haiku\n";
        let models = models_from_config(config)
            .unwrap()
            .over(ExecutionModels::default());
        assert_eq!(
            models,
            Some(ExecutionModels {
                reviewer: Some("haiku".to_owned()),
                ..ExecutionModels::default()
            })
        );
    }
}
