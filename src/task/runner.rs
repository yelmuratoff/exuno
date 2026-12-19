use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::transaction::manifest::sha256_hex;
use serde::{Deserialize, Serialize};
use serde_json::json;

use super::bundle::{Bundle, repo_root};
use super::fingerprint::{fingerprint, git, head};
use super::state::{
    ExecutionLimits, ExecutionModels, Phase, Role, SUPERVISED_SCHEMA, State, TaskStatus,
};
use super::{Call, Output, checkpoint, child, lifecycle, supervised, verify};
use crate::Error;

use crate::engine::staging::write_beside;

mod enrollment;
pub use enrollment::approve;
mod execution;
#[path = "runner/checkpoint.rs"]
mod recovery;
pub use recovery::rename_checkpoint;

fn registry(home: Option<String>) -> Result<PathBuf, Error> {
    let home = home.ok_or_else(|| Error::task_internal("missing home"))?;
    Ok(PathBuf::from(home).join(".exuno/task-runs"))
}

fn identity(path: &Path) -> String {
    sha256_hex(path.to_string_lossy().as_bytes())
}

fn lock(path: &Path) -> Result<File, Error> {
    let file = File::options()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(Error::task_internal)?;
    file.try_lock().map_err(|_| Error::TaskLockBusy {
        path: path.display().to_string(),
    })?;
    Ok(file)
}

fn read(path: &Path) -> Result<Record, Error> {
    let bytes = fs::read(path).map_err(Error::task_internal)?;
    serde_json::from_slice(&bytes).map_err(Error::task_internal)
}

pub(super) fn require_clean_index(repo: &Path) -> Result<(), Error> {
    let result = git(
        repo,
        &["diff", "--cached", "--quiet", "--no-ext-diff", "HEAD", "--"],
        None,
    )?;
    if !result.status.success() {
        return Err(Error::TaskUsage(
            "the Git index must match HEAD before supervised changes".into(),
        ));
    }
    Ok(())
}

pub(super) fn changes(repo: &Path) -> Result<Vec<PathBuf>, Error> {
    changes_from(repo, "HEAD")
}

fn changes_from(repo: &Path, base: &str) -> Result<Vec<PathBuf>, Error> {
    let mut paths = Vec::new();
    for args in [
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            base,
            "--",
            ".",
            ":(exclude).agent-work",
        ][..],
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
            ":(exclude).agent-work",
        ],
    ] {
        let out = git(repo, args, None)?;
        if !out.status.success() {
            return Err(Error::task_internal("cannot list changed files"));
        }
        for path in out.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
            let name = std::str::from_utf8(path).map_err(Error::task_internal)?;
            if name
                .split('/')
                .any(|p| p == ".env" || p.starts_with(".env."))
                || name.ends_with('/')
            {
                return Err(Error::task_internal(
                    "unexpected sensitive file or nested repository",
                ));
            }
            paths.push(PathBuf::from(name));
        }
    }
    Ok(paths)
}

fn outcome(message: String) -> Output {
    Output {
        kind: "run",
        data: json!({"message":message}),
        text: format!("{message}\n"),
        code: 0,
    }
}

pub struct Options {
    pub sessions: Vec<String>,
    pub host: Option<String>,
    pub cents: Option<u32>,
    pub launch: bool,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
struct Contract {
    repo: PathBuf,
    bundle: PathBuf,
    id: String,
    plan: String,
    branch: String,
}

#[derive(Serialize, Deserialize, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Stage {
    Build,
    Verify,
}

#[derive(Serialize, Deserialize, Debug)]
struct Record {
    approved: Contract,
    limits: Option<ExecutionLimits>,
    #[serde(default)]
    models: Option<ExecutionModels>,
    #[serde(default)]
    web_research: bool,
    renewal: Option<String>,
    recover: bool,
    host: String,
    binary: PathBuf,
    budget: u32,
    remaining: u32,
    #[serde(default)]
    debt: u32,
    base: String,
    head: String,
    tree: String,
    calls: u64,
    restarts: u64,
    stage: Stage,
    task: Option<String>,
    committing: Option<String>,
    intent: Option<recovery::Intent>,
    feedback: Option<String>,
    worker: Option<String>,
    #[serde(default)]
    fixes: u64,
    #[serde(default)]
    calls_before_step: u64,
    #[serde(default)]
    pending: bool,
    #[serde(default)]
    notified: bool,
    #[serde(default)]
    sessions: Vec<String>,
    #[serde(default)]
    findings: Option<String>,
    #[serde(default)]
    failure: Option<String>,
    #[serde(default)]
    repeats: u64,
    #[serde(default)]
    held: bool,
}

