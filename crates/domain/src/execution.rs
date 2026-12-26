//! Execution authorization modes shared by every interface.

use std::fmt;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ExecutionMode {
    Safe,
    Interactive,
    Automated,
}

impl ExecutionMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Safe => "safe",
            Self::Interactive => "interactive",
            Self::Automated => "automated",
        }
    }

    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "safe" => Some(Self::Safe),
            "interactive" => Some(Self::Interactive),
            "automated" => Some(Self::Automated),
            _ => None,
        }
    }
}

impl fmt::Display for ExecutionMode {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

#[cfg(test)]
mod tests {
    use super::ExecutionMode;

    #[test]
    fn execution_modes_round_trip_configuration_names() {
        for mode in [
            ExecutionMode::Safe,
            ExecutionMode::Interactive,
            ExecutionMode::Automated,
        ] {
            assert_eq!(ExecutionMode::parse(mode.as_str()), Some(mode));
        }
        assert_eq!(ExecutionMode::parse("dry-run"), None);
    }
}
