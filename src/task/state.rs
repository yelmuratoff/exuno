//! The bundle state and journal entry, read and written by hand to the `state.json` layout.

use serde::Serialize;
use serde::ser::{SerializeStruct, Serializer};
use serde_json::{Value, json};

pub const SCHEMA_VERSION: u32 = 1;
pub const SUPERVISED_SCHEMA: u32 = 2;
pub const DEFAULT_HANDOFF_THRESHOLD_TOKENS: u64 = 220_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Phase {
    Planning,
    AwaitingPlanApproval,
    Executing,
    Finalizing,
    AwaitingPushApproval,
    Done,
    Blocked,
    Abandoned,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Planning => "planning",
            Phase::AwaitingPlanApproval => "awaiting_plan_approval",
            Phase::Executing => "executing",
            Phase::Finalizing => "finalizing",
            Phase::AwaitingPushApproval => "awaiting_push_approval",
            Phase::Done => "done",
            Phase::Blocked => "blocked",
            Phase::Abandoned => "abandoned",
        }
    }

    pub fn is_terminal(self) -> bool {
        matches!(self, Phase::Done | Phase::Abandoned)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskStatus {
    Pending,
    InProgress,
    Done,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Task {
    pub id: String,
    pub title: String,
    pub scope_hash: Option<String>,
    pub status: TaskStatus,
    pub done_at: Option<String>,
    pub commit: Option<String>,
}

/// The last `verify` run: what ran, how it ended, and the tree it ran against.
/// `log` is relative to the bundle directory. `failure` is set when the run is no
/// proof whatever its exit code, as when the tree changed while it ran.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VerifyRecord {
    pub command: String,
    pub exit_code: i32,
    pub started_at: String,
    pub duration_ms: u64,
    pub head: String,
    pub fingerprint: String,
    pub log: String,
    pub failure: Option<String>,
}

/// How often the `Stop` hook has held the owning session since the state last
/// changed. The count applies only while `at_version` is the state's version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StopHold {
    pub at_version: u64,
    pub blocks: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub task: String,
    pub worker: String,
    pub reviewer: String,
    pub head: String,
    pub fingerprint: String,
    pub branch: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ExecutionLimits {
    pub max_calls: u64,
    pub max_fixes: u64,
    pub max_restarts: u64,
    pub verify_timeout: u64,
    pub agent_timeout: u64,
}

impl Default for ExecutionLimits {
    fn default() -> Self {
        Self {
            max_calls: 500,
            max_fixes: 15,
            max_restarts: 5,
            verify_timeout: super::verify::DEFAULT_TIMEOUT_SECS,
            agent_timeout: 1200,
        }
    }
}

/// The model each role's agent call names; a role left unset runs on the host's default model.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ExecutionModels {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub builder: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reviewer: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub final_review: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Builder,
    Reviewer,
    FinalReview,
}

impl Role {
    pub const ALL: [Role; 3] = [Role::Builder, Role::Reviewer, Role::FinalReview];

    /// The key under `tasks.models` in the project config.
    pub fn key(self) -> &'static str {
        match self {
            Role::Builder => "builder",
            Role::Reviewer => "reviewer",
            Role::FinalReview => "final_review",
        }
    }

    pub fn flag(self) -> &'static str {
        match self {
            Role::Builder => "--builder-model",
            Role::Reviewer => "--reviewer-model",
            Role::FinalReview => "--final-review-model",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Role::Builder => "builder",
            Role::Reviewer => "reviewer",
            Role::FinalReview => "final review",
        }
    }
}

impl ExecutionModels {
    /// What a flag or config value says to put a role back on the host's default model.
    pub const HOST_DEFAULT: &'static str = "default";

    pub fn model(&self, role: Role) -> Option<&str> {
        match role {
            Role::Builder => self.builder.as_deref(),
            Role::Reviewer => self.reviewer.as_deref(),
            Role::FinalReview => self.final_review.as_deref(),
        }
    }

    pub fn set(&mut self, role: Role, model: Option<String>) {
        match role {
            Role::Builder => self.builder = model,
            Role::Reviewer => self.reviewer = model,
            Role::FinalReview => self.final_review = model,
        }
    }

    /// Applies these requested changes to `previous`: an unset role keeps its
    /// previous model and `HOST_DEFAULT` clears it. `None` when no role names a model.
    pub(super) fn over(self, previous: ExecutionModels) -> Option<ExecutionModels> {
        let mut merged = previous;
        for role in Role::ALL {
            match self.model(role) {
                None => {}
                Some(Self::HOST_DEFAULT) => merged.set(role, None),
                Some(model) => merged.set(role, Some(model.to_owned())),
            }
        }
        (merged != ExecutionModels::default()).then_some(merged)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, serde::Deserialize)]
