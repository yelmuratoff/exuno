//! Which commands each phase allows and the phase each one leads to.

use super::state::Phase;

/// A state-changing command that moves a bundle between phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    SubmitPlan,
    ApprovePlan,
    Next,
    Block,
    Resume,
    Verify,
    Done,
    Checkpoint,
    ApprovePush,
    Abandon,
}

impl Command {
    pub const ALL: [Command; 10] = [
        Command::SubmitPlan,
        Command::ApprovePlan,
        Command::Next,
        Command::Block,
        Command::Resume,
        Command::Verify,
        Command::Done,
        Command::Checkpoint,
        Command::ApprovePush,
        Command::Abandon,
    ];

    /// The command as typed on the command line.
    pub fn name(self) -> &'static str {
        match self {
            Command::SubmitPlan => "submit-plan",
            Command::ApprovePlan => "approve plan",
            Command::Next => "next",
            Command::Block => "block",
            Command::Resume => "resume",
            Command::Verify => "verify",
            Command::Done => "done",
            Command::Checkpoint => "checkpoint",
            Command::ApprovePush => "approve push",
            Command::Abandon => "abandon",
        }
    }

    /// The command as written in journal lines.
    pub fn journal_name(self) -> &'static str {
        match self {
            Command::ApprovePlan => "approve-plan",
            Command::ApprovePush => "approve-push",
            other => other.name(),
        }
    }
}

enum Move {
    Stay,
    To(Phase),
    Back,
}

fn step(phase: Phase, cmd: Command) -> Option<Move> {
    match (phase, cmd) {
        (Phase::Planning, Command::SubmitPlan) => Some(Move::To(Phase::AwaitingPlanApproval)),
        (Phase::AwaitingPlanApproval, Command::ApprovePlan) => Some(Move::To(Phase::Executing)),
        (Phase::Executing, Command::Next | Command::Verify | Command::Done) => Some(Move::Stay),
        (Phase::Finalizing, Command::Verify | Command::Checkpoint) => Some(Move::Stay),
        (Phase::Executing | Phase::AwaitingPushApproval, Command::Checkpoint) => Some(Move::Stay),
        (Phase::AwaitingPushApproval, Command::ApprovePush) => Some(Move::To(Phase::Done)),
        (_, Command::Block | Command::Abandon) if phase.is_terminal() => None,
        (Phase::Blocked, Command::Block) => None,
        (_, Command::Block) => Some(Move::To(Phase::Blocked)),
        (_, Command::Abandon) => Some(Move::To(Phase::Abandoned)),
        (Phase::Blocked, Command::Resume) => Some(Move::Back),
        _ => None,
    }
}

impl Phase {
    /// Whether `cmd` may run while the bundle is in this phase.
    pub fn allows(&self, cmd: Command) -> bool {
        step(*self, cmd).is_some()
    }

    /// The phase after `cmd`, or `None` when the command is illegal here.
    /// `blocked_from` is the phase `resume` returns to.
    pub fn after(&self, cmd: Command, blocked_from: Option<Phase>) -> Option<Phase> {
        match step(*self, cmd)? {
            Move::Stay => Some(*self),
            Move::To(phase) => Some(phase),
            Move::Back => blocked_from,
        }
    }

    /// The commands legal in this phase, in declaration order.
    pub fn allowed_commands(&self) -> Vec<Command> {
        Command::ALL
            .into_iter()
            .filter(|cmd| self.allows(*cmd))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn happy_path_walks_planning_to_executing() {
        let phase = Phase::Planning
            .after(Command::SubmitPlan, None)
            .and_then(|p| p.after(Command::ApprovePlan, None));
        assert_eq!(phase, Some(Phase::Executing));
    }

    #[test]
    fn resume_returns_to_the_stored_phase() {
        assert_eq!(
            Phase::Blocked.after(Command::Resume, Some(Phase::Executing)),
            Some(Phase::Executing)
        );
        assert_eq!(Phase::Blocked.after(Command::Resume, None), None);
    }

    #[test]
    fn block_is_legal_everywhere_but_blocked_and_done() {
        for phase in [
            Phase::Planning,
            Phase::AwaitingPlanApproval,
            Phase::Executing,
            Phase::AwaitingPushApproval,
        ] {
            assert!(phase.allows(Command::Block), "{phase:?}");
        }
        assert!(!Phase::Blocked.allows(Command::Block));
        assert!(!Phase::Done.allows(Command::Block));
        assert!(!Phase::Abandoned.allows(Command::Block));
    }

    #[test]
    fn abandon_ends_every_non_terminal_phase_and_nothing_follows_it() {
        for phase in [
            Phase::Planning,
            Phase::AwaitingPlanApproval,
            Phase::Executing,
            Phase::AwaitingPushApproval,
            Phase::Blocked,
        ] {
            assert_eq!(
                phase.after(Command::Abandon, None),
                Some(Phase::Abandoned),
                "{phase:?}"
            );
        }
        assert!(!Phase::Done.allows(Command::Abandon));
        assert!(Phase::Abandoned.allowed_commands().is_empty());
        assert!(Phase::Abandoned.is_terminal());
    }
}