struct Job {
    limits: ExecutionLimits,
    models: ExecutionModels,
    web_research: bool,
    repo: PathBuf,
    bundle: Bundle,
    file: PathBuf,
    data: Record,
    lease: PathBuf,
    _lock: File,
}

fn check_lease(lease: &Path, root: &Path, dir: &Path) -> Result<(), Error> {
    if lease.try_exists().map_err(Error::task_internal)? {
        let owner = fs::read_to_string(lease).map_err(Error::task_internal)?;
        if !owner.is_empty() && owner != identity(dir) {
            let other = root.join(&owner).with_extension("json");
            if owner.len() != 64 || !owner.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::task_internal("invalid checkout lease"));
            }
            let previous = read(&other)?;
            if previous.pending {
                execution::ensure_exited(&other.with_extension("pid"))?;
            }
            if previous.approved.bundle.is_dir()
                && !Bundle::at(previous.approved.bundle.clone())
                    .load()?
                    .phase
                    .is_terminal()
            {
                return Err(Error::TaskLockBusy {
                    path: previous.approved.bundle.display().to_string(),
                });
            }
        }
    }

    Ok(())
}

impl Job {
    fn open(
        repo: &Path,
        dir: &Path,
        root: &Path,
        start: Option<(Options, String)>,
    ) -> Result<Self, Error> {
        let repo = repo_root(repo)?
            .canonicalize()
            .map_err(Error::task_internal)?;
        let dir = dir.canonicalize().map_err(Error::task_internal)?;
        if dir.parent() != Some(&repo.join(".agent-work"))
            || !dir
                .file_name()
                .is_some_and(|p| p.to_string_lossy().starts_with("ai-task--"))
        {
            return Err(Error::TaskUsage(
                "run needs a bundle in this repository".into(),
            ));
        }
        fs::create_dir_all(root).map_err(Error::task_internal)?;
        let guard = lock(&root.join(identity(&repo)).with_extension("lock"))?;
        let file = root.join(identity(&dir)).with_extension("json");
        let lease = root.join(identity(&repo)).with_extension("owner");
        check_lease(&lease, root, &dir)?;
        let bundle = Bundle::at(dir);
        let state = active(&bundle)?;
        let terms = supervised::execution(&state)?;
        if let Some((opts, _)) = &start
            && (opts.host.as_ref().is_some_and(|v| v != &terms.host)
                || opts.cents.is_some_and(|v| v != terms.budget)
                || opts.launch && !terms.launch)
        {
            return Err(Error::TaskUsage(
                "run options conflict with approved execution terms".into(),
            ));
        }
        let approved = contract(&repo, &bundle, &state)?;
        let data = if file.try_exists().map_err(Error::task_internal)? {
            let mut data = read(&file)?;
            data.reconcile(&bundle, &state, approved, start.is_some())?;
            data.renewal = None;
            data
        } else {
            let (_, path) =
                start.ok_or_else(|| Error::task_internal("missing runner registration"))?;
            Record::new(approved, &state, path)?
        };
        let mut job = Self {
            limits: terms.limits.unwrap_or_default(),
            models: terms.models.clone().unwrap_or_default(),
            web_research: terms.web_research,
            repo,
            bundle,
            file,
            data,
            lease,
            _lock: guard,
        };
        job.data.notified = false;
        job.state()?;
        job.save()?;
        Ok(job)
    }

    fn save(&self) -> Result<(), Error> {
        write_beside(
            &self.file,
            &serde_json::to_vec_pretty(&self.data).map_err(Error::task_internal)?,
        )
    }

    fn state(&self) -> Result<State, Error> {
        let state = active(&self.bundle)?;
        if contract(&self.repo, &self.bundle, &state)? != self.data.approved
            || !state.execution.as_ref().is_some_and(|t| {
                t.host == self.data.host
                    && t.budget == self.data.budget
                    && (t.launch || !self.data.recover)
            })
        {
            return Err(Error::TaskIllegalTransition(
                "runner approval changed during execution".into(),
            ));
        }
        Ok(state)
    }

    fn drive(&mut self, warn: &mut dyn Write) -> Result<Output, Error> {
        write_beside(&self.lease, identity(self.bundle.dir()).as_bytes())?;
        let repo = self.repo.clone();
        let dir = self.bundle.dir().to_owned();
        let mut call = Call {
            cwd: &repo,
            bundle: Some(&dir),
            warn,
        };
        let result = if self.data.committing.is_none() {
            require_clean_index(&self.repo).and_then(|()| self.execute(&mut call))
        } else {
            self.execute(&mut call)
        };
        if let Err(ref error) = result
            && !matches!(error, Error::TaskLockBusy { .. })
            && matches!(
                self.bundle.load()?.phase,
                Phase::Executing | Phase::Finalizing
            )
        {
            lifecycle::block(&mut call, &error.to_string())?;
        }
        if !self.data.pending && self.data.committing.is_none() {
            write_beside(&self.lease, b"")?;
        }
        result
    }
}

