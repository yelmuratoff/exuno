//! A bundle directory under `.agent-work/`: where `state.json` is read and,
//! through the versioned, locked commit, the only place it is written.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread::sleep;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::error::Error;
use crate::paths::DiskText;
use crate::task::Call;
use crate::task::clock;
use crate::task::state::{JournalEntry, SCHEMA_VERSION, SUPERVISED_SCHEMA, State};

const LOCK_BUDGET: Duration = Duration::from_secs(2);
const LOCK_POLL: Duration = Duration::from_millis(10);

/// An exclusive advisory lock on `state.lock`, released when dropped or when the
/// process dies. The file itself is never deleted.
struct Lock {
    _file: File,
}

impl Lock {
    fn acquire(path: PathBuf) -> Result<Lock, Error> {
        Lock::acquire_within(path, LOCK_BUDGET)
    }

    fn acquire_within(path: PathBuf, budget: Duration) -> Result<Lock, Error> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(&path)
            .map_err(Error::task_internal)?;
        let started = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Lock { _file: file }),
                Err(TryLockError::WouldBlock) => {
                    if started.elapsed() >= budget {
                        return Err(Error::TaskLockBusy {
                            path: path.disk_text(),
                        });
                    }
                    sleep(LOCK_POLL);
                }
                Err(TryLockError::Error(err)) => return Err(Error::task_internal(err)),
            }
        }
    }
}

