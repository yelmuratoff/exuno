//! `checkpoint`: commit the named paths for a finished task and record the commit on the bundle.

use std::fs;
use std::path::{Component, Path, PathBuf};

use serde_json::json;

use crate::error::Error;
use crate::paths::DiskText;
use crate::task::bundle::{Bundle, repo_root};
use crate::task::fingerprint::{git, head};
use crate::task::lifecycle::{journal, load_guarded, target};
use crate::task::phase::Command as PhaseCommand;
use crate::task::state::{State, TaskStatus};
use crate::task::{Call, Output, warn};

const BUNDLES_DIR: &str = ".agent-work";
const PROTECTED_BRANCHES: [&str; 2] = ["main", "master"];
const NO_CHANGES: &str = "no changes";

fn lexical(base: &Path, raw: &Path) -> Option<PathBuf> {
    let mut parts: Vec<Component> = Vec::new();
    let joined = base.join(raw);
    for component in joined.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !matches!(parts.last(), Some(Component::Normal(_))) {
                    return None;
                }
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    Some(parts.iter().collect())
}

/// The path relative to the repository root, or a usage error when it names
/// the root itself, lies outside it, or sits under `.agent-work/`.
fn repo_relative(root: &Path, raw: &Path) -> Result<String, Error> {
    let outside = || {
        Error::TaskUsage(format!(
            "path {} lies outside the repository {}",
            raw.disk_text(),
            root.disk_text()
        ))
    };
    let normal = lexical(root, raw).ok_or_else(outside)?;
    let relative = normal
        .strip_prefix(root)
        .map(Path::to_path_buf)
        .or_else(|_| {
            let real = normal.canonicalize().map_err(|_| ())?;
            Path::new(&real.disk_text())
                .strip_prefix(root)
                .map(Path::to_path_buf)
                .map_err(|_| ())
        })
        .map_err(|()| outside())?;
    if relative.as_os_str().is_empty() {
        return Err(Error::TaskUsage(
            "name files or subdirectories; the repository root would also stage .agent-work/"
                .to_owned(),
        ));
    }
    if relative.starts_with(BUNDLES_DIR) {
        return Err(Error::TaskUsage(format!(
            "path {} is under {BUNDLES_DIR}/, which is never committed",
            raw.disk_text()
        )));
    }
    if relative.to_str().is_none() {
        return Err(Error::TaskUsage(format!(
            "path {} is not valid UTF-8",
            raw.disk_text()
        )));
    }
    Ok(relative.disk_text())
}

fn staged_changes(root: &Path, paths: &[String]) -> Result<bool, Error> {
    let mut args = vec![
        "--literal-pathspecs",
        "diff",
        "--cached",
        "--quiet",
        "--no-ext-diff",
        "--",
    ];
    args.extend(paths.iter().map(String::as_str));
    let output = git(root, &args, None)?;
    match output.status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => Err(git_failure("diff", &output, "")),
    }
}

/// Whether `checkpoint` refuses to commit on `branch`.
pub(super) fn is_protected(branch: &str) -> bool {
    PROTECTED_BRANCHES.contains(&branch)
}

pub(crate) fn current_branch(root: &Path) -> Result<Option<String>, Error> {
    let output = git(root, &["symbolic-ref", "-q", "HEAD"], None)?;
    if !output.status.success() {
        return Ok(None);
    }
    let name = String::from_utf8_lossy(&output.stdout);
    let name = name.trim();
    Ok(Some(
        name.strip_prefix("refs/heads/").unwrap_or(name).to_owned(),
    ))
}

pub(super) fn git_failure(action: &str, output: &std::process::Output, hint: &str) -> Error {
    let mut text = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    let out = String::from_utf8_lossy(&output.stdout);
    if !out.trim().is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(out.trim());
    }
    Error::TaskInternal(format!("git {action} failed: {text}{hint}"))
}

