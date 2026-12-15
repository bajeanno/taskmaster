use serializable_error::SerializableError;

use crate::daemon::config_state::ConfigStateBuilder;
use crate::daemon::{ConfigFileLoadOutcome, TestDir};
use std::error::Error;
use std::sync::Arc;
use std::{assert_matches, io};

use super::{
    ActiveConfig, ConfigState, DEFAULT_TASKS_FILE, InitFile, InitFileError, LoadType,
    RestoreConfigFileError,
};

const VALID_YAML: &str = r#"tasks:
  testprog:
    cmd: "sleep 30"
    num-procs: 2"#;

fn expect_active(state: &ConfigState) -> Arc<crate::daemon::config::Config> {
    match state {
        ConfigState::Active(active_config) => Arc::clone(&active_config.config),
        _ => panic!("expected Active config state"),
    }
}

#[test]
fn test_init_file_new_uses_default_paths() {
    let init_file = InitFile::new();
    assert_eq!(init_file.default_config_file_path, DEFAULT_TASKS_FILE);
}

#[test]
fn test_init_file_ron_round_trip() {
    let init_file = InitFile {
        default_config_file_path: "/tmp/default.yaml".to_string(),
    };
    let serialized = ron::to_string(&init_file).unwrap();
    let deserialized: InitFile = ron::from_str(&serialized).unwrap();
    assert_eq!(deserialized.default_config_file_path, "/tmp/default.yaml");
}

#[test]
fn test_from_content_activates_config() {
    let state = ConfigState::from_content(VALID_YAML.to_string(), "".to_string());
    let config = expect_active(&state);
    assert!(config.tasks.contains_key("testprog"));
}

#[test]
fn test_error_display_messages() {
    let open_err = InitFileError::Open {
        io_error: SerializableError::new(io::Error::other("boom")),
    };
    assert_eq!(
        open_err.to_string(),
        format!(
            "Failed to open taskmaster init file at {}",
            super::INIT_FILE
        )
    );
    assert_eq!(open_err.source().unwrap().to_string(), "boom");
    let parse_err = InitFileError::Parse {
        ron_spanned_error: SerializableError::new(ron::from_str::<InitFile>("[").unwrap_err()),
    };
    assert_eq!(
        parse_err.to_string(),
        format!(
            "Failed to parse taskmaster init file at {}",
            super::INIT_FILE
        )
    );
    assert!(parse_err.source().is_some());
}

#[test]
fn test_load_config_temp_config_returns_active_with_file_path() {
    let tmp = TestDir::new("temp_config");
    let tasks_path = tmp.write("tasks.yaml", VALID_YAML);
    let state = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(tasks_path.clone()))
        .load()
        .unwrap();
    match state {
        ConfigState::Active(ActiveConfig {
            config,
            config_file_path,
            config_file_load_outcome,
        }) => {
            assert!(config.tasks.contains_key("testprog"));
            assert_eq!(config_file_path, tasks_path);
            assert_eq!(
                config_file_load_outcome,
                crate::daemon::config::ConfigFileLoadOutcome::Loaded
            );
        }
        _ => panic!("expected Active config state"),
    }
}

#[test]
fn test_load_config_use_current_reloads_current_file() {
    let tmp = TestDir::new("use_current");
    let tasks_path = tmp.write("tasks.yaml", VALID_YAML);
    let active = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(tasks_path.clone()))
        .load()
        .unwrap();
    let reloaded = active.reload_config(LoadType::UseCurrent).unwrap();
    match reloaded {
        ConfigState::Active(ActiveConfig {
            config,
            config_file_path,
            config_file_load_outcome,
        }) => {
            assert!(config.tasks.contains_key("testprog"));
            assert_eq!(config_file_path, tasks_path);
            assert_eq!(
                config_file_load_outcome,
                crate::daemon::config::ConfigFileLoadOutcome::Loaded
            );
        }
        _ => panic!("expected Active config state"),
    }
}

#[test]
fn test_load_config_missing_file_creates_template() {
    let tmp = TestDir::new("missing_file_creates_template");
    let missing_path = tmp.join("not_created.yaml");
    let state = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(missing_path.clone()))
        .load()
        .unwrap();
    match state {
        ConfigState::Active(ActiveConfig {
            config,
            config_file_path,
            config_file_load_outcome,
        }) => {
            assert!(config.tasks.contains_key("template_task"));
            assert_eq!(config_file_path, missing_path);
            assert_eq!(
                config_file_load_outcome,
                ConfigFileLoadOutcome::DefaultConfigCreated
            );
        }
        _ => panic!("expected Active config state"),
    }
}

#[test]
fn test_load_config_invalid_yaml_returns_load_error() {
    let tmp = TestDir::new("invalid_yaml");
    let tasks_path = tmp.write("tasks.yaml", "not: [valid");
    let state = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(tasks_path.clone()))
        .load()
        .unwrap();
    assert_matches!(state, ConfigState::LoadError { .. });
}

#[test]
fn test_load_type_default_is_use_default() {
    assert!(matches!(LoadType::default(), LoadType::UseDefault));
}

#[test]
fn test_reload_config_from_load_error_uses_its_file_path() {
    let tmp = TestDir::new("reload_from_load_error");
    let tasks_path = tmp.write("tasks.yaml", "not: [valid");
    let state = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(tasks_path.clone()))
        .load()
        .unwrap();
    assert_matches!(state, ConfigState::LoadError { .. });

    std::fs::write(&tasks_path, VALID_YAML).unwrap();
    let reloaded = state.reload_config(LoadType::UseCurrent).unwrap();
    match reloaded {
        ConfigState::Active(ActiveConfig {
            config,
            config_file_path,
            config_file_load_outcome,
        }) => {
            assert!(config.tasks.contains_key("testprog"));
            assert_eq!(config_file_path, tasks_path);
            assert_eq!(config_file_load_outcome, ConfigFileLoadOutcome::Loaded);
        }
        _ => panic!("expected Active config state"),
    }
}

#[test]
fn test_restore_config_file_active_rewrites_file() {
    let tmp = TestDir::new("restore_active");
    let tasks_path = tmp.write("tasks.yaml", VALID_YAML);
    let state = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(tasks_path.clone()))
        .load()
        .unwrap();

    std::fs::write(&tasks_path, "garbage: [").unwrap();
    state.restore_config_file().unwrap();

    let (config, _) = crate::daemon::config::Config::from_file_path(&tasks_path).unwrap();
    assert!(config.tasks.contains_key("testprog"));
}

#[test]
fn test_restore_config_file_load_error_returns_bad_config() {
    let tmp = TestDir::new("restore_load_error");
    let tasks_path = tmp.write("tasks.yaml", "not: [valid");
    let state = ConfigStateBuilder::new()
        .load_type(LoadType::TempConfig(tasks_path))
        .load()
        .unwrap();
    assert_matches!(state, ConfigState::LoadError { .. });
    assert_matches!(
        state.restore_config_file(),
        Err(RestoreConfigFileError::BadConfig)
    );
}
