mod handle_command;
use handle_command::ShouldStopEventLoop;
use reqwest::header;

use super::{
    ServerCommandError, TaskManagerCommand, handle::Handle, process_registry::ProcessRegistry,
};
use crate::daemon::{
    CommandReceiver,
    config::TaskConfig,
    config_state::{ActiveConfig, ConfigState, ErrorParsingConfigFile},
    process_handler::{LogReceiver, LogSender, NominativeStatus, StatusReceiver},
};
use std::{collections::HashMap, time::Duration};
use std::{collections::hash_map, sync::Arc};
use tokio::{
    sync::{
        Mutex,
        mpsc::{self, UnboundedSender, unbounded_channel},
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

        let _ = self.routine_stopped_sender.send(());
    }

    async fn start_tasks(&mut self, tasks: &HashMap<String, Arc<TaskConfig>>) {
        for task_config in tasks.values() {
            self.processes
                .start_task(task_config, &self.status_sender, &self.log_sender)
                .await;
        }
    }

    async fn post_ntfy_updates(
        processes: &ProcessRegistry,
        ntfy_updates_buffer: HashMap<String, Vec<NominativeStatus>>,
    ) {
        for (task_name, statuses) in ntfy_updates_buffer.into_iter() {
            let Some(url) = processes
                .get_task_config_for_process(&task_name)
                .await
                .and_then(|task_config| task_config.ntfy_url().clone())
            else {
                continue;
            };

            let message = statuses
                .into_iter()
                .fold(format!("{task_name} new statuses:\n"), |acc, status| {
                    acc + status.to_string().as_str() + "\n"
                });

            if let Err(err) = reqwest::Client::new()
                .post(&url)
                .header(header::CONTENT_TYPE, "text/plain; charset=utf-8")
                .body(message)
                .send()
                .await
            {
                logging::log_with_msg(
                    format!("POST request for notification failed for url {url}"),
                    &err,
                    logging::LogLevel::Error,
                )
            }
        }
    }

    async fn listen_for_status(
        mut status_receiver: StatusReceiver,
        processes: Arc<ProcessRegistry>,
    ) {
        let (mut tx, rx) = unbounded_channel();
        tokio::spawn(Self::log_statuses(rx, Arc::clone(&processes)));
        while let Some(status) = status_receiver.recv().await {
            if tx.send(status.clone()).is_err() {
                let (new_tx, new_rx) = unbounded_channel();
                tokio::spawn(Self::log_statuses(new_rx, Arc::clone(&processes)));
                tx = new_tx;
                tx.send(status.clone())
                    .expect("receiver was dropped and shouldn't have");
            }

            // Do stuff with status here

            logging::info!("A process changed status {status}");
            processes
                .store_status_and_join_task_if_terminated(status)
                .await;
        }
    }

    async fn log_statuses(mut status_receiver: StatusReceiver, processes: Arc<ProcessRegistry>) {
        let mut ntfy_updates_buffer: HashMap<String, Vec<NominativeStatus>> = HashMap::new();

        const MAX_UPDATE_BATCH_SIZE: u8 = 20;
        for _ in 0..MAX_UPDATE_BATCH_SIZE {
            tokio::select! {
                biased;

                _ = tokio::time::sleep(Duration::from_millis(400)) => { break }

                maybe_status = status_receiver.recv() => {
                    let Some(status) = maybe_status else {
                        break;
                    };

                    match ntfy_updates_buffer.entry(status.process_id.task_name.clone()) {
                        hash_map::Entry::Occupied(mut entry) => entry.get_mut().push(status),
                        hash_map::Entry::Vacant(entry) => {entry.insert(vec![status]);},
                    }
                }
            }
        }
        drop(status_receiver);

        Self::post_ntfy_updates(&processes, ntfy_updates_buffer).await;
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
            let (should_stop_event_loop, result_to_send) = match self.handle_command(command).await
            {
                Ok(ShouldStopEventLoop::True) => (true, Ok(())),
                Ok(ShouldStopEventLoop::False) => (false, Ok(())),
                Err(err) => (false, Err(err)),
            };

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
