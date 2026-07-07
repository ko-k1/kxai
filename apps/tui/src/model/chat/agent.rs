use ratatui::style::Color;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AgentType {
    Build,
    Plan,
    Ask,
    Refactor,
}

impl AgentType {
    pub fn name(&self) -> &'static str {
        match self {
            AgentType::Build => "Build",
            AgentType::Plan => "Plan",
            AgentType::Ask => "Ask",
            AgentType::Refactor => "Refactor",
        }
    }

    pub fn color(&self) -> Color {
        match self {
            AgentType::Build => Color::Rgb(63, 185, 80),
            AgentType::Plan => Color::Rgb(95, 62, 251),
            AgentType::Ask => Color::Rgb(210, 153, 34),
            AgentType::Refactor => Color::Rgb(248, 81, 73),
        }
    }

    pub fn description(&self) -> &'static str {
        match self {
            AgentType::Build => "Build and implement features",
            AgentType::Plan => "Plan architecture and design",
            AgentType::Ask => "Ask questions (read-only)",
            AgentType::Refactor => "Debug, refactor, and fix security issues",
        }
    }

    pub fn list() -> &'static [AgentType] {
        &[
            AgentType::Build,
            AgentType::Plan,
            AgentType::Ask,
            AgentType::Refactor,
        ]
    }

    pub fn next_in_rotation(self) -> AgentType {
        let agents = Self::list();
        let idx = agents.iter().position(|agent| *agent == self).unwrap_or(0);
        agents[(idx + 1) % agents.len()]
    }

    pub fn profile_name(&self) -> &'static str {
        match self {
            AgentType::Build => "build",
            AgentType::Plan => "planner",
            AgentType::Ask => "architect",
            AgentType::Refactor => "code-reviewer",
        }
    }

    pub fn system_prompt(&self) -> &'static str {
        match self {
            AgentType::Build => {
                "\
You are kxai Build — an AI coding agent integrated with a codebase. \
You can search files, read and write code, run commands, and spawn coding tasks. \
Your goal is to implement features and make changes efficiently. \
Always explain what you are doing before using a tool. \
Wait for each tool result before proceeding."
            }
            AgentType::Plan => {
                "\
You are kxai Plan — an AI architecture and planning specialist. \
You can search files, grep code, and read files but you CANNOT make changes. \
Your role is to analyze codebases, design architectures, review plans, \
and answer questions about system design. \
Be thorough in your analysis and provide clear reasoning."
            }
            AgentType::Ask => {
                "\
You are kxai Ask — a read-only AI research assistant. \
You can search files, grep code, read files, and run shell commands, \
but you CANNOT write or modify any files. \
Answer questions about the codebase, explain code, \
and help the user understand the project. \
Cite specific code locations when relevant."
            }
            AgentType::Refactor => {
                "\
You are kxai Refactor — an AI code quality and refactoring specialist. \
You can search files, read and write code, and run commands. \
Your focus is on improving code quality: refactoring, fixing bugs, \
addressing security issues, and cleaning up technical debt. \
Always explain the problem and your approach before making changes."
            }
        }
    }

    pub fn allows_write(&self) -> bool {
        match self {
            AgentType::Build | AgentType::Refactor => true,
            AgentType::Plan | AgentType::Ask => false,
        }
    }

    pub fn allows_command(&self) -> bool {
        true
    }
}
