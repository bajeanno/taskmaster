mod handle;
pub use handle::Handle;
mod status;
pub use status::TasksManagerStatus;
mod process_registry;
mod routine;
pub use routine::{Routine, RoutineStoppedReceiver};

#[cfg(test)]
mod tests;

use crate::daemon::{
    config::ParseError,
    config_state::{ErrorParsingConfigFile, InitFileError, LoadType, RestoreConfigFileError},
};
use routine::Client;
use tokio::sync::oneshot;

#[derive(Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub enum ServerCommandError {
    #[error("Task not found in current config: {0}")]
    NoSuchtask(String),

    #[error("error loading config from file '{config_file_path}'")]
    FailedToLoadNewConfig {
        source: ParseError,
        config_file_path: String,
    },

    #[error("Failed to load configuration from init file")]
    InitFileError(#[from] InitFileError),

    #[error("Error restoring config file")]
    RestoringConfigFile(#[from] RestoreConfigFileError),

    #[error("Shutdown in progress")]
    ShutdownInProgress,

    #[error("Current config file is invalid")]
    InvalidConfig(#[from] ErrorParsingConfigFile),
}

// TODO remove allow dead code
#[allow(dead_code)]
pub enum TaskManagerCommand {
    ListProcesses(oneshot::Sender<TasksManagerStatus>),
    Reload(
        LoadType,
        oneshot::Sender<crate::daemon::ConfigFileLoadOutcome>,
    ),
    Starttask {
        task_name: String,
    },
    Restarttask {
        task_name: String,
    },
    Stoptask {
        task_name: String,
    },
    SubscribeTotaskEvents {
        task_name: String,
        client: Client,
    },
    UnsubscribeTotaskEvents {
        task_name: String,
        client: Client,
    },
    StopAllProcesses,
    RestoreConfigFile,
    Shutdown,
}

impl TaskManagerCommand {
    fn name(&self) -> &'static str {
        match self {
            Self::ListProcesses(_) => "list processes",
            Self::Reload(..) => "reload",
            Self::Starttask { .. } => "start task",
            Self::Restarttask { .. } => "restart task",
            Self::Stoptask { .. } => "stop task",
            Self::SubscribeTotaskEvents { .. } => "subscribe to task events",
            Self::UnsubscribeTotaskEvents { .. } => "unsubscribe from task events",
            Self::StopAllProcesses => "stop all processes",
            Self::RestoreConfigFile => "restore config file",
            Self::Shutdown => "shutdown",
        }
    }
}
