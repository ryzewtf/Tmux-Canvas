/// Ord == urgency: Asking > Exited > Running > Working > Done > None.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AgentStatus {
    #[default]
    None,
    Done,
    Working,
    Running,
    /// The agent process ended; never produced by `parse`.
    Exited,
    Asking,
}

impl AgentStatus {
    /// "working"|"running"|"asking"|"done", anything else -> None. "waiting" (hooks before
    /// version 6, a minute after a turn) is Done.
    pub fn parse(s: &str) -> AgentStatus {
        match s {
            "working" => AgentStatus::Working,
            "running" => AgentStatus::Running,
            "asking" => AgentStatus::Asking,
            "done" | "waiting" => AgentStatus::Done,
            _ => AgentStatus::None,
        }
    }

    /// The statuses that wait on the person: Asking, Exited.
    pub fn needs_you(self) -> bool {
        matches!(self, AgentStatus::Asking | AgentStatus::Exited)
    }

    /// The word used in pills, bars and the jump picker.
    pub fn short(self) -> &'static str {
        match self {
            AgentStatus::None => "",
            AgentStatus::Done => "Done",
            AgentStatus::Working => "Working",
            AgentStatus::Running => "Running",
            AgentStatus::Exited => "Agent exited",
            AgentStatus::Asking => "Asking",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            AgentStatus::None => "No agent status",
            AgentStatus::Done => "Done",
            AgentStatus::Working => "Working",
            AgentStatus::Running => "Running a command",
            AgentStatus::Exited => "Exited",
            AgentStatus::Asking => "Asking",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exited_ranks_between_running_and_asking() {
        assert!(
            AgentStatus::Running < AgentStatus::Exited && AgentStatus::Exited < AgentStatus::Asking
        );
        assert_eq!(AgentStatus::parse("exited"), AgentStatus::None);
    }

    const ALL: [AgentStatus; 6] = [
        AgentStatus::None,
        AgentStatus::Done,
        AgentStatus::Working,
        AgentStatus::Running,
        AgentStatus::Exited,
        AgentStatus::Asking,
    ];

    #[test]
    fn needs_you_is_asking_exited() {
        let yes: Vec<_> = ALL.into_iter().filter(|s| s.needs_you()).collect();
        assert_eq!(yes, [AgentStatus::Exited, AgentStatus::Asking]);
    }

    #[test]
    fn short_words_match_the_wireframes() {
        let w: Vec<_> = ALL.into_iter().map(AgentStatus::short).collect();
        assert_eq!(
            w,
            ["", "Done", "Working", "Running", "Agent exited", "Asking"]
        );
    }
}