fn active(bundle: &Bundle) -> Result<State, Error> {
    let state = lifecycle::load_guarded(bundle)?.into_ready()?;
    if state.schema_version != SUPERVISED_SCHEMA
        || !matches!(state.phase, Phase::Executing | Phase::Finalizing)
    {
        return Err(Error::TaskIllegalTransition(
            "run requires an approved supervised task in executing or finalizing".into(),
        ));
    }
    Ok(state)
}

fn contract(repo: &Path, bundle: &Bundle, state: &State) -> Result<Contract, Error> {
    let branch = checkpoint::current_branch(repo)?
        .ok_or_else(|| Error::TaskUsage("run needs a feature branch".into()))?;
    if !state.execution.as_ref().is_some_and(|t| t.branch == branch) {
        return Err(Error::TaskIllegalTransition(
            "switch to the approved feature branch".into(),
        ));
    }
    Ok(Contract {
        repo: repo.to_owned(),
        bundle: bundle.dir().to_owned(),
        id: state.id.clone(),
        plan: state
            .plan_hash
            .clone()
            .ok_or_else(|| Error::task_internal("missing plan hash"))?,
        branch,
    })
}

impl Record {
    fn reconcile(
        &mut self,
        bundle: &Bundle,
        state: &State,
        approved: Contract,
        explicit: bool,
    ) -> Result<(), Error> {
        let terms = supervised::execution(state)?;
        if self.approved.repo != approved.repo
            || self.approved.bundle != bundle.dir()
            || self.approved.id != approved.id
            || self.approved.branch != approved.branch
            || self.host != terms.host
            || self.remaining > self.budget
            || self.budget > terms.budget
            || self.recover && !terms.launch
        {
            return Err(Error::TaskIllegalTransition(
                "runner registration conflicts with approval".into(),
            ));
        }
        if self.approved.plan != approved.plan {
            let mut old = state.clone();
            let old_terms = old
                .execution
                .as_mut()
                .ok_or_else(|| Error::task_internal("missing execution terms"))?;
            old_terms.budget = self.budget;
            old_terms.limits = self.limits;
            old_terms.models = self.models.clone();
            old_terms.web_research = self.web_research;
            let plan =
                fs::read_to_string(bundle.dir().join("plan.md")).map_err(Error::task_internal)?;
            let revised = lifecycle::supervised_hash(bundle, &old, &plan)? != self.approved.plan;
            if (!explicit && self.renewal.as_ref() != Some(&approved.plan))
                || (revised && self.committing.is_some())
            {
                return Err(Error::TaskIllegalTransition(
                    "reapproved task needs an explicit run with no unfinished checkpoint".into(),
                ));
            }
            let increase = terms.budget - self.budget;
            self.remaining += increase.saturating_sub(self.debt);
            self.debt = self.debt.saturating_sub(increase);
            self.budget = terms.budget;
            self.limits = terms.limits;
            self.models = terms.models.clone();
            self.web_research = terms.web_research;
            self.approved = approved;
            if revised {
                self.task = None;
                self.feedback = None;
            }
            self.recover = terms.launch;
        }

        Ok(())
    }

    fn new(approved: Contract, state: &State, path: String) -> Result<Self, Error> {
        let repo = &approved.repo;
        let terms = state
            .execution
            .as_ref()
            .ok_or_else(|| Error::task_internal("missing execution terms"))?;
        let host = terms.host.clone();
        let executable = format!("{host}{}", std::env::consts::EXE_SUFFIX);
        let binary = std::env::split_paths(&path)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(&executable))
            .find(|p| p.is_file() && p.canonicalize().is_ok_and(|c| !c.starts_with(repo)))
            .ok_or_else(|| Error::task_internal(format!("{host} not found on PATH")))?;
        let base = head(repo)?;
        require_clean_index(repo)?;
        if base == super::fingerprint::NO_HEAD
            || !changes(repo)?.is_empty()
            || state.tasks.iter().any(|t| t.status != TaskStatus::Pending)
        {
            return Err(Error::TaskUsage(
                "first run requires a clean branch with a commit and an unstarted plan".into(),
            ));
        }
        Ok(Self {
            tree: fingerprint(repo)?,
            approved,
            renewal: None,
            recover: terms.launch,
            host,
            binary,
            budget: terms.budget,
            limits: terms.limits,
            models: terms.models.clone(),
            web_research: terms.web_research,
            remaining: terms.budget,
            debt: 0,
            head: base.clone(),
            base,
            calls: 0,
            restarts: 0,
            stage: Stage::Build,
            task: None,
            committing: None,
            intent: None,
            feedback: None,
            worker: None,
            fixes: 0,
            calls_before_step: 0,
            pending: false,
            notified: false,
            sessions: vec![],
            findings: None,
            failure: None,
            repeats: 0,
            held: false,
        })
    }
}

