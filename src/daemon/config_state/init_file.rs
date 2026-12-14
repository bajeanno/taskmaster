use std::fs::{File, OpenOptions};

use ron::ser::PrettyConfig;
use serializable_error::SerializableError;

use crate::daemon::config_state::INIT_FILE;

use super::DEFAULT_TASKS_FILE;

// InitFile is the struct that is serialized to ron (Rust Object Notation)
// and written to <INIT_FILE>
#[derive(Debug, serde::Deserialize, serde::Serialize, Clone)]
pub(super) struct InitFile {
    pub(super) default_config_file_path: String,
}

impl Default for InitFile {
    fn default() -> Self {
        Self {
            default_config_file_path: DEFAULT_TASKS_FILE.to_string(),
        }
    }
}

impl InitFile {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn flush(self) -> Result<Self, InitFileError> {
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

    pub(super) fn fetch() -> Result<Self, InitFileError> {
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