/// Commits exactly `paths` (relative to the repository root, or absolute) as
/// task `id`'s checkpoint and records the new `HEAD` on the task. Other staged
/// content stays staged and out of the commit. When `paths` hold no staged or
/// unstaged change, makes no commit and records the current `HEAD` instead.
pub fn checkpoint(
    call: &mut Call,
    id: &str,
    message: &str,
    paths: &[PathBuf],
) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    target(&state, PhaseCommand::Checkpoint)?;
    if state.supervised() && state.phase == super::state::Phase::AwaitingPushApproval {
        return Err(Error::TaskIllegalTransition(
            "the branch has already been finalized".to_owned(),
        ));
    }
    let Some(task) = state.tasks.iter().find(|task| task.id == id) else {
        return Err(Error::TaskUsage(format!("no task {id} in this bundle")));
    };
    if task.status != TaskStatus::Done {
        return Err(Error::TaskUsage(format!(
            "task {id} is not done; run `exuno task done {id}` first"
        )));
    }
    if message.trim().is_empty() {
        return Err(Error::TaskUsage("--message must not be empty".to_owned()));
    }
    if paths.is_empty() {
        return Err(Error::TaskUsage(
            "--paths needs at least one path".to_owned(),
        ));
    }
    let root = repo_root(bundle.dir())?;
    let relative = paths
        .iter()
        .map(|path| repo_relative(&root, path))
        .collect::<Result<Vec<_>, _>>()?;

    match current_branch(&root)? {
        None => {
            return Err(Error::TaskIllegalTransition(
                "HEAD is detached; switch to a feature branch before checkpointing".to_owned(),
            ));
        }
        Some(branch) if is_protected(&branch) => {
            return Err(Error::TaskIllegalTransition(format!(
                "refusing to commit on {branch}; switch to a feature branch before checkpointing"
            )));
        }
        Some(branch)
            if state.supervised() && super::supervised::execution(&state)?.branch != branch =>
        {
            return Err(Error::TaskIllegalTransition(
                "checkpoint requires the approved branch".into(),
            ));
        }
        Some(_) => {}
    }

    stage(&root, &relative)?;
    let changed = staged_changes(&root, &relative)?;
    if changed {
        commit_index(&root, message, Some(&relative))?;
    }
    let sha = head(&root)?;
    Checkpoint {
        id,
        sha: &sha,
        paths: &relative,
        changed,
    }
    .record(&bundle, &state)?;
    let mut data = json!({ "task": id, "commit": sha, "paths": relative });
    if !changed {
        data["result"] = json!(NO_CHANGES);
        warn(
            call.warn,
            &format!("{NO_CHANGES} in the named paths; recorded HEAD {sha}"),
        );
    }
    Ok(Output {
        kind: "checkpoint",
        data,
        text: sha,
        code: 0,
    })
}

pub(super) fn stage(root: &Path, relative: &[String]) -> Result<(), Error> {
    let mut add = vec!["--literal-pathspecs", "add", "-A", "--"];
    add.extend(relative.iter().map(String::as_str));
    let added = git(root, &add, None)?;
    if !added.status.success() {
        return Err(git_failure("add", &added, ""));
    }
    Ok(())
}

/// The subject a supervised checkpoint of task `id` commits under.
pub(super) fn subject(id: &str, title: &str) -> String {
    match title.trim() {
        "" => format!("Task {id}"),
        title => title.to_owned(),
    }
}

/// The exit code of `git <command>` for a command this Git does not have.
const GIT_UNKNOWN_COMMAND: i32 = 1;

