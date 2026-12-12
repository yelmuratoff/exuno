use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use crate::transaction::manifest::sha256_hex;
use serde_json::{Value, json};

use super::bundle::{Bundle, repo_root};
use super::fingerprint::{fingerprint, git, head};
use super::state::{Phase, SUPERVISED_SCHEMA, State, TaskStatus};
use super::{Call, Output, checkpoint, child, lifecycle, supervised, verify};
use crate::Error;
use crate::cli::task::Env;
use crate::engine::staging::write_beside;

mod execution;

const MAX_RESTARTS: u64 = 3;
const MAX_CALLS: u64 = 100;
const TIMEOUT: u64 = 1200;

fn registry(env: &Env) -> Result<PathBuf, Error> {
    let home = (env.home)().ok_or_else(|| Error::task_internal("missing home"))?;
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

fn read(path: &Path) -> Result<Value, Error> {
    let bytes = fs::read(path).map_err(Error::task_internal)?;
    serde_json::from_slice(&bytes).map_err(Error::task_internal)
}

fn required<'a>(v: &'a Value, key: &str) -> Result<&'a str, Error> {
    v[key]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Error::task_internal(format!("missing runner field {key}")))
}

fn branch(repo: &Path) -> Result<String, Error> {
    let out = git(repo, &["symbolic-ref", "--short", "HEAD"], None)?;
    let name = String::from_utf8_lossy(&out.stdout).trim().to_owned();
    if !out.status.success() || matches!(name.as_str(), "" | "main" | "master") {
        return Err(Error::TaskUsage("run requires a feature branch".into()));
    }
    Ok(name)
}

