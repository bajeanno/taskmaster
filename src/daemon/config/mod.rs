pub mod task;
use serializable_error::SerializableError;
pub use task::TaskConfig;

mod error;
pub use error::{CreatingDefaultConfigFileError, ParseError};

use serde::de::Error;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{File, Permissions};
use std::ops::Deref;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;
use user::UserError;
#[cfg(not(debug_assertions))]
use user::check_user_exists;

use crate::daemon::config::error::PermissionError;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ConfigFileLoadOutcome {
    Loaded,
    DefaultConfigCreated,
    TemplateConfig,
}

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("Failed to parse config file")]
    Parsing(#[from] serde_yaml::Error),
    #[error("Failed to check user exists")]
    UserCheck(#[from] UserError),
}

#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
pub struct Config {
    pub tasks: HashMap<String, Arc<TaskConfig>>,
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(test, derive(PartialEq))]
#[serde(deny_unknown_fields)]
struct TmpConfig {
    #[serde(with = "::serde_with::rust::maps_duplicate_key_is_error")]
    tasks: HashMap<String, TaskConfig>,
}

impl TmpConfig {
    fn tasks(self) -> Result<HashMap<String, TaskConfig>, ConfigError> {
        self.tasks
            .into_iter()
            .map(|(name, mut task)| {
                if name.contains(|c: char| c.is_ascii_digit()) {
                    Err(serde_yaml::Error::custom(format!(
                        "task name '{name}' contains illegal characters (numerical value)",
                    )))?;
                }
                if name.starts_with("-") {
                    Err(serde_yaml::Error::custom(format!(
                        "task name '{name}' may not start with '-'"
                    )))?;
                }
                #[cfg(not(debug_assertions))]
                // de-escalation parameter `user` will be ignores on non-release builds
                check_user_exists(&task.user)?.ok_or(UserError::UserNotFound {
                    username: task.user.to_owned(),
                })?;

                *task.name_mut() = name.clone();
                Ok((name, task))
            })
            .collect()
    }

    fn template() -> Self {
        let mut config = Self {
            tasks: HashMap::new(),
        };
        config
            .tasks
            .insert("template_task".to_string(), TaskConfig::template());
        config
    }
}

impl From<Config> for TmpConfig {
    fn from(config_from: Config) -> Self {
        let mut config = Self {
            tasks: HashMap::new(),
        };
        for (name, task) in config_from.tasks {
            config.tasks.insert(name, task.deref().clone());
        }
        config
    }
}

impl Config {
    fn is_template(&self) -> bool {
        let template_tasks = TmpConfig::template()
            .tasks()
            .expect("built-in template config should be valid");

        self.tasks.len() == template_tasks.len()
            && template_tasks.iter().all(|(name, template_task)| {
                self.tasks
                    .get(name)
                    .is_some_and(|task| task.as_ref() == template_task)
            })
    }

    pub fn to_writer(&self, file: impl std::io::Write) -> Result<(), serde_yaml::Error> {
        serde_yaml::to_writer(file, &TmpConfig::from(self.clone()))?;
        Ok(())
    }

    pub fn from_reader(file: impl std::io::Read) -> Result<Config, ConfigError> {
        let tmp_config: TmpConfig = serde_yaml::from_reader(file)?;
        let config = Self {
            tasks: tmp_config
                .tasks()?
                .into_iter()
                .map(|(name, task)| (name, Arc::new(task)))
                .collect(),
        };
        Ok(config)
    }

    pub fn from_file_path(file_name: &str) -> Result<(Config, ConfigFileLoadOutcome), ParseError> {
        let (file, outcome) = {
            match File::open(file_name) {
                Ok(file) => Ok((file, ConfigFileLoadOutcome::Loaded)),
                Err(_) => {
                    serde_yaml::to_writer(
                        File::create(file_name).map_err(|err| {
                            CreatingDefaultConfigFileError::UnableToCreate {
                                file: file_name.to_string(),
                                io_error: SerializableError::new(err),
                            }
                        })?,
                        &TmpConfig::template(),
                    )
                    .map_err(|err| {
                        CreatingDefaultConfigFileError::UnableToWrite {
                            file: file_name.to_string(),
                            serde_yaml_error: SerializableError::new(err),
                        }
                    })?;
                    File::open(file_name)
                        .map(|file| (file, ConfigFileLoadOutcome::DefaultConfigCreated))
                }
            }
        }
        .map_err(|err| ParseError::OpeningFile {
            file: file_name.to_string(),
            io_error: SerializableError::new(err),
        })?;

        file.set_permissions(Permissions::from_mode(0o660))
            .map_err(|err| PermissionError {
                error: err.to_string(),
                kind: err.kind().to_string(),
                file: file_name.to_owned(),
            })?;

        Self::from_reader(file)
            .map(|config| {
                let outcome = match outcome {
                    ConfigFileLoadOutcome::Loaded if config.is_template() => {
                        ConfigFileLoadOutcome::TemplateConfig
                    }
                    outcome => outcome,
                };
                (config, outcome)
            })
            .map_err(|err| ParseError::InvalidConfig {
                file: file_name.to_string(),
                serde_yaml_error: SerializableError::new(err),
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn template_test() {
        //TmpConfig is the same type as Config but with no Arc inside the HashMap
        let content = serde_yaml::to_string(&TmpConfig::template()).unwrap();
        let mut config: TmpConfig = serde_yaml::from_str(&content).unwrap();

        for (name, task) in config.tasks.iter_mut() {
            *task.name_mut() = name.clone();
        }
        assert_eq!(config, TmpConfig::template());
    }

    #[test]
    fn existing_template_file_is_identified_during_parsing() {
        let tmp = crate::daemon::TestDir::new("existing_template_config");
        let template_yaml = serde_yaml::to_string(&TmpConfig::template()).unwrap();
        let path = tmp.write("template.yaml", &template_yaml);

        let (_, outcome) = Config::from_file_path(&path).unwrap();

        assert_eq!(outcome, ConfigFileLoadOutcome::TemplateConfig);
    }

    #[test]
    fn from_config_serialization_test() {
        let mut tasks = HashMap::new();
        let name = "task".to_string();
        tasks.insert(name.clone(), Arc::new(TaskConfig::template()));

        let original_config = Config { tasks };

        // Test From<Config> for TmpConfig
        let tmp_config = TmpConfig::from(original_config);

        // Serialize to YAML
        let serialized = serde_yaml::to_string(&tmp_config).unwrap();

        // Deserialize back to TmpConfig
        let deserialized_tmp: TmpConfig = serde_yaml::from_str(&serialized).unwrap();

        // Convert back to Config via from_reader logic and assert equality
        let final_config = Config {
            tasks: deserialized_tmp
                .tasks()
                .unwrap()
                .into_iter()
                .map(|(k, v)| (k, Arc::new(v)))
                .collect(),
        };

        // Re-wrap original for comparison (re-creating to avoid move issues)
        let mut expected_tasks = HashMap::new();
        let mut expected_task = TaskConfig::template();
        *expected_task.name_mut() = name.clone();
        expected_tasks.insert(name, Arc::new(expected_task));
        let expected_config = Config {
            tasks: expected_tasks,
        };

        assert_eq!(final_config, expected_config);
    }
}
