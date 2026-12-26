mod agent_http;
mod framework;
mod machine_core;
mod machine_diagnostic;
mod machine_files;
mod machine_terminal;
mod project;

use std::sync::Arc;

use crate::command::{Command, Deps};

pub(crate) use agent_http::{get_pzagent, map_pzagent_terminal_http_error};
pub use framework::framework_commands;
pub use project::project_commands;

pub fn machine_commands(deps: &Deps) -> Vec<Arc<dyn Command>> {
    if deps.bridge.is_none() {
        return Vec::new();
    }
    let mut cmds = Vec::new();
    cmds.extend(machine_core::core_machine_commands(deps));
    cmds.extend(machine_files::file_machine_commands(deps));
    cmds.extend(machine_terminal::terminal_machine_commands(deps));
    cmds.extend(machine_diagnostic::diagnostic_machine_commands(deps));
    cmds
}
