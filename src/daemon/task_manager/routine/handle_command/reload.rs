use std::sync::Arc;

use super::{Routine, ServerCommandError};
use crate::daemon::{
    ConfigFileLoadOutcome,
    config::{Config, task::TaskConfigDiff},
    config_state::{
        ActiveConfig,
        ConfigState::{self},
        ErrorParsingConfigFile, LoadType,
    },
};

impl Routine {
    pub async fn reload_config(
        &mut self,
        reload_command: LoadType,
    ) -> Result<ConfigFileLoadOutcome, ServerCommandError> {
        logging::info!("Reloading configuration");
        match self.config_state.reload_config(reload_command)? {
            ConfigState::Active(ActiveConfig {
                config: new_config,
                config_file_path: current_config_file,
                config_file_load_outcome,
            }) => {
                let current_config_state = std::mem::replace(
                    &mut self.config_state,
                    ConfigState::Active(ActiveConfig {
                        config: Arc::clone(&new_config),
                        config_file_path: current_config_file,
                        config_file_load_outcome,
                    }),
                );
                match current_config_state {
                    ConfigState::Active(ActiveConfig {
                        config: current_config,
                        ..
                    }) => self.update_processes(&current_config, &new_config).await,
                    ConfigState::LoadError(_) => self.start_tasks(&new_config.tasks).await,
                }
                Ok(config_file_load_outcome)
            }

            ConfigState::LoadError(ErrorParsingConfigFile {
                error,
                config_file_path,
            }) => {
                logging::warning!(
                    "Failed to load new configuration from {config_file_path},\
                    keeping the current configuration running: {error}"
                );
                Err(ServerCommandError::FailedToLoadNewConfig {
                    source: error,
                    config_file_path,
                })
            }
        }
    }

