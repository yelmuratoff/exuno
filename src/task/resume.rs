//! The resume context: the text a fresh session reads to pick the bundle back up.

use std::fs;
use std::io::ErrorKind;

use serde_json::{Value, json};

use crate::error::Error;
use crate::paths::DiskText;
use crate::task::bundle::{Bundle, repo_root};
use crate::task::checkpoint::{current_branch, is_protected};
use crate::task::clock;
use crate::task::lifecycle::load_guarded;
use crate::task::state::{Phase, State, TaskStatus};
use crate::task::{Call, Output};

const MAX_BYTES: usize = 4096;
const HANDOFF_LINES: usize = 40;
const GOAL_BYTES: usize = 600;
const REASON_BYTES: usize = 300;
const TITLE_BYTES: usize = 300;
const VERIFY_BYTES: usize = 300;
const FINAL_REVIEW: &str = "final-review.md";

struct Context {
    bundle: String,
    goal: Option<String>,
    phase: Phase,
    current: Option<(String, Option<String>)>,
    done: usize,
    total: usize,
    verify: Option<LastVerify>,
    handoff: Handoff,
    next: String,
}

struct LastVerify {
    code: i32,
    age: Option<u64>,
    failure: Option<String>,
}

enum Handoff {
    Absent,
    Unreadable(String),
    Lines(Vec<String>),
}

struct Rendered {
    text: String,
    kept_handoff: usize,
}

