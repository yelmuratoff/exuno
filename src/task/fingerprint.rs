//! The working-tree digest a verify records and `done` compares, and the git calls behind it.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use crate::error::Error;

pub const NO_HEAD: &str = "no-head";
const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
const EXCLUDE_BUNDLES: &str = ":(exclude).agent-work";

pub(crate) fn git(repo: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Output, Error> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(Error::task_internal)?;
    let pipe = child.stdin.take();
    std::thread::scope(|scope| {
        let writer = scope.spawn(move || match (stdin, pipe) {
            (Some(bytes), Some(mut pipe)) => pipe.write_all(bytes),
            _ => Ok(()),
        });
        let output = child.wait_with_output().map_err(Error::task_internal)?;
        writer
            .join()
            .map_err(|_| Error::task_internal("stdin writer panicked"))?
            .map_err(Error::task_internal)?;
        Ok(output)
    })
}

fn git_ok(repo: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<Vec<u8>, Error> {
    let output = git(repo, args, stdin)?;
    if !output.status.success() {
        return Err(Error::TaskInternal(format!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(output.stdout)
}

/// The commit `HEAD` points at, or `no-head` in a repository without commits.
pub fn head(repo: &Path) -> Result<String, Error> {
    let output = git(repo, &["rev-parse", "--verify", "-q", "HEAD"], None)?;
    if !output.status.success() {
        return Ok(NO_HEAD.to_owned());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}

/// A digest of the working tree: the `HEAD` commit, the diff of tracked files
/// against it, and the content ids of untracked, non-ignored files. Everything
/// under the repository's `.agent-work/` directory is left out, so a bundle's own
/// logs and state never change the digest.
pub fn fingerprint(repo: &Path) -> Result<String, Error> {
    let head = head(repo)?;
    let base = if head == NO_HEAD { EMPTY_TREE } else { "HEAD" };
    let diff = git_ok(
        repo,
        &[
            "diff",
            "--binary",
            "--no-color",
            "--no-ext-diff",
            "--no-textconv",
            base,
            "--",
            ".",
            EXCLUDE_BUNDLES,
        ],
        None,
    )?;
    let listing = git_ok(
        repo,
        &[
            "ls-files",
            "--others",
            "--exclude-standard",
            "-z",
            "--",
            ".",
            EXCLUDE_BUNDLES,
        ],
        None,
    )?;
    let mut paths: Vec<&[u8]> = listing
        .split(|byte| *byte == 0)
        .filter(|path| !path.is_empty())
        .collect();
    paths.sort_unstable();

    let mut files: Vec<&[u8]> = Vec::new();
    for path in &paths {
        if path.contains(&b'\n') {
            return Err(Error::task_internal(
                "an untracked path contains a newline and cannot be fingerprinted",
            ));
        }
        if !path.ends_with(b"/") {
            files.push(path);
        }
    }
    let mut ids: Vec<u8> = Vec::new();
    if !files.is_empty() {
        let mut input = files.join(&b'\n');
        input.push(b'\n');
        ids = git_ok(repo, &["hash-object", "--stdin-paths"], Some(&input))?;
    }
    let mut ids = String::from_utf8_lossy(&ids)
        .lines()
        .map(str::to_owned)
        .collect::<Vec<_>>()
        .into_iter();

    let mut payload: Vec<u8> = Vec::new();
    payload.extend_from_slice(format!("head {head}\ndiff {}\n", diff.len()).as_bytes());
    payload.extend_from_slice(&diff);
    payload.extend_from_slice(b"\nuntracked\n");
    for path in &paths {
        let id = if path.ends_with(b"/") {
            "nested-repository".to_owned()
        } else {
            ids.next()
                .ok_or_else(|| Error::task_internal("git hash-object returned too few ids"))?
        };
        payload.extend_from_slice(path);
        payload.push(0);
        payload.extend_from_slice(id.as_bytes());
        payload.push(b'\n');
    }
    let digest = git_ok(repo, &["hash-object", "--stdin"], Some(&payload))?;
    Ok(String::from_utf8_lossy(&digest).trim().to_owned())
}