pub struct ExecutionTerms {
    pub host: String,
    pub budget: u32,
    pub launch: bool,
    pub branch: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limits: Option<ExecutionLimits>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub models: Option<ExecutionModels>,
    /// Whether the builder may search and read the web.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub web_research: bool,
}

impl ExecutionTerms {
    pub(super) fn summary(&self) -> String {
        let budget = if self.host == "codex" {
            "subscription without a dollar cap".to_owned()
        } else {
            format!("{} cents total", self.budget)
        };
        let recovery = if self.launch { "enabled" } else { "disabled" };
        let research = if self.web_research {
            "enabled"
        } else {
            "disabled"
        };
        let limits = self.limits.unwrap_or_default();
        let chosen = self.models.clone().unwrap_or_default();
        let models = Role::ALL
            .map(|role| {
                format!(
                    "{} {}",
                    role.label(),
                    chosen.model(role).unwrap_or("host default")
                )
            })
            .join(", ");
        format!(
            "{} on branch {} with {budget}, LaunchAgent recovery {recovery}. {} calls total, {} fixes and {} restarts per step, verification {}s, agent {}s. Models: {models}. Builder web research {research}.",
            self.host,
            self.branch,
            limits.max_calls,
            limits.max_fixes,
            limits.max_restarts,
            limits.verify_timeout,
            limits.agent_timeout
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub schema_version: u32,
    pub version: u64,
    pub id: String,
    pub slug: String,
    pub phase: Phase,
    pub verify_command: String,
    pub plan_hash: Option<String>,
    pub tasks: Vec<Task>,
    pub current_task: Option<String>,
    pub last_verify: Option<VerifyRecord>,
    pub review: Option<Review>,
    pub execution: Option<ExecutionTerms>,
    pub handoff_threshold_tokens: u64,
    pub nudged_for: Option<String>,
    /// The phase `resume` returns to; set only while the phase is `blocked`.
    pub blocked_from: Option<Phase>,
    /// Host session ids of the session that last ran a command that works on
    /// the bundle; the `Stop` hook holds only a session listed here.
    pub sessions: Vec<String>,
    pub stop_hold: Option<StopHold>,
    pub updated_at: String,
}

impl State {
    pub fn supervised(&self) -> bool {
        self.schema_version == SUPERVISED_SCHEMA
    }

    pub fn after_tasks(&self) -> Phase {
        if self.supervised() {
            Phase::Finalizing
        } else {
            Phase::AwaitingPushApproval
        }
    }

    /// A planning-phase state at version 0; the first `Bundle::commit` stamps version 1.
    pub fn new(id: &str, slug: &str, verify_command: &str) -> Self {
        State {
            schema_version: SCHEMA_VERSION,
            version: 0,
            id: id.to_owned(),
            slug: slug.to_owned(),
            phase: Phase::Planning,
            verify_command: verify_command.to_owned(),
            plan_hash: None,
            tasks: Vec::new(),
            current_task: None,
            last_verify: None,
            review: None,
            execution: None,
            handoff_threshold_tokens: DEFAULT_HANDOFF_THRESHOLD_TOKENS,
            nudged_for: None,
            blocked_from: None,
            sessions: Vec::new(),
            stop_hold: None,
            updated_at: String::new(),
        }
    }
}

/// One line of `journal.jsonl`; `Bundle::commit` adds the `ts` field.
#[derive(Debug, Clone, PartialEq)]
pub struct JournalEntry {
    pub cmd: String,
    pub from: Option<Phase>,
    pub to: Phase,
    pub task: Option<String>,
    pub detail: Value,
}

impl JournalEntry {
    /// The line `Bundle::commit` appends: the five fields plus `ts`.
    pub fn line(&self, ts: &str) -> Value {
        json!({
            "cmd": self.cmd,
            "detail": self.detail,
            "from": self.from.map(Phase::as_str),
            "task": self.task,
            "to": self.to.as_str(),
            "ts": ts,
        })
    }
}

impl Serialize for Phase {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl Serialize for TaskStatus {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl Serialize for Task {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out =
            serializer.serialize_struct("Task", 5 + usize::from(self.scope_hash.is_some()))?;
        out.serialize_field("id", &self.id)?;
        out.serialize_field("title", &self.title)?;
        if let Some(hash) = &self.scope_hash {
            out.serialize_field("scope_hash", hash)?;
        }
        out.serialize_field("status", &self.status)?;
        out.serialize_field("done_at", &self.done_at)?;
        out.serialize_field("commit", &self.commit)?;
        out.end()
    }
}

impl Serialize for VerifyRecord {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("VerifyRecord", 8)?;
        out.serialize_field("command", &self.command)?;
        out.serialize_field("exit_code", &self.exit_code)?;
        out.serialize_field("started_at", &self.started_at)?;
        out.serialize_field("duration_ms", &self.duration_ms)?;
        out.serialize_field("head", &self.head)?;
        out.serialize_field("fingerprint", &self.fingerprint)?;
        out.serialize_field("log", &self.log)?;
        out.serialize_field("failure", &self.failure)?;
        out.end()
    }
}

impl Serialize for StopHold {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out = serializer.serialize_struct("StopHold", 2)?;
        out.serialize_field("at_version", &self.at_version)?;
        out.serialize_field("blocks", &self.blocks)?;
        out.end()
    }
}

impl Serialize for State {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut out =
            serializer.serialize_struct("State", 16 + 2 * usize::from(self.supervised()))?;
        out.serialize_field("schema_version", &self.schema_version)?;
        out.serialize_field("version", &self.version)?;
        out.serialize_field("id", &self.id)?;
        out.serialize_field("slug", &self.slug)?;
        out.serialize_field("phase", &self.phase)?;
        out.serialize_field("verify_command", &self.verify_command)?;
        out.serialize_field("plan_hash", &self.plan_hash)?;
        out.serialize_field("tasks", &self.tasks)?;
        out.serialize_field("current_task", &self.current_task)?;
        out.serialize_field("last_verify", &self.last_verify)?;
        if self.supervised() {
            out.serialize_field("execution", &self.execution)?;
            out.serialize_field("review", &self.review.as_ref().map(Review::detail))?;
        }
        out.serialize_field("handoff_threshold_tokens", &self.handoff_threshold_tokens)?;
        out.serialize_field("nudged_for", &self.nudged_for)?;
        out.serialize_field("blocked_from", &self.blocked_from)?;
        out.serialize_field("sessions", &self.sessions)?;
        out.serialize_field("stop_hold", &self.stop_hold)?;
        out.serialize_field("updated_at", &self.updated_at)?;
        out.end()
    }
}