fn changes(repo: &Path) -> Result<Vec<PathBuf>, Error> {
    let mut paths = Vec::new();
    for args in [
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            "HEAD",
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

struct Job {
    repo: PathBuf,
    bundle: Bundle,
    file: PathBuf,
    data: Value,
    _lock: File,
}

impl Job {
    fn open(repo: &Path, dir: &Path, root: &Path) -> Result<Self, Error> {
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
        let data = if file.try_exists().map_err(Error::task_internal)? {
            read(&file)?
        } else {
            Value::Null
        };
        Ok(Self {
            repo,
            bundle: Bundle::at(dir),
            file,
            data,
            _lock: guard,
        })
    }

    fn save(&self) -> Result<(), Error> {
        write_beside(
            &self.file,
            &serde_json::to_vec_pretty(&self.data).map_err(Error::task_internal)?,
        )
    }

    fn contract(&self, state: &State) -> Result<Value, Error> {
        let spec =
            fs::read_to_string(self.bundle.dir().join("spec.md")).map_err(Error::task_internal)?;
        Ok(
            json!({"repo":self.repo,"bundle":self.bundle.dir(),"id":state.id,"plan":state.plan_hash,
            "spec":sha256_hex(spec.as_bytes()),"verify":state.verify_command,"branch":branch(&self.repo)?}),
        )
    }

    fn state(&self) -> Result<State, Error> {
        let state = lifecycle::load_guarded(&self.bundle)?.into_ready()?;
        if state.schema_version != SUPERVISED_SCHEMA
            || state.plan_hash.is_none()
            || !matches!(state.phase, Phase::Executing | Phase::Finalizing)
        {
            return Err(Error::TaskIllegalTransition(
                "run requires an approved supervised task in executing or finalizing".into(),
            ));
        }
        if !self.data.is_null() && self.contract(&state)? != self.data["approved"] {
            return Err(Error::TaskIllegalTransition(
                "runner approval no longer matches branch, spec, plan or verify".into(),
            ));
        }
        Ok(state)
    }

    fn configure(
        &mut self,
        env: &Env,
        host: Option<String>,
        cents: Option<u32>,
        launch: bool,
    ) -> Result<(), Error> {
        if !self.data.is_null()
            && host.as_deref() == self.data["host"].as_str()
            && cents.is_some_and(|c| self.data["budget"] == c)
        {
            let current = lifecycle::load_guarded(&self.bundle)?.into_ready()?;
            if self.data["approved"]["plan"].as_str() != current.plan_hash.as_deref()
                && current.plan_hash.is_some()
            {
                let approved = self.contract(&current)?;
                for key in ["plan", "spec", "verify"] {
                    self.data["approved"][key] = approved[key].clone();
                }
                self.state()?;
                self.data["task"] = Value::Null;
                self.data["feedback"] = Value::Null;
                self.save()?;
            }
        }
        let state = self.state()?;
        if !self.data.is_null() {
            if host.is_some_and(|h| h != self.data["host"])
                || cents.is_some_and(|c| self.data["budget"] != c)
            {
                return Err(Error::TaskUsage(
                    "cannot replace an approved host or reset the budget".into(),
                ));
            }
            if launch {
                self.data["recover"] = json!(true);
                self.save()?;
            }
            return Ok(());
        }
        let (host,budget)=match (host.as_deref(),cents){
            (Some("claude"),Some(n @ 1..))=>("claude",n),
            (Some("codex"),Some(0))=>("codex",0),
            _=>return Err(Error::TaskUsage("first run needs --host claude --budget-cents <positive> or --host codex --budget-cents 0 for subscription use only".into())),
        };
        let path = (env.var)("PATH").unwrap_or_default();
        let executable = format!("{host}{}", std::env::consts::EXE_SUFFIX);
        let binary = std::env::split_paths(&path)
            .filter(|p| p.is_absolute())
            .map(|p| p.join(&executable))
            .find(|p| p.is_file() && !p.starts_with(&self.repo))
            .ok_or_else(|| Error::task_internal(format!("{host} not found on PATH")))?;
        let base = head(&self.repo)?;
        if base == super::fingerprint::NO_HEAD
            || !changes(&self.repo)?.is_empty()
            || state.tasks.iter().any(|t| t.status != TaskStatus::Pending)
        {
            return Err(Error::TaskUsage(
                "first run requires a clean branch with a commit and an unstarted plan".into(),
            ));
        }
        self.data = json!({"approved":self.contract(&state)?,"recover":launch,"host":host,"binary":binary,
            "budget":budget,"remaining":budget,"base":base,"head":base,"calls":0,"restarts":0,"stage":"build","tree":fingerprint(&self.repo)?});
        self.save()
    }

    fn drive(&mut self, warn: &mut dyn Write) -> Result<Output, Error> {
        let repo = self.repo.clone();
        let dir = self.bundle.dir().to_owned();
        let mut call = Call {
            cwd: &repo,
            bundle: Some(&dir),
            warn,
        };
        let result = self.execute(&mut call);
        if let Err(ref error) = result
            && !matches!(error, Error::TaskLockBusy { .. })
            && matches!(
                self.bundle.load()?.phase,
                Phase::Executing | Phase::Finalizing
            )
        {
            lifecycle::block(&mut call, &error.to_string())?;
        }
        result
    }
}

pub fn run(
    call: &mut Call,
    env: &Env,
    host: Option<String>,
    cents: Option<u32>,
    launch: bool,
) -> Result<Output, Error> {
    if launch && !cfg!(target_os = "macos") {
        return Err(Error::TaskUsage("--launch-agent requires macOS".into()));
    }
    let path = call
        .bundle
        .ok_or_else(|| Error::TaskUsage("run requires --bundle".into()))?;
    let mut job = Job::open(call.cwd, path, &registry(env)?)?;
    job.configure(env, host, cents, launch)?;
    job.drive(call.warn)
}

fn resume_job(root: &Path, path: &Path, warn: &mut dyn Write) -> Result<bool, Error> {
    let data = read(path)?;
    if data["recover"] != true {
        return Ok(false);
    }
    let contract = &data["approved"];
    let repo = Path::new(required(contract, "repo")?);
    let dir = Path::new(required(contract, "bundle")?);
    if !dir.is_dir() {
        return Ok(false);
    }
    let mut job = Job::open(repo, dir, root)?;
    if job.file != path
        || job.data["recover"] != true
        || !matches!(
            job.bundle.load()?.phase,
            Phase::Executing | Phase::Finalizing
        )
    {
        return Ok(false);
    }
    job.state()?;
    job.drive(warn)?;
    Ok(true)
}

pub fn recover(env: &Env, warn: &mut dyn Write) -> Result<Output, Error> {
    let root = registry(env)?;
    let mut count = 0;
    let mut failed = false;
    if root.try_exists().map_err(Error::task_internal)? {
        for entry in fs::read_dir(&root).map_err(Error::task_internal)? {
            let path = entry.map_err(Error::task_internal)?.path();
            if path.extension().is_none_or(|x| x != "json") {
                continue;
            }
            match resume_job(&root, &path, warn) {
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
