use std::fs;
use std::path::PathBuf;

use serde_json::{Value, json};

use super::bundle::{Bundle, repo_root};
use super::fingerprint::git;
use super::lifecycle::{journal, load_guarded, phase_output};
use super::state::{Phase, State};
use super::{Call, Output, supervised};
use crate::Error;
use crate::transaction::manifest::sha256_hex;

struct Target {
    repo: PathBuf,
    destination: String,
    branch: String,
    sha: String,
}

impl Target {
    fn checked(bundle: &Bundle, state: &State) -> Result<Self, Error> {
        if !state.supervised() || state.phase != Phase::AwaitingPushApproval {
            return Err(Error::TaskIllegalTransition(
                "publish requires a supervised bundle awaiting push approval".into(),
            ));
        }
        supervised::require_final(bundle, state)?;
        let repo = repo_root(bundle.dir())?;
        let remote = git(
            &repo,
            &["remote", "get-url", "--push", "--all", "origin"],
            None,
        )?;
        let urls = std::str::from_utf8(&remote.stdout).map_err(Error::task_internal)?;
        let mut lines = urls.lines();
        let destination = lines.next().unwrap_or_default();
        if !remote.status.success() || destination.is_empty() || lines.next().is_some() {
            return Err(Error::TaskUsage(
                "configure exactly one push URL for origin".into(),
            ));
        }
        if destination.contains(['\r', '\n'])
            || destination
                .split_once("://")
                .is_some_and(|(scheme, address)| {
                    let authority = address.split('/').next().unwrap_or_default();
                    address.contains(['?', '#'])
                        || authority.split_once('@').is_some_and(|(user, _)| {
                            !scheme.eq_ignore_ascii_case("ssh") || user.contains(':')
                        })
                })
        {
            return Err(Error::TaskUsage(
                "use a credential helper instead of credentials in the origin URL".into(),
            ));
        }
        let review = state
            .review
            .as_ref()
            .ok_or_else(|| Error::TaskProofMissing("missing final review".into()))?;
        Ok(Self {
            repo,
            destination: destination.to_owned(),
            branch: review.branch.clone(),
            sha: review.head.clone(),
        })
    }

    fn receipt(&self, state: &State, version: u64) -> Value {
        json!({
            "bundle": state.id,
            "version": version,
            "plan": state.plan_hash,
            "repo_hash": sha256_hex(self.repo.as_os_str().as_encoded_bytes()),
            "origin_hash": sha256_hex(self.destination.as_bytes()),
            "branch": self.branch,
            "sha": self.sha
        })
    }

    fn matches_approval(&self, bundle: &Bundle, state: &State) -> Result<bool, Error> {
        let journal =
            fs::read_to_string(bundle.dir().join("journal.jsonl")).map_err(Error::task_internal)?;
        let Some(last) = journal.lines().next_back() else {
            return Ok(false);
        };
        let entry: Value = serde_json::from_str(last).map_err(Error::task_internal)?;
        Ok(entry["cmd"] == "approve-push" && entry["detail"] == self.receipt(state, state.version))
    }

    fn published(&self, reference: &str) -> Result<bool, Error> {
        let url = git(
            &self.repo,
            &["ls-remote", "--get-url", "--", &self.destination],
            None,
        )?;
        if !url.status.success() || url.stdout != format!("{}\n", self.destination).as_bytes() {
            return Err(Error::TaskProofMissing(
                "Git would redirect the approved origin. Check URL rewrites".into(),
            ));
        }
        let remote = git(
            &self.repo,
            &[
                "ls-remote",
                "--refs",
                "--exit-code",
                "--",
                &self.destination,
                reference,
            ],
            None,
        )?;
        if remote.status.code() == Some(2) {
            return Ok(false);
        }
        if !remote.status.success() {
            return Err(Error::task_internal(
                "git ls-remote failed for the approved origin. Check access and retry exuno task publish",
            ));
        }
        Ok(remote.stdout == format!("{}\t{reference}\n", self.sha).as_bytes())
    }

    fn send(&self) -> Result<(), Error> {
        let reference = format!("refs/heads/{}", self.branch);
        if self.published(&reference)? {
            return Ok(());
        }
        let url = git(
            &self.repo,
            &["remote", "get-url", "--push", "--all", "origin"],
            None,
        )?;
        if !url.status.success() || url.stdout != format!("{}\n", self.destination).as_bytes() {
            return Err(Error::TaskProofMissing(
                "origin changed during publication".into(),
            ));
        }
        let refspec = format!("{}:{reference}", self.sha);
        let result = git(
            &self.repo,
            &[
                "-c",
                "remote.origin.mirror=false",
                "-c",
                "push.pushOption=",
                "push",
                "--no-follow-tags",
                "--recurse-submodules=no",
                "--",
                "origin",
                &refspec,
            ],
            None,
        )?;
        if !result.status.success() {
            return Err(Error::task_internal(
                "git push failed for the approved revision. Check the remote branch and access before retrying exuno task publish",
            ));
        }
        if !self.published(&reference)? {
            return Err(Error::TaskProofMissing(
                "origin does not report the approved revision. Check the remote branch".into(),
            ));
        }
        Ok(())
    }
}

pub(super) fn approve(bundle: &Bundle, state: &State) -> Result<Output, Error> {
    let target = Target::checked(bundle, state)?;
    let phase = state.phase;
    let detail = target.receipt(state, state.version + 1);
    bundle.commit(
        state.version,
        state.clone(),
        journal("approve-push", phase, phase, None, detail),
    )?;
    let mut output = phase_output("approve-push", phase);
    output.data["branch"] = json!(target.branch);
    output.data["sha"] = json!(target.sha);
    output.text = format!(
        "Approved {} for origin/{}. Run exuno task publish --bundle \"{}\".",
        target.sha,
        target.branch,
        bundle.dir().display()
    );
    Ok(output)
}

pub(super) fn approved(bundle: &Bundle, state: &State) -> bool {
    Target::checked(bundle, state)
        .and_then(|t| t.matches_approval(bundle, state))
        .unwrap_or(false)
}

pub fn publish(call: &mut Call) -> Result<Output, Error> {
    if call.bundle.is_none() {
        return Err(Error::TaskUsage("publish requires --bundle".into()));
    }
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_ready()?;
    let target = Target::checked(&bundle, &state)?;
    let mut next = state.clone();
    next.phase = Phase::Done;
    let detail = target.receipt(&state, state.version);
    let entry = journal("publish", state.phase, next.phase, None, detail);
    bundle.commit_with(state.version, next, entry, || {
        if !target.matches_approval(&bundle, &state)? {
            return Err(Error::TaskProofMissing(
                "the exact revision, branch and origin need push approval".into(),
            ));
        }
        target.send()
    })?;
    let mut output = phase_output("publish", Phase::Done);
    output.data["branch"] = json!(target.branch);
    output.data["sha"] = json!(target.sha);
    Ok(output)
}