type Fields = serde_json::Map<String, Value>;

fn invalid(name: &str) -> String {
    format!("invalid value for `{name}`")
}

fn required<T>(
    fields: &Fields,
    name: &str,
    convert: impl FnOnce(&Value) -> Option<T>,
) -> Result<T, String> {
    let value = fields
        .get(name)
        .ok_or_else(|| format!("missing field `{name}`"))?;
    convert(value).ok_or_else(|| invalid(name))
}

fn optional<T>(
    fields: &Fields,
    name: &str,
    convert: impl FnOnce(&Value) -> Option<T>,
) -> Result<Option<T>, String> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => convert(value).map(Some).ok_or_else(|| invalid(name)),
    }
}

fn nested<T>(
    fields: &Fields,
    name: &str,
    read: impl FnOnce(&Fields) -> Result<T, String>,
) -> Result<Option<T>, String> {
    match fields.get(name) {
        None | Some(Value::Null) => Ok(None),
        Some(value) => read(value.as_object().ok_or_else(|| invalid(name))?).map(Some),
    }
}

fn or_default<T: Default>(
    fields: &Fields,
    name: &str,
    convert: impl FnOnce(&Value) -> Option<T>,
) -> Result<T, String> {
    match fields.get(name) {
        None => Ok(T::default()),
        Some(value) => convert(value).ok_or_else(|| invalid(name)),
    }
}

fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_owned)
}

fn small_unsigned(value: &Value) -> Option<u32> {
    u32::try_from(value.as_u64()?).ok()
}

fn small_signed(value: &Value) -> Option<i32> {
    i32::try_from(value.as_i64()?).ok()
}

fn phase(value: &Value) -> Option<Phase> {
    Phase::parse(value.as_str()?)
}

fn objects<T>(
    value: &Value,
    read: impl Fn(&Fields) -> Result<T, String>,
    name: &str,
) -> Result<Vec<T>, String> {
    value
        .as_array()
        .ok_or_else(|| invalid(name))?
        .iter()
        .map(|item| read(item.as_object().ok_or_else(|| invalid(name))?))
        .collect()
}

impl Phase {
    fn parse(name: &str) -> Option<Phase> {
        [
            Phase::Planning,
            Phase::AwaitingPlanApproval,
            Phase::Executing,
            Phase::Finalizing,
            Phase::AwaitingPushApproval,
            Phase::Done,
            Phase::Blocked,
            Phase::Abandoned,
        ]
        .into_iter()
        .find(|phase| phase.as_str() == name)
    }
}