fn cut(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

fn clip(text: &str, max: usize) -> String {
    if text.len() <= max {
        return text.to_owned();
    }
    format!("{}...", cut(text, max))
}

fn goal(bundle: &Bundle) -> Option<String> {
    let spec = match fs::read_to_string(bundle.dir().join("spec.md")) {
        Ok(spec) => spec,
        Err(err) if err.kind() == ErrorKind::NotFound => return None,
        Err(err) => return Some(format!("(unreadable: {err})")),
    };
    let mut lines = spec
        .lines()
        .skip_while(|line| line.trim_end() != "## Goal")
        .skip(1)
        .skip_while(|line| line.trim().is_empty());
    let paragraph: Vec<&str> = lines
        .by_ref()
        .take_while(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .map(str::trim)
        .collect();
    if paragraph.is_empty() {
        return None;
    }
    Some(clip(&paragraph.join(" "), GOAL_BYTES))
}

fn handoff(bundle: &Bundle) -> Handoff {
    match fs::read(bundle.dir().join("handoff.md")) {
        Ok(bytes) => Handoff::Lines(
            String::from_utf8_lossy(&bytes)
                .lines()
                .take(HANDOFF_LINES)
                .map(|line| line.trim_end().to_owned())
                .collect(),
        ),
        Err(err) if err.kind() == ErrorKind::NotFound => Handoff::Absent,
        Err(err) => Handoff::Unreadable(err.to_string()),
    }
}

fn blocked_reason(bundle: &Bundle) -> String {
    const NONE: &str = "no reason recorded";
    let journal = match fs::read_to_string(bundle.dir().join("journal.jsonl")) {
        Ok(journal) => journal,
        Err(err) if err.kind() == ErrorKind::NotFound => return NONE.to_owned(),
        Err(err) => return format!("(unreadable: {err})"),
    };
    let found = journal.lines().rev().find_map(|line| {
        let entry: Value = serde_json::from_str(line).ok()?;
        if entry["cmd"] != "block" {
            return None;
        }
        let reason = entry["detail"]["reason"].as_str()?;
        Some(reason.split_whitespace().collect::<Vec<_>>().join(" "))
    });
    match found {
        Some(reason) => {
            let cut = cut(&reason, REASON_BYTES);
            cut.strip_suffix('.').unwrap_or(cut).to_owned()
        }
        None => NONE.to_owned(),
    }
}

/// Where `HEAD` is when `checkpoint` would refuse to commit there.
fn uncommittable_head(bundle: &Bundle) -> Option<String> {
    match current_branch(&repo_root(bundle.dir()).ok()?).ok()? {
        None => Some("a detached HEAD".to_owned()),
        Some(branch) => is_protected(&branch).then_some(branch),
    }
}

fn uncommitted_done(state: &State, bundle: &Bundle) -> Option<String> {
    let task = state
        .tasks
        .iter()
        .find(|task| task.status == TaskStatus::Done && task.commit.is_none())?;
    let id = clip(&task.id, TITLE_BYTES);
    let subject = if task.title.trim().is_empty() {
        "<subject>".to_owned()
    } else {
        clip(task.title.trim(), TITLE_BYTES)
    };
    let step = format!(
        "task {id}: exuno task checkpoint --task {id} --message \"{subject}\" --paths <files task {id} changed>"
    );
    Some(match uncommittable_head(bundle) {
        Some(place) => format!(
            "Switch to a feature branch with \"git switch -c <branch>\", because exuno task does not commit on {place}. Then checkpoint {step}"
        ),
        None => format!("Checkpoint {step}"),
    })
}

fn push_step(state: &State, bundle: &Bundle, dir: &str) -> String {
    if !bundle.dir().join(FINAL_REVIEW).is_file() {
        return format!(
            "Run the whole-branch final review (long-task skill, section 4, step 1), save its verdict to {dir}/{FINAL_REVIEW}, then fix its findings."
        );
    }
    let last = state
        .tasks
        .last()
        .map_or_else(|| "<id>".to_owned(), |task| clip(&task.id, TITLE_BYTES));
    format!(
        "Finish any open findings in {dir}/{FINAL_REVIEW}. Then run the verify command yourself, because \"exuno task verify\" exits 3 in this phase: {}. After it passes, checkpoint any uncommitted fixes with exuno task checkpoint --task {last} --message \"<subject>\" --paths <changed paths>, then name the branch, the commits and the passing verify run, get the user's approval, and run \"exuno task approve push\".",
        clip(&state.verify_command, VERIFY_BYTES)
    )
}

pub(crate) fn next_command(state: &State, bundle: &Bundle, dir: &str) -> String {
    if state.supervised() {
        match state.phase {
            Phase::Planning => {
                return format!(
                    "Finish spec.md and plan.md, then run exuno task submit-plan --bundle \"{dir}\"."
                );
            }
            Phase::AwaitingPlanApproval => {
                let Some(terms) = &state.execution else {
                    return "Missing execution settings. Review state.json before approving."
                        .to_owned();
                };
                return format!(
                    "Confirm approval of plan.md, spec.md, verification and {}. Ask only if approval is missing. Then run exuno task approve plan --bundle \"{dir}\".",
                    terms.summary()
                );
            }
            Phase::Executing | Phase::Finalizing => {
                return format!(
                    "Continue the supervised run with exuno task run --bundle \"{dir}\"."
                );
            }
            Phase::AwaitingPushApproval if super::publication::approved(bundle, state) => {
                return format!(
                    "Publish the approved revision with exuno task publish --bundle \"{dir}\"."
                );
            }
            Phase::AwaitingPushApproval => {
                return format!(
                    "Follow long-task section 4. Show the reviewed revision and verification result. In Claude Code with the shipped ask rules, the permission prompt for exuno task approve push --bundle \"{dir}\" is the only approval. Otherwise ask once through the question tool before running that command."
                );
            }
            Phase::Blocked => {
                let reason = blocked_reason(bundle);
                return format!(
                    "Blocked: {reason}. If the budget or a limit ran out, use task supervise to change it and obtain fresh plan approval. Otherwise resolve the blocker, asking only if needed, then run exuno task resume --bundle \"{dir}\"."
                );
            }
            _ => {}
        }
    }
    if matches!(state.phase, Phase::Executing | Phase::AwaitingPushApproval)
        && let Some(step) = uncommitted_done(state, bundle)
    {
        return step;
    }
    match state.phase {
        Phase::Planning => {
            "Finish spec.md and plan.md, then run \"exuno task submit-plan\".".to_owned()
        }
        Phase::AwaitingPlanApproval => {
            "Ask the user to approve plan.md, then run \"exuno task approve plan\".".to_owned()
        }
        Phase::Executing => match &state.current_task {
            Some(id) => format!(
                "Continue task {id}: implement it, run \"exuno task verify\", then \"exuno task done {id}\" and \"exuno task checkpoint\"."
            ),
            None => "Run \"exuno task next\".".to_owned(),
        },
        Phase::Finalizing | Phase::AwaitingPushApproval => push_step(state, bundle, dir),
        Phase::Blocked => {
            let reason = blocked_reason(bundle);
            format!("Blocked: {reason}. Resolve it with the user, then run \"exuno task resume\".")
        }
        Phase::Done => "This task bundle is done.".to_owned(),
        Phase::Abandoned => "This task bundle was abandoned.".to_owned(),
    }
}

fn build(state: &State, bundle: &Bundle) -> Context {
    let dir = bundle
        .dir()
        .canonicalize()
        .unwrap_or_else(|_| bundle.dir().to_path_buf())
        .disk_text();
    let now = clock::now_secs();
    let next = next_command(state, bundle, &dir);
    Context {
        bundle: dir,
        goal: goal(bundle),
        phase: state.phase,
        current: state.current_task.as_ref().map(|id| {
            let title = state
                .tasks
                .iter()
                .find(|task| &task.id == id)
                .map(|task| clip(&task.title, TITLE_BYTES));
            (clip(id, TITLE_BYTES), title)
        }),
        done: state
            .tasks
            .iter()
            .filter(|task| task.status == TaskStatus::Done)
            .count(),
        total: state.tasks.len(),
        verify: state.last_verify.as_ref().map(|record| {
            let age =
                clock::parse_rfc3339(&record.started_at).map(|started| now.saturating_sub(started));
            LastVerify {
                code: record.exit_code,
                age,
                failure: record.failure.clone(),
            }
        }),
        handoff: handoff(bundle),
        next,
    }
}

fn age_text(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3_599 => format!("{}m", secs / 60),
        3_600..=86_399 => format!("{}h", secs / 3_600),
        _ => format!("{}d", secs / 86_400),
    }
}

impl Context {
    fn head_lines(&self) -> Vec<String> {
        let mut lines = vec![format!("Task bundle: {}", self.bundle)];
        lines.push(format!(
            "Goal: {}",
            self.goal.as_deref().unwrap_or("(no goal written)")
        ));
        lines.push(format!("Phase: {}", self.phase.as_str()));
        lines.push(match &self.current {
            Some((id, Some(title))) => format!("Current task: {id} — {title}"),
            Some((id, None)) => format!("Current task: {id}"),
            None => "Current task: none".to_owned(),
        });
        lines.push(format!("Progress: {}/{} tasks done", self.done, self.total));
        lines.push(match &self.verify {
            Some(last) => {
                let age = last.age.map_or_else(
                    || "age unknown".to_owned(),
                    |age| format!("{} ago", age_text(age)),
                );
                match &last.failure {
                    Some(failure) if last.code != 0 => format!(
                        "Last verify: failed, {failure}, command exit {}, {age}",
                        last.code
                    ),
                    Some(failure) => format!("Last verify: failed, {failure}, {age}"),
                    None => format!("Last verify: exit {}, {age}", last.code),
                }
            }
            None => "Last verify: none since the last done".to_owned(),
        });
        lines.push(match &self.handoff {
            Handoff::Lines(lines) if !lines.is_empty() => "Handoff:".to_owned(),
            Handoff::Lines(_) => "Handoff: (handoff.md is empty)".to_owned(),
            Handoff::Absent => "Handoff: (no handoff.md)".to_owned(),
            Handoff::Unreadable(err) => format!("Handoff: (unreadable: {err})"),
        });
        lines
    }

    fn render(&self) -> Rendered {
        let next = clip(&format!("Next: {}", self.next), MAX_BYTES - 4);
        let budget = MAX_BYTES.saturating_sub(next.len() + 1);
        let head = self.head_lines();
        let head_count = head.len();
        let body: Vec<&str> = match &self.handoff {
            Handoff::Lines(lines) => lines.iter().map(String::as_str).collect(),
            _ => Vec::new(),
        };
        let mut text = String::new();
        let mut taken = 0usize;
        for line in head.iter().map(String::as_str).chain(body.iter().copied()) {
            if text.len() + line.len() + 1 > budget {
                break;
            }
            text.push_str(line);
            text.push('\n');
            taken += 1;
        }
        text.push_str(&next);
        Rendered {
            text,
            kept_handoff: taken.saturating_sub(head_count),
        }
    }
}

/// The text a fresh session needs to continue the bundle: goal, phase, current
/// task, last verify, the head of `handoff.md`, and the next command. At most
/// 4096 bytes including a trailing newline; handoff lines are dropped from the
/// end first and the `Next:` line always comes last.
pub fn resume_context(state: &State, bundle: &Bundle) -> String {
    build(state, bundle).render().text
}

/// Prints the resume context of the resolved bundle without changing it, other
/// than the plan-hash guard every command applies to an executing bundle.
pub fn command(call: &mut Call) -> Result<Output, Error> {
    let bundle = Bundle::resolve(call)?;
    let state = load_guarded(&bundle)?.into_state();
    let context = build(&state, &bundle);
    let rendered = context.render();
    let handoff = match &context.handoff {
        Handoff::Lines(lines) if !lines.is_empty() => {
            Some(lines[..rendered.kept_handoff.min(lines.len())].join("\n"))
        }
        _ => None,
    };
    let data = json!({
        "bundle": context.bundle,
        "goal": context.goal,
        "phase": context.phase.as_str(),
        "current_task": context.current.as_ref().map(|(id, title)| json!({ "id": id, "title": title })),
        "progress": { "done": context.done, "total": context.total },
        "last_verify": context.verify.as_ref().map(|last| json!({ "exit_code": last.code, "age_seconds": last.age, "failure": last.failure })),
        "handoff": handoff,
        "next": context.next,
    });
    Ok(Output {
        kind: "resume-context",
        data,
        text: rendered.text,
        code: 0,
    })
}