    // Even though we don't lock anything between the moment we stop the task
    // and the moment we remove it from the map, it is still impossible for a
    // second user to start the task after we stopped it and before we
    // remove it from the hashmap because we only handle one user command
    // at a time
    async fn update_processes(&mut self, current_config: &Arc<Config>, new_config: &Arc<Config>) {
        for (name, new_task_config) in new_config.tasks.iter() {
            match current_config.tasks.get(name) {
                Some(current_task_config) => match current_task_config.diff(new_task_config) {
                    TaskConfigDiff::NeedRestart => {
                        self.processes
                            .stop_and_remove_task(name)
                            .await
                            .expect("task should be in the processes map");
                        self.processes
                            .start_task(new_task_config, &self.status_sender, &self.log_sender)
                            .await;
                    }
                    TaskConfigDiff::NumProcsChanged { before, after } => {
                        self.processes
                            .handle_num_procs_diff(
                                new_task_config,
                                before,
                                after,
                                name,
                                &self.status_sender,
                                &self.log_sender,
                            )
                            .await;
                    }
                    TaskConfigDiff::Other => {
                        self.processes
                            .update_processes_task_data(name, new_task_config)
                            .await;
                    }
                },

                None => {
                    self.processes
                        .start_task(new_task_config, &self.status_sender, &self.log_sender)
                        .await;
                }
            }
        }

        for name in current_config.tasks.keys() {
            if !new_config.tasks.contains_key(name) {
                self.processes
                    .stop_and_remove_task(name)
                    .await
                    .expect("task should be in the processes map");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;
    use std::sync::Arc;
    use std::{assert_matches, collections::HashMap};

    use signal::Signal;

    use crate::daemon::{
        ConfigFileLoadOutcome, TestDir,
        config::task::{AutoRestart, Command},
        config_state::{
            ActiveConfig, ConfigState, ConfigStateBuilder, DEFAULT_TASKS_FILE,
            ErrorParsingConfigFile, LoadType,
        },
        process_handler::{LogReceiver, Status, StatusReceiver},
        task_manager::{process_registry::ProcessRegistry, routine::Routine},
    };
    use tokio::sync::{Mutex, mpsc, oneshot};

    const CURRENT_CONFIG: &str = r#"tasks:
    unchanged:
        cmd: "sleep 30"
        auto-start: true
    changed_increased:
        cmd: "sleep 30"
        num-procs: 1
        auto-start: true
    changed_decreased:
        cmd: "sleep 30"
        num-procs: 2
        auto-start: true
    changed_auto-start:
        cmd: "sleep 30"
        num-procs: 1
        auto-start: false
    removed:
        cmd: "sleep 30"
        auto-start: true"#;

    const NEW_CONFIG: &str = r#"tasks:
    unchanged:
        cmd: "sleep 30"
        auto-start: true
    changed_increased:
        cmd: "sleep 30"
        num-procs: 2
        auto-start: true
        auto-start-on-reload: true
    changed_decreased:
        cmd: "sleep 30"
        num-procs: 1
        auto-start: true
        auto-start-on-reload: true
    changed_auto-start:
        cmd: "sleep 30"
        num-procs: 1
        auto-start: false
    added:
        cmd: "sleep 30"
        auto-start: true"#;

    fn config(content: &str) -> Arc<crate::daemon::config::Config> {
        match ConfigState::from_content(content.to_string(), "".to_string()) {
            ConfigState::Active(active_config) => active_config.config,
            ConfigState::LoadError(ErrorParsingConfigFile {
                error,
                config_file_path,
            }) => panic!("config from '{config_file_path}' should parse: {error}"),
        }
    }

    async fn test_routine(
        current_config: &Arc<crate::daemon::config::Config>,
    ) -> (Routine, StatusReceiver, LogReceiver) {
        let (routine_stopped_sender, _routine_stopped_receiver) = oneshot::channel();
        let (status_sender, status_receiver) = mpsc::unbounded_channel();
        let (log_sender, log_receiver) = mpsc::unbounded_channel();
        let (_command_sender, command_receiver) = mpsc::unbounded_channel();

        let mut routine = Routine {
            processes: ProcessRegistry::new(),
            config_state: ConfigState::Active(ActiveConfig {
                config: Arc::clone(current_config),
                config_file_path: DEFAULT_TASKS_FILE.to_string(),
                config_file_load_outcome: ConfigFileLoadOutcome::Loaded,
            }),
            clients: Arc::new(Mutex::new(HashMap::new())),
            command_receiver,
            log_sender,
            status_sender,
            routine_stopped_sender,
        };
        routine.start_tasks(&current_config.tasks).await;

        (routine, status_receiver, log_receiver)
    }

    #[tokio::test]
    async fn reload_keeps_unchanged_tasks_running() {
        let current_config = config(CURRENT_CONFIG);
        let new_config = config(NEW_CONFIG);

        let (mut routine, _status_receiver, _log_receiver) = test_routine(&current_config).await;

        let unchanged_ids_before: Vec<usize> = routine
            .processes
            .as_inner()
            .lock()
            .await
            .get("unchanged")
            .unwrap()
            .iter()
            .map(|process| process.instance_id())
            .collect();
        let changed_ids_before: Vec<usize> = routine
            .processes
            .as_inner()
            .lock()
            .await
            .get("changed_increased")
            .unwrap()
            .iter()
            .map(|process| process.instance_id())
            .collect();

        routine
            .processes
            .stop_task("changed_decreased")
            .await
            .unwrap();
        routine
            .processes
            .stop_task("changed_increased")
            .await
            .unwrap();

        routine.update_processes(&current_config, &new_config).await;
        {
            let process_registry = routine.processes.as_inner();
            let processes = process_registry.lock().await;

            let unchanged = processes
                .get("unchanged")
                .expect("unchanged task should stay registered");
            assert_eq!(
                unchanged
                    .iter()
                    .map(|process| process.instance_id())
                    .collect::<Vec<_>>(),
                unchanged_ids_before,
                "unchanged task must not be restarted on reload"
            );
            assert!(
                unchanged.iter().all(|process| process.is_running()),
                "unchanged task must keep running on reload"
            );

            let changed = processes
                .get("changed_increased")
                .expect("changed task should be re-registered");
            assert_ne!(
                changed
                    .iter()
                    .map(|process| process.instance_id())
                    .collect::<Vec<_>>(),
                changed_ids_before,
                "changed task must be restarted on reload"
            );

            let changed = processes
                .get("changed_decreased")
                .expect("changed task should be re-registered");
            assert_ne!(
                changed
                    .iter()
                    .map(|process| process.instance_id())
                    .collect::<Vec<_>>(),
                changed_ids_before,
                "changed task must be restarted on reload"
            );
            assert!(
                !processes
                    .get("changed_auto-start")
                    .unwrap()
                    .iter()
                    .any(|p| p.is_running()),
                "changed_increased task must not be running on reload"
            );
            assert!(
                processes
                    .get("changed_increased")
                    .unwrap()
                    .iter()
                    .all(|p| p.is_running()),
                "changed_increased task must be running on reload"
            );
            assert!(
                processes
                    .get("changed_decreased")
                    .unwrap()
                    .iter()
                    .all(|p| p.is_running()),
                "changed_decreased task must be running on reload"
            );

            assert!(
                processes.contains_key("added"),
                "new task must be started on reload"
            );
            assert!(
                !processes.contains_key("removed"),
                "removed task must be stopped on reload"
            );
        }

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_num_procs_increase_preserves_existing_processes() {
        let current_yaml = r#"tasks:
    scale:
        cmd: "sleep 30"
        num-procs: 2
        auto-start: true
        auto-start-on-reload: true"#;

        let increase_yaml = r#"tasks:
    scale:
        cmd: "sleep 30"
        num-procs: 3
        auto-start: true
        auto-start-on-reload: true"#;

        let current_config = config(current_yaml);
        let increase_config = config(increase_yaml);

        let (mut routine, _status_receiver, _log_receiver) = test_routine(&current_config).await;

        // initial state: 2 procs
        let before_ids: Vec<usize> = routine
            .processes
            .as_inner()
            .lock()
            .await
            .get("scale")
            .unwrap()
            .iter()
            .map(|p| p.instance_id())
            .collect();
        assert_eq!(before_ids.len(), 2);

        // increase to 3: existing indices 0 and 1 should not be restarted
        routine
            .update_processes(&current_config, &increase_config)
            .await;

        let process_registry = routine.processes.as_inner();
        let procs_lock = process_registry.lock().await;
        let scale_procs = procs_lock.get("scale").expect("scale should exist");
        assert_eq!(scale_procs.len(), 3);
        assert_eq!(
            scale_procs[0].instance_id(),
            before_ids[0],
            "existing proc index 0 must not be restarted on scale up"
        );
        assert_eq!(
            scale_procs[1].instance_id(),
            before_ids[1],
            "existing proc index 1 must not be restarted on scale up"
        );
        assert!(
            scale_procs.iter().all(|p| p.is_running()),
            "all procs should be running after scale up"
        );
        drop(procs_lock);

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_num_procs_decrease_preserves_remaining_processes() {
        let current_yaml = r#"tasks:
    scale:
        cmd: "sleep 30"
        num-procs: 2
        auto-start: true"#;

        let decrease_yaml = r#"tasks:
    scale:
        cmd: "sleep 30"
        num-procs: 1
        auto-start: true"#;

        let current_config = config(current_yaml);
        let decrease_config = config(decrease_yaml);

        let (mut routine, _status_receiver, _log_receiver) = test_routine(&current_config).await;

        // initial state: 2 procs
        let before_ids: Vec<usize> = routine
            .processes
            .as_inner()
            .lock()
            .await
            .get("scale")
            .unwrap()
            .iter()
            .map(|p| p.instance_id())
            .collect();
        assert_eq!(before_ids.len(), 2);
        // decrease to 1: remaining index 0 should not be restarted
        routine
            .update_processes(&current_config, &decrease_config)
            .await;

        let process_registry = routine.processes.as_inner();
        let procs_lock = process_registry.lock().await;
        let scale_procs = procs_lock
            .get("scale")
            .expect("scale should exist after decrease");
        assert_eq!(scale_procs.len(), 1);
        assert_eq!(
            scale_procs[0].instance_id(),
            before_ids[0],
            "index 0 must still be the original instance after scale down"
        );
        assert!(
            scale_procs.iter().all(|p| p.is_running()),
            "remaining proc should be running after scale down"
        );
        drop(procs_lock);

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_updates_config_on_non_destructive_changes() {
        let current_yaml = r#"tasks:
  app:
    cmd: "sleep 30"
    num-procs: 1
    auto-start: true
    exit-codes: [0]
    start-retries: 1
    stop-time: 2
    stop-signal: "SIGTERM"
    auto-restart: false
    clear-env: true"#;

        let new_yaml = r#"tasks:
  app:
    cmd: "sleep 30"
    num-procs: 1
    auto-start: true
    exit-codes: [0, 2]
    start-retries: 5
    stop-time: 10
    stop-signal: "SIGINT"
    auto-restart: true
    clear-env: true"#;

        let current_config = config(current_yaml);
        let new_config = config(new_yaml);

        let (mut routine, _status_receiver, _log_receiver) = test_routine(&current_config).await;

        let before_id = routine
            .processes
            .as_inner()
            .lock()
            .await
            .get("app")
            .unwrap()
            .first()
            .unwrap()
            .instance_id();
        assert!(
            routine
                .processes
                .as_inner()
                .lock()
                .await
                .get("app")
                .unwrap()
                .first()
                .unwrap()
                .is_running()
        );

        routine.update_processes(&current_config, &new_config).await;

        {
            let process_registry = routine.processes.as_inner();
            let processes = process_registry.lock().await;
            let process = processes.get("app").unwrap().first().unwrap();
            assert_eq!(
                process.instance_id(),
                before_id,
                "process must not be restarted on a non-destructive reload"
            );
            assert!(
                process.is_running(),
                "process must keep running on a non-destructive reload"
            );

            let updated_config = process.task_config();
            assert_eq!(*updated_config.exit_codes(), vec![0, 2]);
            assert_eq!(*updated_config.start_retries(), 5);
            assert_eq!(*updated_config.stop_time(), 10);
            assert_eq!(updated_config.stop_signal(), &Signal::SIGINT);
            assert_eq!(*updated_config.auto_restart(), AutoRestart::True);
            assert!(updated_config.clear_env());
        }

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_restarts_task_on_destructive_changes() {
        let current_yaml = r#"tasks:
  app:
    cmd: "sleep 30"
    auto-start: true"#;

        let new_yaml = r#"tasks:
  app:
    cmd: "sleep 31"
    auto-start: true"#;

        let current_config = config(current_yaml);
        let new_config = config(new_yaml);

        let (mut routine, _status_receiver, _log_receiver) = test_routine(&current_config).await;

        let before_id = routine
            .processes
            .as_inner()
            .lock()
            .await
            .get("app")
            .unwrap()
            .first()
            .unwrap()
            .instance_id();

        routine.update_processes(&current_config, &new_config).await;

        {
            let process_registry = routine.processes.as_inner();
            let processes = process_registry.lock().await;
            let process = processes.get("app").unwrap().first().unwrap();
            assert_ne!(
                process.instance_id(),
                before_id,
                "process must be restarted on a destructive reload"
            );
            assert!(
                process.is_running(),
                "restarted process must be running after reload"
            );
            assert_eq!(
                process.task_config().cmd(),
                &Command::from_str("sleep 31").unwrap(),
                "process must run with the reloaded command"
            );
        }

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_updates_config_of_stopped_process_without_starting_it() {
        let current_yaml = r#"tasks:
  app:
    cmd: "sleep 30"
    num-procs: 1
    auto-start: true
    start-retries: 1"#;

        let new_yaml = r#"tasks:
  app:
    cmd: "sleep 30"
    num-procs: 1
    auto-start: true
    auto-start-on-reload: false
    start-retries: 5"#;

        let current_config = config(current_yaml);
        let new_config = config(new_yaml);

        let (mut routine, _status_receiver, _log_receiver) = test_routine(&current_config).await;

        routine.processes.stop_task("app").await.unwrap();
        assert!(
            !routine
                .processes
                .as_inner()
                .lock()
                .await
                .get("app")
                .unwrap()
                .first()
                .unwrap()
                .is_running()
        );

        routine.update_processes(&current_config, &new_config).await;

        {
            let process_registry = routine.processes.as_inner();
            let processes = process_registry.lock().await;
            let process = processes.get("app").unwrap().first().unwrap();
            assert_eq!(
                *process.task_config().start_retries(),
                5,
                "stopped process must still receive the reloaded config"
            );
            assert!(
                !process.is_running(),
                "stopped process must not be started by a non-destructive reload"
            );
        }

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_non_destructive_change_is_propagated_to_running_subroutine() {
        let current_yaml = r#"tasks:
  app:
    cmd: "sh -c 'sleep 0.1; exit 1'"
    num-procs: 1
    auto-start: true
    auto-restart: unexpected
    exit-codes: [1]"#;

        let new_yaml = r#"tasks:
  app:
    cmd: "sh -c 'sleep 0.1; exit 1'"
    num-procs: 1
    auto-start: true
    auto-restart: unexpected
    exit-codes: [0]"#;

        let current_config = config(current_yaml);
        let new_config = config(new_yaml);

        let (mut routine, mut status_receiver, _log_receiver) = test_routine(&current_config).await;

        assert_matches!(
            status_receiver.recv().await.unwrap().status,
            Status::RoutineStarting,
            "expected the initial task to start"
        );
        assert_matches!(
            status_receiver.recv().await.unwrap().status,
            Status::Starting,
            "expected the initial task to start"
        );
        assert_matches!(
            status_receiver.recv().await.unwrap().status,
            Status::Running,
            "expected the initial task to be running"
        );

        routine.update_processes(&current_config, &new_config).await;

        // The reloaded config makes exit code 1 unexpected, so once the
        // task exits the subroutine must restart it instead of giving up.
        // Skip any statuses (e.g. the extra Running emitted when the config is
        // received) until the task exits.
        let mut status = status_receiver.recv().await.unwrap().status;
        while !matches!(status, Status::Exited(_)) {
            status = status_receiver.recv().await.unwrap().status;
        }

        assert_matches!(
            status_receiver.recv().await.unwrap().status,
            Status::Starting,
            "subroutine must restart the process using the reloaded config"
        );
        assert_matches!(
            status_receiver.recv().await.unwrap().status,
            Status::Running,
            "restarted process must be running"
        );

        routine.processes.stop_and_join_all_processes().await;
    }

    #[tokio::test]
    async fn reload_from_load_error_state_starts_tasks() {
        let tmp = TestDir::new("reload_from_load_error_state");
        let bad_path = tmp.write("bad.yaml", "not: [valid");
        let good_path = tmp.write(
            "good.yaml",
            r#"tasks:
  app:
    cmd: "sleep 30"
    auto-start: true"#,
        );

        let load_error_state = ConfigStateBuilder::new()
            .load_type(LoadType::TempConfig(bad_path))
            .load()
            .unwrap();
        assert_matches!(load_error_state, ConfigState::LoadError { .. });

        let (routine_stopped_sender, _routine_stopped_receiver) = oneshot::channel();
        let (status_sender, _status_receiver) = mpsc::unbounded_channel();
        let (log_sender, _log_receiver) = mpsc::unbounded_channel();
        let (_command_sender, command_receiver) = mpsc::unbounded_channel();

        let mut routine = Routine {
            processes: ProcessRegistry::new(),
            config_state: load_error_state,
            clients: Arc::new(Mutex::new(HashMap::new())),
            command_receiver,
            log_sender,
            status_sender,
            routine_stopped_sender,
        };

        let outcome = routine
            .reload_config(LoadType::TempConfig(good_path))
            .await
            .unwrap();
        assert_eq!(outcome, ConfigFileLoadOutcome::Loaded);
        assert_matches!(routine.config_state, ConfigState::Active { .. });

        {
            let processes = routine.processes.as_inner().lock().await;
            let app = processes
                .get("app")
                .expect("task should be started after reload from LoadError state");
            assert!(app.iter().all(|p| p.is_running()));
        }

        routine.processes.stop_and_join_all_processes().await;
    }
}