impl TaskStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            TaskStatus::Pending => "pending",
            TaskStatus::InProgress => "in_progress",
            TaskStatus::Done => "done",
        }
    }

    fn parse(name: &str) -> Option<TaskStatus> {
        [
            TaskStatus::Pending,
            TaskStatus::InProgress,
            TaskStatus::Done,
        ]
        .into_iter()
        .find(|status| status.as_str() == name)
    }
}

impl Task {
    fn from_fields(fields: &Fields) -> Result<Task, String> {
        Ok(Task {
            id: required(fields, "id", text)?,
            title: required(fields, "title", text)?,
            scope_hash: optional(fields, "scope_hash", text)?,
            status: required(fields, "status", |v| TaskStatus::parse(v.as_str()?))?,
            done_at: optional(fields, "done_at", text)?,
            commit: optional(fields, "commit", text)?,
        })
    }
}

impl Review {
    pub(crate) fn detail(&self) -> Value {
        json!({
            "task": self.task, "worker": self.worker, "reviewer": self.reviewer,
            "head": self.head, "fingerprint": self.fingerprint, "branch": self.branch,
        })
    }

    fn from_fields(fields: &Fields) -> Result<Review, String> {
        Ok(Review {
            task: required(fields, "task", text)?,
            worker: required(fields, "worker", text)?,
            reviewer: required(fields, "reviewer", text)?,
            head: required(fields, "head", text)?,
            fingerprint: required(fields, "fingerprint", text)?,
            branch: required(fields, "branch", text)?,
        })
    }
}

impl VerifyRecord {
    fn from_fields(fields: &Fields) -> Result<VerifyRecord, String> {
        Ok(VerifyRecord {
            command: or_default(fields, "command", text)?,
            exit_code: or_default(fields, "exit_code", small_signed)?,
            started_at: or_default(fields, "started_at", text)?,
            duration_ms: or_default(fields, "duration_ms", Value::as_u64)?,
            head: or_default(fields, "head", text)?,
            fingerprint: or_default(fields, "fingerprint", text)?,
            log: or_default(fields, "log", text)?,
            failure: optional(fields, "failure", text)?,
        })
    }
}

impl StopHold {
    fn from_fields(fields: &Fields) -> Result<StopHold, String> {
        Ok(StopHold {
            at_version: required(fields, "at_version", Value::as_u64)?,
            blocks: required(fields, "blocks", small_unsigned)?,
        })
    }
}

