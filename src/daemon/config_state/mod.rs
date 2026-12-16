mod init_file;
use init_file::InitFile;
pub use init_file::InitFileError;

#[cfg(test)]
mod tests;

use logging::info;

use crate::daemon::config::{ConfigFileLoadOutcome, ParseError};
use crate::daemon::{config::Config, config_state::ConfigState::Active};
use serializable_error::SerializableError;
use std::{fs::OpenOptions, sync::Arc};

#[cfg(not(debug_assertions))]
use {
    crate::{Error, get_taskmaster_group_id, get_taskmaster_user_id},
    std::os::unix::fs::chown,
};

const INIT_FILE: &str = "/etc/taskmaster.d/taskmaster.ron";
pub const DEFAULT_TASKS_FILE: &str = "/etc/taskmaster.d/taskmaster.yaml";

pub struct ConfigStateBuilder {
    load_type: Option<LoadType>,
}

impl ConfigStateBuilder {
    pub fn new() -> Self {
        Self { load_type: None }
    }

    pub fn load_type(mut self, load_type: LoadType) -> Self {
        self.load_type = Some(load_type);
        self
    }

    pub fn load(self) -> Result<ConfigState, InitFileError> {
        ConfigState::load_config(ConfigState::resolve_config_file_path(
            None,
            self.load_type.unwrap_or(LoadType::UseDefault),
        )?)
    }
}

#[derive(Debug)]
pub enum ConfigState {
    Active(ActiveConfig),
    LoadError(ErrorParsingConfigFile),
}

#[derive(Debug)]
pub struct ActiveConfig {
    pub config: Arc<Config>,
    pub config_file_path: String,
    pub config_file_load_outcome: ConfigFileLoadOutcome,
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, thiserror::Error)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[error("Error parsing config file")]
pub struct ErrorParsingConfigFile {
    #[source]
    pub error: ParseError,
    pub config_file_path: String,
}

#[derive(serde::Serialize, serde::Deserialize, Default)]
pub enum LoadType {
    #[default]
    UseDefault,
    UseCurrent,
    NewDefault(String),
    TempConfig(String),
}

#[derive(Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub enum RestoreConfigFileError {
    #[error("Cannot serialize active config")]
    Serialize {
        #[source]
        serde_yaml_error: SerializableError,
    },
    #[error("Cannot open config file ({file_path})")]
    Open {
        #[source]
        io_error: SerializableError,
        file_path: String,
    },
    #[error("Restore command called while no active config has been loaded")]
    BadConfig,
}

impl ConfigState {
    #[cfg(test)]
    pub fn from_content(content: String, file_path: String) -> Self {
        use std::io::Cursor;

        let config = Config::from_reader(Cursor::new(content)).expect("Parse error");
        Self::Active(ActiveConfig {
            config: Arc::new(config),
            config_file_path: file_path,
            config_file_load_outcome: ConfigFileLoadOutcome::Loaded,
        })
    }

    pub fn from_default_config_file() -> Result<Self, InitFileError> {
        Self::from_config_file(LoadType::UseDefault)
    }

    pub fn from_config_file(reload_command: LoadType) -> Result<Self, InitFileError> {
        ConfigStateBuilder::new().load_type(reload_command).load()
    }

    #[cfg(not(debug_assertions))]
    fn ensure_config_file_permissions(config_file_path: String) -> Result<(), Error> {
        {
            let taskmaster_uid = get_taskmaster_user_id().inspect_err(|err| {
                logging::log_with_msg(
                    "Taskmaster couldn't ensure permissions for the config file. \
                     To fix the issue please reload or restart the daemon",
                    err,
                    logging::LogLevel::Warning,
                )
            })?;
            let taskmaster_gid = get_taskmaster_group_id().inspect_err(|err| {
                logging::log_with_msg(
                    "Taskmaster couldn't ensure permissions for the config file. \
                     To fix the issue please reload or restart the daemon",
                    err,
                    logging::LogLevel::Warning,
                )
            })?;
            let _ = chown(config_file_path, Some(taskmaster_uid), Some(taskmaster_gid))
                .inspect_err(|err| {
                    logging::log_with_msg(
                        "Taskmaster couldn't ensure permissions for the config file. \
                 To fix the issue please reload or restart the daemon",
                        err,
                        logging::LogLevel::Warning,
                    )
                });
            Ok(())
        }
    }

    fn load_config(config_file_path: String) -> Result<Self, InitFileError> {
        #[cfg(not(debug_assertions))]
        let file_path = config_file_path.to_owned();

        let result = match Config::from_file_path(&config_file_path) {
            Ok((config, config_file_load_outcome)) => Ok(Self::Active(ActiveConfig {
                config: Arc::new(config),
                config_file_path,
                config_file_load_outcome,
            })),
            Err(err) => Ok(Self::LoadError(ErrorParsingConfigFile {
                error: err,
                config_file_path,
            })),
        };

        #[cfg(not(debug_assertions))]
        let _ = Self::ensure_config_file_permissions(file_path.to_owned());

        result
    }

    pub fn reload_config(&self, reload_command: LoadType) -> Result<Self, InitFileError> {
        let config_file_path = Self::resolve_config_file_path(Some(self), reload_command)?;
        Self::load_config(config_file_path)
    }

    fn resolve_config_file_path(
        current_state: Option<&ConfigState>,
        reload_command: LoadType,
    ) -> Result<String, InitFileError> {
        Ok(match reload_command {
            LoadType::UseDefault => {
                let path = InitFile::fetch()?.default_config_file_path;
                info!("Loading the default config file at {path}");
                path
            }
            LoadType::UseCurrent => {
                let path = match current_state {
                    Some(Active(ActiveConfig {
                        config_file_path, ..
                    })) => config_file_path.clone(),
                    Some(ConfigState::LoadError(ErrorParsingConfigFile {
                        config_file_path,
                        ..
                    })) => config_file_path.clone(),
                    None => InitFile::fetch()?.default_config_file_path,
                };
                info!("Loading current config file at {path}");
                path
            }
            LoadType::NewDefault(path) => {
                info!("Changing default config file path to {path}");
                InitFile::from(path.clone()).flush()?;
                path
            }
            LoadType::TempConfig(path) => {
                info!("Loading temporary configuration at {path}");
                path
            }
        })
    }

    pub fn restore_config_file(&self) -> Result<(), RestoreConfigFileError> {
        match self {
            Active(active_config) => {
                let file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(active_config.config_file_path.as_str())
                    .map_err(|err| RestoreConfigFileError::Open {
                        io_error: SerializableError::new(err),
                        file_path: active_config.config_file_path.clone(),
                    })?;
                active_config.config.to_writer(file).map_err(|err| {
                    RestoreConfigFileError::Serialize {
                        serde_yaml_error: SerializableError::new(err),
                    }
                })?;
            }
            ConfigState::LoadError { .. } => {
                return Err(RestoreConfigFileError::BadConfig);
            }
        }
        Ok(())
    }
}
