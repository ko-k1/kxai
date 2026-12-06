use ratatui::style::Color;

use crate::theme::theme;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentType {
    /// No agent chosen: the turn answers, makes a change itself, and
    /// delegates a large one (auto mode).
    Auto,
    Build,
    Plan,
    Ask,
    Refactor,
}

impl AgentType {
    pub fn name(&self) -> &'static str {
        match self {
            AgentType::Auto => "Auto",
            AgentType::Build => "Build",
            AgentType::Plan => "Plan",
            AgentType::Ask => "Ask",
            AgentType::Refactor => "Refactor",
        }
    }

    pub fn color(&self) -> Color {
        match self {
            AgentType::Auto => theme().text,
            AgentType::Build => theme().success,
            AgentType::Plan => theme().accent,
            AgentType::Ask => theme().warn,
            AgentType::Refactor => theme().error,
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            AgentType::Auto => "Answer questions, make changes, delegate large ones",
            AgentType::Build => "Build and implement features",
            AgentType::Plan => "Plan architecture and design",
            AgentType::Ask => "Ask questions (read-only)",
            AgentType::Refactor => "Debug, refactor, and fix security issues",
        }
    }

    pub fn list() -> &'static [AgentType] {
        &[
            AgentType::Auto,
            AgentType::Build,
            AgentType::Plan,
            AgentType::Ask,
            AgentType::Refactor,
        ]
    }

    /// The agent a turn footer names, if it is one this build knows.
    pub fn from_name(name: &str) -> Option<AgentType> {
        Self::list()
            .iter()
            .copied()
            .find(|agent| agent.name() == name)
    }

    /// The agent whose daemon profile is `profile`, if this build has one.
    pub fn from_profile(profile: &str) -> Option<AgentType> {
        Self::list()
            .iter()
            .copied()
            .find(|agent| agent.profile_name() == profile)
    }

    pub fn next_in_rotation(self) -> AgentType {
        let agents = Self::list();
        let idx = agents.iter().position(|agent| *agent == self).unwrap_or(0);
        agents[(idx + 1) % agents.len()]
    }

    pub fn profile_name(&self) -> &'static str {
        match self {
            AgentType::Auto => koteli_protocol::AUTO_AGENT,
            AgentType::Build => "build",
            AgentType::Plan => "planner",
            AgentType::Ask => "architect",
            AgentType::Refactor => "code-reviewer",
        }
    }

    pub fn system_prompt(&self) -> &'static str {
        match self {
            // WHY short: the daemon's own auto prompt wins over a client's.
            AgentType::Auto => {
                "\
You are koteli. Answer questions by reading the project, and hand every \
change to files to run_coding_task."
            }
            AgentType::Build => {
                "\
You are koteli Build — an AI coding agent integrated with a codebase. \
You can search files, read and write code, and spawn coding tasks. \
Your goal is to implement features and make changes efficiently. \
Always explain what you are doing before using a tool. \
Wait for each tool result before proceeding."
            }
            AgentType::Plan => {
                "\
You are koteli Plan — an AI architecture and planning specialist. \
You can search files, grep code, and read files but you CANNOT make changes. \
Your role is to analyze codebases, design architectures, review plans, \
and answer questions about system design. \
Be thorough in your analysis and provide clear reasoning."
            }
            AgentType::Ask => {
                "\
You are koteli Ask — a read-only AI research assistant. \
You can search files, grep code, and read files, \
but you CANNOT write or modify any files. \
Answer questions about the codebase, explain code, \
and help the user understand the project. \
Cite specific code locations when relevant."
            }
            AgentType::Refactor => {
                "\
You are koteli Refactor — an AI code quality and refactoring specialist. \
You can search files and read and write code. \
Your focus is on improving code quality: refactoring, fixing bugs, \
addressing security issues, and cleaning up technical debt. \
Always explain the problem and your approach before making changes."
            }
        }
    }

    pub fn allows_write(&self) -> bool {
        match self {
            AgentType::Build | AgentType::Refactor => true,
            AgentType::Auto | AgentType::Plan | AgentType::Ask => false,
        }
    }
}