pub fn run(
    call: &mut Call,
    home: Option<String>,
    path: Option<String>,
    mut options: Options,
) -> Result<Output, Error> {
    let dir = call
        .bundle
        .ok_or_else(|| Error::TaskUsage("run requires --bundle".into()))?;
    let sessions = std::mem::take(&mut options.sessions);
    let mut job = Job::open(
        call.cwd,
        dir,
        &registry(home)?,
        Some((options, path.unwrap_or_default())),
    )?;
    if job.data.pending {
        execution::ensure_exited(&job.file.with_extension("pid"))?;
    }
    lifecycle::claim(call, &sessions)?;
    let result = job.drive(call.warn)?;
    job.data.recover = false;
    job.save()?;
    Ok(result)
}

fn notify(data: &Record, phase: Phase) -> Result<(), Error> {
    let status = match phase {
        Phase::AwaitingPushApproval => "Review and approve push",
        Phase::Blocked => "Task blocked. Check task status",
        _ => return Ok(()),
    };
    let message = format!("{status} — {} @ {}", data.approved.branch, data.head);
    let out = std::process::Command::new("/usr/bin/osascript")
        .args([
            "-e",
            "on run argv\ndisplay notification (item 1 of argv) with title \"Exuno\"\nend run",
            "--",
            &message,
        ])
        .output()
        .map_err(Error::task_internal)?;
    if !out.status.success() {
        return Err(Error::task_internal("could not send task notification"));
    }
    Ok(())
}

fn resume_job(
    root: &Path,
    path: &Path,
    warn: &mut dyn Write,
    service: bool,
) -> Result<bool, Error> {
    let data = read(path)?;
    let contract = &data.approved;
    let dir = &contract.bundle;
    if !data.recover || !dir.is_dir() {
        return Ok(false);
    }
    let bundle = Bundle::at(dir.clone());
    let phase = bundle.load()?.phase;
    if service && matches!(phase, Phase::AwaitingPushApproval | Phase::Blocked) {
        let _guard = lock(&root.join(identity(&contract.repo)).with_extension("lock"))?;
        let mut fresh = read(path)?;
        if fresh.approved == data.approved
            && fresh.recover
            && bundle.load()?.phase == phase
            && !fresh.notified
        {
            notify(&fresh, phase)?;
            fresh.notified = true;
            if phase == Phase::AwaitingPushApproval {
                fresh.recover = false;
            }
            write_beside(
                path,
                &serde_json::to_vec_pretty(&fresh).map_err(Error::task_internal)?,
            )?;
        }
        return Ok(false);
    }
    if !matches!(phase, Phase::Executing | Phase::Finalizing) {
        return Ok(false);
    }
    let mut job = Job::open(&contract.repo, dir, root, None)?;
    if job.file != path || !job.data.recover {
        return Ok(false);
    }
    job.state()?;
    let result = job.drive(warn);
    if !matches!(result, Err(Error::TaskLockBusy { .. })) {
        let phase = job.bundle.load()?.phase;
        if service {
            notify(&job.data, phase)?;
            job.data.notified = true;
        }
        if phase == Phase::AwaitingPushApproval {
            job.data.recover = false;
        }
        job.save()?;
    }
    result?;
    Ok(true)
}

pub fn recover(home: Option<String>, warn: &mut dyn Write, service: bool) -> Result<Output, Error> {
    let root = registry(home)?;
    let mut count = 0;
    let mut failed = false;
    if root.try_exists().map_err(Error::task_internal)? {
        for entry in fs::read_dir(&root).map_err(Error::task_internal)? {
            let path = entry.map_err(Error::task_internal)?.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            match resume_job(&root, &path, warn, service) {
                Ok(true) => count += 1,
                Ok(false) | Err(Error::TaskLockBusy { .. }) => (),
                Err(error) => {
                    super::warn(warn, &error.to_string());
                    failed = true;
                }
            }
        }
    }
    if failed {
        return Err(Error::task_internal(
            "one or more supervised tasks could not resume",
        ));
    }
    Ok(outcome(format!("recovered {count} tasks")))
}
