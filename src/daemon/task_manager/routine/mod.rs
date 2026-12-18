mod handle_command;
use handle_command::ShouldStopEventLoop;

use super::{
    ServerCommandError, TaskManagerCommand, handle::Handle, process_registry::ProcessRegistry,
};
use crate::daemon::{
    CommandReceiver,
    config::TaskConfig,
    config_state::{ActiveConfig, ConfigState, ErrorParsingConfigFile},
    process_handler::{LogReceiver, LogSender, NominativeStatus, StatusReceiver},
};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::{
    sync::{
        Mutex,
        mpsc::{self, UnboundedSender},
        oneshot,
    },
    task::JoinHandle,
};

// Mocking Client struct brought by the rpc-genie crate
pub struct Client {}

impl Client {
    fn send(&self) {}
}

type ClientMap = Arc<Mutex<HashMap<String, SubscribedClients>>>;

struct SubscribedClients;

impl SubscribedClients {
    fn add(&self, _client: Client) {}
    fn remove(&self, _client: Client) {}
    fn for_each(&self, _callback: impl FnMut(&Client)) {}
}

type RoutineStoppedSender = oneshot::Sender<()>;
pub type RoutineStoppedReceiver = oneshot::Receiver<()>;

#[allow(dead_code)] //TODO: Remove that
pub struct Routine {
    config_state: ConfigState,
    clients: ClientMap,
    processes: Arc<ProcessRegistry>,
    command_receiver: CommandReceiver,
    log_sender: LogSender,
    status_sender: UnboundedSender<NominativeStatus>,
    routine_stopped_sender: RoutineStoppedSender,
}

#[allow(dead_code)] //TODO: remove that
impl Routine {
    pub fn spawn(config_state: ConfigState) -> (Handle, JoinHandle<()>, RoutineStoppedReceiver) {
        let (routine_stopped_sender, routine_stopped_receiver) = oneshot::channel();
        let (log_sender, log_receiver) = mpsc::unbounded_channel();
        let (status_sender, status_receiver) = mpsc::unbounded_channel();
        let (command_sender, command_receiver) = mpsc::unbounded_channel();

        let join_handle = tokio::spawn(async move {
            Self {
                config_state,
                processes: ProcessRegistry::new(),
                clients: Arc::new(Mutex::new(HashMap::new())),
                command_receiver,
                log_sender,
                status_sender,
                routine_stopped_sender,
            }
            .routine(status_receiver, log_receiver)
            .await;
        });

        (
            Handle::new(command_sender),
            join_handle,
            routine_stopped_receiver,
        )
    }

    async fn routine(mut self, status_receiver: StatusReceiver, log_receiver: LogReceiver) {
        logging::info!("Task manager routine started");
        match &self.config_state {
            ConfigState::Active(ActiveConfig { config, .. }) => {
                self.start_tasks(&Arc::clone(config).tasks).await
            }
            ConfigState::LoadError(ErrorParsingConfigFile {
                error,
                config_file_path,
            }) => {
                logging::warning!(
                    "Failed to load the configuration file at {config_file_path},\
                     no task will be started until a successful reload: {error}"
                );
            }
        }

        let logs_handle = tokio::spawn(Self::listen_for_logs(log_receiver, self.clients.clone()));
        let status_handle = tokio::spawn(Self::listen_for_status(
            status_receiver,
            Arc::clone(&self.processes),
        ));
        self.event_listener().await;

        drop(self.log_sender);
        logs_handle.await.expect("listen_for_logs task panicked");
        drop(self.status_sender);
        status_handle
            .await
            .expect("listen_for_status task panicked");

        logging::info!("Task manager routine stopped");
        let _ = self.routine_stopped_sender.send(());
    }

    async fn start_tasks(&mut self, tasks: &HashMap<String, Arc<TaskConfig>>) {
        for task_config in tasks.values() {
            self.processes
                .start_task(task_config, &self.status_sender, &self.log_sender)
                .await;
        }
    }

    async fn listen_for_status(
        mut status_receiver: StatusReceiver,
        processes: Arc<ProcessRegistry>,
    ) {
        while let Some(nominative_status) = status_receiver.recv().await {
            logging::info!("{nominative_status}");
            processes
                .store_status_and_join_task_if_terminated(nominative_status)
                .await;
        }
    }

    /// logs are already written to log files, we only need to write them to the client if he asks for it
    async fn listen_for_logs(mut log_receiver: LogReceiver, clients: ClientMap) {
        while let Some(log) = log_receiver.recv().await {
            if let Some(clients) = clients.lock().await.get(&log.process_id.task_name) {
                clients.for_each(Client::send);
            }
        }
    }

    async fn event_listener(&mut self) {
        while let Some((command, sender)) = self.command_receiver.recv().await {
            let command_name = command.name();
            logging::info!("Received command: {command_name}");
            let (should_stop_event_loop, result_to_send) = match self.handle_command(command).await
            {
                Ok(ShouldStopEventLoop::True) => (true, Ok(())),
                Ok(ShouldStopEventLoop::False) => (false, Ok(())),
                Err(err) => (false, Err(err)),
            };

            if let Err(err) = &result_to_send {
                logging::warning!("Command '{command_name}' failed: {err}");
            }

            sender
                .send(result_to_send)
                .expect("Receiver should never be dropped");

            if should_stop_event_loop {
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::assert_matches;
    use std::sync::Arc;

    use crate::daemon::{config::task::TaskConfigDiff, config_state::ConfigState};

    fn task_from_yaml(content: &str, task_name: &str) -> Arc<crate::daemon::config::TaskConfig> {
        match ConfigState::from_content(content.to_string(), "".to_string()) {
            ConfigState::Active(active_config) => {
                active_config.config.tasks.get(task_name).unwrap().clone()
            }
            _ => panic!("config should parse"),
        }
    }

    #[test]
    fn test_task_diff_cmd_changed() {
        let current_yaml = r#"tasks:
  testprog:
    cmd: "sleep 30"
    num-procs: 2"#;
        let new_yaml = r#"tasks:
  testprog:
    cmd: "sleep 31"
    num-procs: 2"#;

        let current = task_from_yaml(current_yaml, "testprog");
        let new = task_from_yaml(new_yaml, "testprog");

        assert_matches!(current.diff(&new), TaskConfigDiff::NeedRestart);
    }

    #[test]
    fn test_task_diff_num_procs_changed() {
        let current_yaml = r#"tasks:
  testprog:
    cmd: "sleep 30"
    num-procs: 2"#;
        let new_yaml = r#"tasks:
  testprog:
    cmd: "sleep 30"
    num-procs: 3"#;

        let current = task_from_yaml(current_yaml, "testprog");
        let new = task_from_yaml(new_yaml, "testprog");

        match current.diff(&new) {
            TaskConfigDiff::NumProcsChanged { before, after } => {
                assert_eq!(before, 2_usize);
                assert_eq!(after, 3_usize);
            }
            _ => panic!("expected NumProcsChanged"),
        }
    }

    #[test]
    fn test_task_diff_other() {
        let current_yaml = r#"tasks:
  testprog:
    cmd: "sleep 30"
    num-procs: 2
    auto-start: false"#;
        let new_yaml = r#"tasks:
  testprog:
    cmd: "sleep 30"
    num-procs: 2
    auto-start: true"#;

        let current = task_from_yaml(current_yaml, "testprog");
        let new = task_from_yaml(new_yaml, "testprog");

        assert_matches!(current.diff(&new), TaskConfigDiff::Other);
    }
}
