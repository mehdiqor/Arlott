//! Durable operation states and their allowed transitions.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Hash)]
pub enum OperationState {
    Created,
    Validating,
    Running,
    WaitingForApproval,
    WaitingForCI,
    WaitingForMerge,
    ConflictDetected,
    Paused,
    Completed,
    Failed,
    Aborted,
}

impl OperationState {
    pub const ALL: [Self; 11] = [
        Self::Created,
        Self::Validating,
        Self::Running,
        Self::WaitingForApproval,
        Self::WaitingForCI,
        Self::WaitingForMerge,
        Self::ConflictDetected,
        Self::Paused,
        Self::Completed,
        Self::Failed,
        Self::Aborted,
    ];

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Created => "created",
            Self::Validating => "validating",
            Self::Running => "running",
            Self::WaitingForApproval => "waiting_for_approval",
            Self::WaitingForCI => "waiting_for_ci",
            Self::WaitingForMerge => "waiting_for_merge",
            Self::ConflictDetected => "conflict_detected",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Aborted => "aborted",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "created" => Some(Self::Created),
            "validating" => Some(Self::Validating),
            "running" => Some(Self::Running),
            "waiting_for_approval" => Some(Self::WaitingForApproval),
            "waiting_for_ci" => Some(Self::WaitingForCI),
            "waiting_for_merge" => Some(Self::WaitingForMerge),
            "conflict_detected" => Some(Self::ConflictDetected),
            "paused" => Some(Self::Paused),
            "completed" => Some(Self::Completed),
            "failed" => Some(Self::Failed),
            "aborted" => Some(Self::Aborted),
            _ => None,
        }
    }

    pub const fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Aborted)
    }

    pub fn can_transition_to(self, next: Self) -> bool {
        if self.is_terminal() {
            return false;
        }
        if self == next {
            return true;
        }
        use OperationState::{
            Aborted, Completed, ConflictDetected, Created, Failed, Paused, Running, Validating,
            WaitingForApproval, WaitingForCI, WaitingForMerge,
        };
        matches!(
            (self, next),
            (Created, Validating | Failed | Aborted)
                | (Validating, Running | Failed | Aborted)
                | (
                    Running,
                    WaitingForApproval
                        | WaitingForCI
                        | WaitingForMerge
                        | ConflictDetected
                        | Paused
                        | Completed
                        | Failed
                        | Aborted
                )
                | (
                    WaitingForApproval | WaitingForCI | WaitingForMerge | ConflictDetected | Paused,
                    Validating | Failed | Aborted
                )
                | (Failed, Validating | Aborted)
        )
    }
}

impl fmt::Display for OperationState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::OperationState;

    #[test]
    fn state_names_round_trip() {
        for state in OperationState::ALL {
            assert_eq!(OperationState::parse(state.as_str()), Some(state));
        }
        assert_eq!(OperationState::parse("unknown"), None);
    }

    #[test]
    fn terminal_states_are_immutable_and_resume_requires_validation() {
        assert!(!OperationState::Completed.can_transition_to(OperationState::Running));
        assert!(!OperationState::Aborted.can_transition_to(OperationState::Aborted));
        assert!(!OperationState::Completed.can_transition_to(OperationState::Completed));
        assert!(OperationState::WaitingForCI.can_transition_to(OperationState::Validating));
        assert!(OperationState::Paused.can_transition_to(OperationState::Validating));
        assert!(OperationState::Validating.can_transition_to(OperationState::Running));
        assert!(!OperationState::Validating.can_transition_to(OperationState::Completed));
        assert!(!OperationState::Running.can_transition_to(OperationState::Created));
    }
}
