use super::*;

#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Intent {
    parent: String,
    tree: String,
    index: String,
    paths: Vec<String>,
    message: String,
}

fn mismatch() -> Error {
    Error::task_internal("checkpoint no longer matches the reviewed tree or Git history")
}

fn index_tree(repo: &Path) -> Result<String, Error> {
    let out = git(repo, &["write-tree"], None)?;
    if !out.status.success() {
        return Err(checkpoint::git_failure("write-tree", &out, ""));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

impl Job {
    fn worktree(&self, parent: &str, paths: &[String]) -> Result<String, Error> {
        let index = self.file.with_extension("index");
        let run = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .current_dir(&self.repo)
                .env("GIT_INDEX_FILE", &index)
                .args(args)
                .output()
                .map_err(Error::task_internal)?;
            if !out.status.success() {
                return Err(checkpoint::git_failure(args[0], &out, ""));
            }
            Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
        };
        run(&["read-tree", parent])?;
        let mut add = vec!["--literal-pathspecs", "add", "-A", "--"];
        add.extend(paths.iter().map(String::as_str));
        run(&add)?;
        let tree = run(&["write-tree"])?;
        fs::remove_file(index).map_err(Error::task_internal)?;
        Ok(tree)
    }

    fn paths(&self) -> Result<Vec<String>, Error> {
        let mut paths: Vec<_> = changes(&self.repo)?
            .into_iter()
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        paths.sort();
        Ok(paths)
    }

    pub(super) fn commit(&mut self, _call: &mut Call, id: &str, title: &str) -> Result<(), Error> {
        let paths = self.paths()?;
        if paths.is_empty()
            || self.data.head != head(&self.repo)?
            || self.data.tree != fingerprint(&self.repo)?
        {
            return Err(mismatch());
        }
        require_clean_index(&self.repo)?;
        let parent = self.data.head.clone();
        let tree = self.worktree(&parent, &paths)?;
        if self.data.tree != fingerprint(&self.repo)? {
            return Err(mismatch());
        }
        self.data.intent = Some(Intent {
            parent,
            tree,
            index: index_tree(&self.repo)?,
            paths,
            message: title.trim().to_owned(),
        });
        self.data.committing = Some(id.to_owned());
        self.save()?;
        self.recover_commit(&self.state()?)
    }

    pub(super) fn recover_commit(&mut self, state: &State) -> Result<(), Error> {
        let id = self.data.committing.as_deref().ok_or_else(mismatch)?;
        let intent = self.data.intent.as_ref().ok_or_else(mismatch)?;
        let task = state
            .tasks
            .iter()
            .find(|t| t.id == id && t.status == TaskStatus::Done)
            .ok_or_else(mismatch)?;
        if intent.parent != self.data.head || intent.paths.is_empty() {
            return Err(mismatch());
        }
        let message = if intent.message.is_empty() {
            format!("Task {id}")
        } else {
            intent.message.clone()
        };
        if head(&self.repo)? == intent.parent {
            if self.paths()? != intent.paths
                || self.worktree(&intent.parent, &intent.paths)? != intent.tree
            {
                return Err(mismatch());
            }
            let index = index_tree(&self.repo)?;
            if index != intent.tree {
                if index != intent.index {
                    return Err(mismatch());
                }
                require_clean_index(&self.repo)?;
                checkpoint::stage(&self.repo, &intent.paths)?;
            }
            if index_tree(&self.repo)? != intent.tree
                || head(&self.repo)? != intent.parent
                || self.state()?.version != state.version
            {
                return Err(mismatch());
            }
            checkpoint::commit_index(&self.repo, &message, None)?;
        }
        let current = head(&self.repo)?;
        let out = git(
            &self.repo,
            &[
                "show",
                "-s",
                "--no-show-signature",
                "--no-notes",
                "--format=%P%n%T%n%B",
                &current,
            ],
            None,
        )?;
        let expected = format!("{}\n{}\n{message}", intent.parent, intent.tree);
        if !out.status.success()
            || String::from_utf8_lossy(&out.stdout).trim() != expected
            || !changes(&self.repo)?.is_empty()
            || index_tree(&self.repo)? != intent.tree
            || self.state()?.version != state.version
            || head(&self.repo)? != current
        {
            return Err(mismatch());
        }
        if task.commit.as_deref() != Some(&current) {
            checkpoint::Checkpoint {
                id,
                sha: &current,
                paths: &intent.paths,
                changed: true,
            }
            .record(&self.bundle, state)?;
        }
        write_beside(
            &self.bundle.dir().join("handoff.md"),
            format!(
                "Checkpoint {id} at {current}. Resume with exuno task run --bundle \"{}\".\n",
                self.bundle.dir().display()
            )
            .as_bytes(),
        )?;
        self.data.head = current;
        self.data.tree = fingerprint(&self.repo)?;
        self.data.committing = None;
        self.data.intent = None;
        self.save()
    }
}