/// Runs the repository's `commit-msg` hook on `subject`, written to a scratch
/// file in `dir`, and returns why it refuses the subject or would rewrite it.
/// Git before 2.36 has no `git hook`, so there the subject goes unchecked.
pub(super) fn hook_refusal(
    root: &Path,
    dir: &Path,
    subject: &str,
) -> Result<Option<String>, Error> {
    let scratch = dir.join(format!("commit-msg-check.{}", std::process::id()));
    let written = format!("{subject}\n");
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&scratch)
        .and_then(|mut file| std::io::Write::write_all(&mut file, written.as_bytes()))
        .map_err(Error::task_internal)?;
    let path = scratch.to_string_lossy();
    let ran = git(
        root,
        &["hook", "run", "--ignore-missing", "commit-msg", "--", &path],
        None,
    );
    let after = fs::read_to_string(&scratch).ok();
    match fs::remove_file(&scratch) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => {
            return Err(Error::task_internal(error));
        }
        _ => {}
    }
    let ran = ran?;
    if ran.status.success() {
        return Ok(match after {
            None => Some(
                "the hook removes the message file, so git commit could not read the subject"
                    .into(),
            ),
            Some(text) if text.trim() != written.trim() => Some(format!(
                "the hook rewrites the message to \"{}\", and a supervised checkpoint commits its subject unchanged",
                text.trim()
            )),
            Some(_) => None,
        });
    }
    if git(root, &["hook", "-h"], None)?.status.code() == Some(GIT_UNKNOWN_COMMAND) {
        return Ok(None);
    }
    let mut said = String::from_utf8_lossy(&ran.stderr).trim().to_owned();
    let out = String::from_utf8_lossy(&ran.stdout);
    if !out.trim().is_empty() {
        if !said.is_empty() {
            said.push('\n');
        }
        said.push_str(out.trim());
    }
    if said.is_empty() {
        said = format!("the hook exited with {}", ran.status);
    }
    Ok(Some(said))
}

pub(super) fn commit_index(
    root: &Path,
    message: &str,
    only: Option<&[String]>,
) -> Result<(), Error> {
    let mut commit = vec!["--literal-pathspecs", "commit", "-m", message.trim()];
    if let Some(relative) = only {
        commit.extend(["--only", "--"]);
        commit.extend(relative.iter().map(String::as_str));
    }
    let committed = git(root, &commit, None)?;
    if !committed.status.success() {
        let hint = only.map_or_else(String::new, |relative| {
            format!(
                "\nthe named paths remain staged; unstage them with `git restore --staged -- {}`",
                relative.join(" ")
            )
        });
        return Err(git_failure("commit", &committed, &hint));
    }
    Ok(())
}

pub(super) struct Checkpoint<'a> {
    pub id: &'a str,
    pub sha: &'a str,
    pub paths: &'a [String],
    pub changed: bool,
}

impl Checkpoint<'_> {
    pub(super) fn record(&self, bundle: &Bundle, current: &State) -> Result<(), Error> {
        let mut detail = json!({ "sha": self.sha, "paths": self.paths });
        if !self.changed {
            detail["result"] = json!(NO_CHANGES);
        }

        let mut next = current.clone();
        if current.supervised() {
            next.review = None;
            next.last_verify = None;
        }
        let entry = next
            .tasks
            .iter_mut()
            .find(|entry| entry.id == self.id)
            .ok_or_else(|| Error::task_internal("missing checkpoint task"))?;
        entry.commit = Some(self.sha.to_owned());
        bundle.commit(
            current.version,
            next,
            journal(
                PhaseCommand::Checkpoint.name(),
                current.phase,
                current.phase,
                Some(self.id.to_owned()),
                detail,
            ),
        )?;
        Ok(())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn the_hook_check_never_writes_through_a_planted_link() {
        let temp = tempfile::tempdir().unwrap();
        let repo = temp.path().join("repo");
        fs::create_dir(&repo).unwrap();
        assert!(git(&repo, &["init", "-q"], None).unwrap().status.success());
        let target = temp.path().join("target");
        fs::write(&target, "keep\n").unwrap();
        let link = repo.join(format!("commit-msg-check.{}", std::process::id()));
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(hook_refusal(&repo, &repo, "Add one").is_err());
        assert_eq!(fs::read_to_string(&target).unwrap(), "keep\n");
    }
}