impl State {
    /// Reads a parsed `state.json`. `Err` holds the reason for `Error::TaskCorruptState`.
    pub fn from_json(value: &Value) -> Result<State, String> {
        let fields = value
            .as_object()
            .ok_or_else(|| "state is not a JSON object".to_owned())?;
        let schema_version = required(fields, "schema_version", small_unsigned)?;
        let execution = if schema_version == SUPERVISED_SCHEMA {
            optional(fields, "execution", |value| {
                serde_json::from_value(value.clone()).ok()
            })?
        } else {
            None
        };
        Ok(State {
            schema_version,
            version: required(fields, "version", Value::as_u64)?,
            id: required(fields, "id", text)?,
            slug: required(fields, "slug", text)?,
            phase: required(fields, "phase", phase)?,
            verify_command: required(fields, "verify_command", text)?,
            plan_hash: optional(fields, "plan_hash", text)?,
            tasks: objects(
                fields
                    .get("tasks")
                    .ok_or_else(|| "missing field `tasks`".to_owned())?,
                Task::from_fields,
                "tasks",
            )?,
            current_task: optional(fields, "current_task", text)?,
            last_verify: nested(fields, "last_verify", VerifyRecord::from_fields)?,
            review: nested(fields, "review", Review::from_fields)?,
            execution,
            handoff_threshold_tokens: required(fields, "handoff_threshold_tokens", Value::as_u64)?,
            nudged_for: optional(fields, "nudged_for", text)?,
            blocked_from: optional(fields, "blocked_from", phase)?,
            sessions: match fields.get("sessions") {
                None => Vec::new(),
                Some(list) => list
                    .as_array()
                    .and_then(|items| items.iter().map(text).collect())
                    .ok_or_else(|| invalid("sessions"))?,
            },
            stop_hold: nested(fields, "stop_hold", StopHold::from_fields)?,
            updated_at: required(fields, "updated_at", text)?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATE_0_2_0: &str = include_str!("../../tests/fixtures/task/bundle-0.2.0/state.json");

    fn fixture() -> Value {
        serde_json::from_str(STATE_0_2_0).unwrap()
    }

    fn read(value: &Value) -> Result<State, String> {
        State::from_json(value)
    }

    #[test]
    fn requested_models_keep_replace_or_clear_the_previous_ones() {
        let models =
            |builder: Option<&str>, reviewer: Option<&str>, last: Option<&str>| ExecutionModels {
                builder: builder.map(str::to_owned),
                reviewer: reviewer.map(str::to_owned),
                final_review: last.map(str::to_owned),
            };
        let previous = models(Some("sonnet"), Some("haiku"), None);
        let requested = models(None, Some(ExecutionModels::HOST_DEFAULT), Some("opus"));
        assert_eq!(
            requested.over(previous.clone()),
            Some(models(Some("sonnet"), None, Some("opus")))
        );
        assert_eq!(
            ExecutionModels::default().over(previous.clone()),
            Some(previous)
        );
        let cleared = models(Some(ExecutionModels::HOST_DEFAULT), None, None);
        assert_eq!(cleared.over(models(Some("sonnet"), None, None)), None);
    }

    #[test]
    fn phase_serializes_snake_case() {
        assert_eq!(
            serde_json::to_string(&Phase::AwaitingPlanApproval).unwrap(),
            "\"awaiting_plan_approval\""
        );
    }

    #[test]
    fn a_state_written_by_0_2_0_reads_and_writes_back_byte_for_byte() {
        let state = read(&fixture()).unwrap();
        assert_eq!(state.version, 9);
        assert_eq!(state.tasks[1].status, TaskStatus::InProgress);
        assert_eq!(
            state.stop_hold,
            Some(StopHold {
                at_version: 8,
                blocks: 1
            })
        );
        assert_eq!(
            format!("{}\n", serde_json::to_string_pretty(&state).unwrap()),
            STATE_0_2_0
        );
    }

    #[test]
    fn a_state_without_the_later_fields_reads_with_their_defaults() {
        let mut value = fixture();
        for key in ["blocked_from", "sessions", "stop_hold"] {
            value.as_object_mut().unwrap().remove(key);
        }
        let state = read(&value).unwrap();
        assert_eq!(state.blocked_from, None);
        assert!(state.sessions.is_empty());
        assert_eq!(state.stop_hold, None);
    }

    #[test]
    fn a_placeholder_verify_record_reads_with_defaults() {
        let mut value = fixture();
        value["last_verify"] = json!({
            "command": "true",
            "exit_code": 0,
            "fingerprint": "x",
            "ran_at": "2026-01-01T00:00:00Z"
        });
        let record = read(&value).unwrap().last_verify.unwrap();
        assert_eq!(record.command, "true");
        assert_eq!(record.fingerprint, "x");
        assert_eq!(record.started_at, "");
        assert_eq!(record.duration_ms, 0);
        assert_eq!(record.head, "");
        assert_eq!(record.log, "");
        assert_eq!(record.failure, None);
    }

    #[test]
    fn a_missing_required_field_is_named() {
        let mut value = fixture();
        value.as_object_mut().unwrap().remove("phase");
        assert_eq!(read(&value), Err("missing field `phase`".to_owned()));
    }

    #[test]
    fn an_unknown_phase_and_a_wrong_type_are_refused() {
        let mut value = fixture();
        value["phase"] = json!("paused");
        assert_eq!(read(&value), Err("invalid value for `phase`".to_owned()));

        let mut value = fixture();
        value["version"] = json!("9");
        assert_eq!(read(&value), Err("invalid value for `version`".to_owned()));

        assert_eq!(
            read(&json!([])),
            Err("state is not a JSON object".to_owned())
        );
    }

    #[test]
    fn unknown_keys_are_ignored() {
        let mut value = fixture();
        value["future"] = json!(1);
        value["tasks"][0]["future"] = json!(1);
        assert_eq!(read(&value), read(&fixture()));
        assert!(read(&value).is_ok());
    }

    #[test]
    fn a_journal_line_has_sorted_keys_and_the_stamp() {
        let entry = JournalEntry {
            cmd: "init".into(),
            from: None,
            to: Phase::Planning,
            task: None,
            detail: json!({ "slug": "demo" }),
        };
        assert_eq!(
            entry.line("2026-12-01T10:00:00Z").to_string(),
            r#"{"cmd":"init","detail":{"slug":"demo"},"from":null,"task":null,"to":"planning","ts":"2026-12-01T10:00:00Z"}"#
        );
    }
}