/// The git top-level directory containing `cwd`.
pub fn repo_root(cwd: &Path) -> Result<PathBuf, Error> {
    let output = Command::new("git")
        .arg("-C")
        .arg(cwd)
        .args(["rev-parse", "--show-toplevel"])
        .output()
        .map_err(Error::task_internal)?;
    if !output.status.success() {
        return Err(Error::TaskNoBundle(format!(
            "{} is not inside a git repository",
            cwd.disk_text()
        )));
    }
    let root = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    Ok(PathBuf::from(root))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bundle {
    dir: PathBuf,
}

impl Bundle {
    pub fn at(dir: impl Into<PathBuf>) -> Bundle {
        Bundle { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn state_path(&self) -> PathBuf {
        self.dir.join("state.json")
    }

    fn last_active_path(&self) -> PathBuf {
        self.dir.join(".last-active")
    }

    /// The explicit bundle when given, otherwise the newest active bundle of the
    /// repository containing `call.cwd`.
    pub fn resolve(call: &mut Call) -> Result<Bundle, Error> {
        if let Some(dir) = call.bundle {
            let bundle = Bundle::at(dir);
            if !bundle.state_path().is_file() {
                return Err(Error::TaskNoBundle(format!(
                    "{} has no state.json",
                    dir.disk_text()
                )));
            }
            return Ok(bundle);
        }
        Bundle::active(call.cwd, call.warn)?
            .into_iter()
            .next()
            .ok_or_else(|| {
                Error::TaskNoBundle(format!("no active bundle under {}", call.cwd.disk_text()))
            })
    }

    /// Every bundle of the repository containing `cwd` whose phase is not terminal,
    /// newest `.last-active` first. A bundle whose state is corrupt or has an
    /// unsupported schema version is skipped with a line on `warn`; any other
    /// read failure is returned.
    pub fn active(cwd: &Path, warn: &mut dyn Write) -> Result<Vec<Bundle>, Error> {
        let work = repo_root(cwd)?.join(".agent-work");
        let entries = match fs::read_dir(&work) {
            Ok(entries) => entries,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(Error::task_internal(err)),
        };
        let mut found: Vec<(SystemTime, Bundle)> = Vec::new();
        for entry in entries {
            let bundle = Bundle::at(entry.map_err(Error::task_internal)?.path());
            if !bundle.state_path().is_file() {
                continue;
            }
            match bundle.load() {
                Ok(state) if state.phase.is_terminal() => continue,
                Ok(_) => {}
                Err(
                    err @ (Error::TaskCorruptState { .. } | Error::TaskUnsupportedSchema { .. }),
                ) => {
                    crate::task::warn(
                        warn,
                        &format!("warning: skipping {}: {err}", bundle.dir().disk_text()),
                    );
                    continue;
                }
                Err(err) => return Err(err),
            }
            found.push((bundle.last_active(), bundle));
        }
        found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.dir.cmp(&a.1.dir)));
        Ok(found.into_iter().map(|(_, bundle)| bundle).collect())
    }

    fn last_active(&self) -> SystemTime {
        fs::metadata(self.last_active_path())
            .and_then(|meta| meta.modified())
            .unwrap_or(UNIX_EPOCH)
    }

    pub fn load(&self) -> Result<State, Error> {
        let path = self.state_path();
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == ErrorKind::NotFound => {
                return Err(Error::TaskNoBundle(format!(
                    "{} not found",
                    path.disk_text()
                )));
            }
            Err(err) => return Err(Error::task_internal(err)),
        };
        let value: serde_json::Value =
            serde_json::from_str(&text).map_err(|err| Error::TaskCorruptState {
                path: path.disk_text(),
                reason: err.to_string(),
            })?;
        match value.get("schema_version").and_then(|v| v.as_u64()) {
            Some(found)
                if ![u64::from(SCHEMA_VERSION), u64::from(SUPERVISED_SCHEMA)].contains(&found) =>
            {
                return Err(Error::TaskUnsupportedSchema {
                    path: path.disk_text(),
                    found,
                    supported: SUPERVISED_SCHEMA,
                });
            }
            _ => {}
        }
        State::from_json(&value).map_err(|reason| Error::TaskCorruptState {
            path: path.disk_text(),
            reason,
        })
    }

    pub fn touch_last_active(&self) -> Result<(), Error> {
        fs::write(
            self.last_active_path(),
            format!("{}\n", clock::rfc3339(clock::now_secs())),
        )
        .map_err(Error::task_internal)
    }

    /// Writes `next` as the new `state.json` and appends `journal` to `journal.jsonl`,
    /// both under `state.lock`. Fails with `Error::TaskStaleVersion` unless the stored
    /// version equals `expected_version`; a bundle without `state.json` counts as
    /// version 0. The written state carries `expected_version + 1` and a fresh
    /// `updated_at`.
    pub fn commit(
        &self,
        expected_version: u64,
        next: State,
        journal: JournalEntry,
    ) -> Result<(), Error> {
        self.commit_with(expected_version, next, journal, || Ok(()))
    }

    pub(super) fn commit_with(
        &self,
        expected_version: u64,
        mut next: State,
        journal: JournalEntry,
        before_write: impl FnOnce() -> Result<(), Error>,
    ) -> Result<(), Error> {
        fs::create_dir_all(&self.dir).map_err(Error::task_internal)?;
        let _lock = Lock::acquire(self.dir.join("state.lock"))?;
        let found = if self.state_path().is_file() {
            self.load()?.version
        } else {
            0
        };
        if found != expected_version {
            return Err(Error::TaskStaleVersion {
                expected: expected_version,
                found,
            });
        }
        before_write()?;
        let now = clock::rfc3339(clock::now_secs());
        next.version = expected_version + 1;
        next.updated_at = now.clone();

        let tmp = self.dir.join("state.json.tmp");
        let mut body = serde_json::to_string_pretty(&next).map_err(Error::task_internal)?;
        body.push('\n');
        let mut tmp_file = File::create(&tmp).map_err(Error::task_internal)?;
        tmp_file
            .write_all(body.as_bytes())
            .map_err(Error::task_internal)?;
        tmp_file.sync_all().map_err(Error::task_internal)?;
        drop(tmp_file);
        fs::rename(&tmp, self.state_path()).map_err(Error::task_internal)?;

        let mut journal_file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.dir.join("journal.jsonl"))
            .map_err(Error::task_internal)?;
        writeln!(journal_file, "{}", journal.line(&now)).map_err(Error::task_internal)?;

        self.touch_last_active()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task::lifecycle;
    use crate::task::state::Phase;
    use serde_json::json;

    fn repo() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let absent = std::env::temp_dir().join("agentsync-tests-absent-gitconfig");
        let status = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q", "-b", "main"])
            .env("GIT_CONFIG_GLOBAL", &absent)
            .env("GIT_CONFIG_SYSTEM", &absent)
            .status()
            .unwrap();
        assert!(status.success());
        dir
    }

    fn init_in(repo: &Path, slug: &str) -> Bundle {
        let mut warned = Vec::new();
        let mut call = Call {
            cwd: repo,
            bundle: None,
            warn: &mut warned,
        };
        Bundle::at(lifecycle::init(&mut call, slug, "true").unwrap().text)
    }

    fn touch(bundle: &Bundle, age: Duration) {
        File::options()
            .write(true)
            .open(bundle.last_active_path())
            .unwrap()
            .set_modified(SystemTime::now() - age)
            .unwrap();
    }

    fn entry(from: Option<Phase>, to: Phase) -> JournalEntry {
        JournalEntry {
            cmd: "test".to_owned(),
            from,
            to,
            task: None,
            detail: json!({}),
        }
    }

    fn planning_entry() -> JournalEntry {
        entry(None, Phase::Planning)
    }

    #[test]
    fn resolve_picks_newest_last_active_among_two_bundles() {
        let repo = repo();
        let first = init_in(repo.path(), "first");
        let second = init_in(repo.path(), "second");
        touch(&first, Duration::from_secs(10));
        touch(&second, Duration::from_secs(3600));

        let mut warned = Vec::new();
        let mut call = Call {
            cwd: repo.path(),
            bundle: None,
            warn: &mut warned,
        };
        let resolved = Bundle::resolve(&mut call).unwrap();
        assert_eq!(resolved.dir(), first.dir());
        assert_eq!(Bundle::active(repo.path(), &mut warned).unwrap().len(), 2);
    }

    #[test]
    fn held_lock_fails_commit_with_lock_busy_after_the_budget() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = Bundle::at(dir.path().join("b"));
        fs::create_dir_all(bundle.dir()).unwrap();
        let holder = File::create(bundle.dir().join("state.lock")).unwrap();
        holder.try_lock().unwrap();
        let started = Instant::now();
        let err = bundle
            .commit(0, State::new("abcd1234", "demo", "true"), planning_entry())
            .unwrap_err();
        assert_eq!(err.exit_code(), 4);
        let message = err.to_string();
        assert!(message.contains(&bundle.dir().join("state.lock").disk_text()));
        assert!(message.contains("another exuno task process is writing"));
        assert!(started.elapsed() >= LOCK_BUDGET);
        assert!(bundle.dir().join("state.lock").exists());
        assert!(!bundle.dir().join("state.json").exists());
    }

    #[test]
    fn leftover_lock_file_without_holder_does_not_block() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = Bundle::at(dir.path().join("b"));
        fs::create_dir_all(bundle.dir()).unwrap();
        let lock = bundle.dir().join("state.lock");
        fs::write(&lock, "pid=1\n").unwrap();

        let started = Instant::now();
        bundle
            .commit(0, State::new("abcd1234", "demo", "true"), planning_entry())
            .unwrap();
        assert!(started.elapsed() < LOCK_BUDGET);
        assert_eq!(bundle.load().unwrap().version, 1);
        assert!(lock.exists());
    }

    #[test]
    fn second_acquire_is_busy_until_the_holder_drops() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state.lock");
        let first = Lock::acquire_within(path.clone(), Duration::from_millis(100)).unwrap();

        let err = Lock::acquire_within(path.clone(), Duration::from_millis(100))
            .err()
            .unwrap();
        assert_eq!(err.exit_code(), 4);
        assert!(err.to_string().contains(&path.disk_text()));

        drop(first);
        Lock::acquire_within(path, Duration::from_millis(100)).unwrap();
    }

    #[test]
    fn concurrent_commits_with_the_same_version_have_exactly_one_winner() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = Bundle::at(dir.path().join("b"));
        bundle
            .commit(0, State::new("abcd1234", "demo", "true"), planning_entry())
            .unwrap();

        let outcomes: Vec<Result<(), Error>> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    scope.spawn(|| {
                        let mut next = bundle.load().unwrap();
                        next.phase = Phase::Blocked;
                        bundle.commit(1, next, planning_entry())
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        let wins = outcomes.iter().filter(|r| r.is_ok()).count();
        assert_eq!(wins, 1, "{outcomes:?}");
        assert!(
            outcomes
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|e| matches!(e, Error::TaskStaleVersion { .. }))
        );
        assert_eq!(bundle.load().unwrap().version, 2);
    }

    #[test]
    fn corrupt_bundle_is_skipped_by_active_but_errors_when_named() {
        let repo = repo();
        let healthy = init_in(repo.path(), "healthy");
        let broken = init_in(repo.path(), "broken");
        fs::write(broken.dir().join("state.json"), "{garbage").unwrap();

        let mut warned = Vec::new();
        let active = Bundle::active(repo.path(), &mut warned).unwrap();
        assert_eq!(active.len(), 1);
        assert_eq!(active[0].dir(), healthy.dir());
        assert_eq!(broken.load().unwrap_err().exit_code(), 1);
        let warned = String::from_utf8(warned).unwrap();
        assert!(warned.starts_with("warning: skipping "), "{warned}");
        assert!(warned.ends_with('\n'), "{warned}");
    }

    #[test]
    fn load_rejects_unknown_schema_version() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = Bundle::at(dir.path().join("b"));
        bundle
            .commit(0, State::new("abcd1234", "demo", "true"), planning_entry())
            .unwrap();
        let path = bundle.dir().join("state.json");
        let text = fs::read_to_string(&path).unwrap();
        fs::write(
            &path,
            text.replace("\"schema_version\": 1", "\"schema_version\": 99"),
        )
        .unwrap();

        let err = bundle.load().unwrap_err();
        assert_eq!(err.exit_code(), 1);
        let message = err.to_string();
        assert!(message.contains("99"), "{message}");
        assert!(message.contains("supported 2"), "{message}");
    }

    #[test]
    fn resolve_without_bundles_is_no_bundle() {
        let repo = repo();
        let mut warned = Vec::new();
        let mut call = Call {
            cwd: repo.path(),
            bundle: None,
            warn: &mut warned,
        };
        let err = Bundle::resolve(&mut call).unwrap_err();
        assert_eq!(err.exit_code(), 6);
    }

    #[test]
    fn done_bundles_are_not_active() {
        let repo = repo();
        let created = init_in(repo.path(), "finished");
        let mut state = created.load().unwrap();
        state.phase = Phase::Done;
        created
            .commit(1, state, entry(Some(Phase::Planning), Phase::Done))
            .unwrap();
        let mut warned = Vec::new();
        assert!(Bundle::active(repo.path(), &mut warned).unwrap().is_empty());
    }

    #[test]
    fn commit_with_stale_version_exits_4() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = Bundle::at(dir.path().join("b"));
        let state = State::new("abcd1234", "demo", "true");
        bundle
            .commit(0, state.clone(), entry(None, Phase::Planning))
            .unwrap();
        let loaded = bundle.load().unwrap();
        assert_eq!(loaded.version, 1);

        let mut next = loaded.clone();
        next.phase = Phase::AwaitingPlanApproval;
        bundle
            .commit(
                1,
                next.clone(),
                entry(Some(Phase::Planning), Phase::AwaitingPlanApproval),
            )
            .unwrap();

        let err = bundle
            .commit(
                1,
                next,
                entry(Some(Phase::Planning), Phase::AwaitingPlanApproval),
            )
            .unwrap_err();
        assert!(matches!(
            err,
            Error::TaskStaleVersion {
                expected: 1,
                found: 2
            }
        ));
        assert_eq!(err.exit_code(), 4);
        assert_eq!(bundle.load().unwrap().version, 2);
    }

    #[test]
    fn commit_appends_one_journal_line_per_write() {
        let dir = tempfile::tempdir().unwrap();
        let bundle = Bundle::at(dir.path().join("b"));
        let state = State::new("abcd1234", "demo", "true");
        bundle
            .commit(0, state, entry(None, Phase::Planning))
            .unwrap();
        let mut next = bundle.load().unwrap();
        next.phase = Phase::Blocked;
        bundle
            .commit(1, next, entry(Some(Phase::Planning), Phase::Blocked))
            .unwrap();
        let journal = fs::read_to_string(bundle.dir().join("journal.jsonl")).unwrap();
        assert_eq!(journal.lines().count(), 2);
        assert!(bundle.dir().join("state.lock").exists());
        assert!(!bundle.dir().join("state.json.tmp").exists());
    }
}
