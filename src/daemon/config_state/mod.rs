use logging::info;
use ron::ser::PrettyConfig;

use crate::daemon::config::{ConfigFileLoadOutcome, ParseError};
use crate::daemon::{config::Config, config_state::ConfigState::Active};
use serializable_error::SerializableError;
use std::fs::File;
use std::{fs::OpenOptions, sync::Arc};

const INIT_FILE: &str = "/etc/taskmaster.d/taskmaster.ron";
pub const DEFAULT_TASKS_FILE: &str = "/etc/taskmaster.d/taskmaster.yaml";

#[cfg(test)]
mod tests;

#[allow(dead_code)]
#[derive(Debug, Default)]
pub enum ConfigState {
    Active {
        config: Arc<Config>,
        config_file_path: String,
        config_file_load_outcome: ConfigFileLoadOutcome,
    },
    #[default]
    Uninitialized,
    LoadError(ErrorParsingConfigFile),
}

#[derive(serde::Serialize, serde::Deserialize, Clone, Debug, thiserror::Error)]
#[cfg_attr(test, derive(PartialEq, Eq))]
#[error("Error parsing config file")]
pub struct ErrorParsingConfigFile {
    #[source]
    pub error: ParseError,
    pub config_file_path: String,
}

// TODO remove allow dead code
#[allow(dead_code)]
#[derive(serde::Serialize, serde::Deserialize)]
pub enum ReloadType {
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

// InitFile is the struct that is serialized to ron (Rust Object Notation)
// and written to <INIT_FILE>
#[derive(Debug, serde::Deserialize, serde::Serialize, Clone)]
struct InitFile {
    default_config_file_path: String,
}

impl Default for InitFile {
    fn default() -> Self {
        Self {
            default_config_file_path: DEFAULT_TASKS_FILE.to_string(),
        }
    }
}

impl InitFile {
    fn new() -> Self {
        Self::default()
    }

    fn flush(self) -> Result<Self, InitFileError> {
        let file = OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(INIT_FILE)
            .map_err(|err| InitFileError::Open {
                io_error: SerializableError::new(err),
            })?;

        ron::Options::default()
            .to_io_writer_pretty(file, &self, PrettyConfig::new().struct_names(true))
            .expect("error serializing InitFile struct, see toml docs on Serialization failure");
        Ok(self)
    }

    fn fetch() -> Result<Self, InitFileError> {
        let file = match OpenOptions::new()
            .read(true)
            .open(INIT_FILE)
            .map_err(|err| InitFileError::Open {
                io_error: SerializableError::new(err),
            }) {
            Ok(file) => file,
            Err(_) => {
                Self::flush(Self::new())?;
                return Ok(Self::new());
            }
        };
        ron::de::from_reader::<File, InitFile>(file).map_err(|err| InitFileError::Parse {
            ron_spanned_error: SerializableError::new(err),
        })
    }
}

impl From<String> for InitFile {
    fn from(value: String) -> Self {
        Self {
            default_config_file_path: value,
        }
    }
}

#[derive(Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub enum InitFileError {
    #[error("Failed to parse taskmaster init file at {INIT_FILE}")]
    Parse {
        #[source]
        ron_spanned_error: SerializableError,
    },
    #[error("Failed to open taskmaster init file at {INIT_FILE}")]
    Open {
        #[source]
        io_error: SerializableError,
    },
}

impl ConfigState {
    #[cfg(test)]
    pub fn from_content(content: String, file_path: String) -> Self {
        use std::io::Cursor;

        let config = Config::from_reader(Cursor::new(content)).expect("Parse error");
        Self::Active {
            config: Arc::new(config),
            config_file_path: file_path,
            config_file_load_outcome: ConfigFileLoadOutcome::Loaded,
        }
    }

    pub fn from_default_config_file() -> Result<Self, InitFileError> {
        Self::from_config_file(ReloadType::UseDefault)
    }

    pub fn from_config_file(reload_command: ReloadType) -> Result<Self, InitFileError> {
        Self::default().load_config(reload_command)
    }

    pub fn load_config(&self, reload_command: ReloadType) -> Result<Self, InitFileError> {
        let config_file_path = self.get_file_path_to_use(reload_command)?;
        match Config::from_file_path(&config_file_path) {
            Ok((config, config_file_load_outcome)) => Ok(Self::Active {
                config: Arc::new(config),
                config_file_path,
                config_file_load_outcome,
            }),
            Err(err) => Ok(Self::LoadError(ErrorParsingConfigFile {
                error: err,
                config_file_path,
            })),
        }
    }

    fn get_file_path_to_use(&self, reload_command: ReloadType) -> Result<String, InitFileError> {
        Ok(match reload_command {
            ReloadType::UseDefault => {
                let path = InitFile::fetch()?.default_config_file_path;
                info!("Loading the default config file at {path}");
                path
            }
            ReloadType::UseCurrent => {
                let path = match self {
                    Active {
                        config_file_path, ..
                    } => config_file_path.clone(),
                    ConfigState::Uninitialized => InitFile::fetch()?.default_config_file_path,
                    ConfigState::LoadError {
                        config_file_path, ..
                    } => config_file_path.clone(),
                };
                info!("Loading current config file at {path}");
                path
            }
            ReloadType::NewDefault(path) => {
                info!("Changing default config file path to {path}");
                InitFile::from(path.clone()).flush()?;
                path
            }
            ReloadType::TempConfig(path) => {
                info!("Loading temporary configuration at {path}");
                path
            }
        })
    }

    pub fn restore_config_file(&self) -> Result<(), RestoreConfigFileError> {
        match self {
            Active {
                config,
                config_file_path,
                ..
            } => {
                let file = OpenOptions::new()
                    .create(true)
                    .write(true)
                    .truncate(true)
                    .open(config_file_path.as_str())
                    .map_err(|err| RestoreConfigFileError::Open {
                        io_error: SerializableError::new(err),
                        file_path: config_file_path.clone(),
                    })?;
                config
                    .to_writer(file)
                    .map_err(|err| RestoreConfigFileError::Serialize {
                        serde_yaml_error: SerializableError::new(err),
                    })?;
            }
            ConfigState::Uninitialized | ConfigState::LoadError { .. } => {
                return Err(RestoreConfigFileError::BadConfig);
            }
        }
        Ok(())
    }

    pub fn take(&mut self) -> Self {
        let mut tmp = Self::default();
        std::mem::swap(&mut tmp, self);
        tmp
    }
}
