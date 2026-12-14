mod reload;

use super::{Client, Routine, ServerCommandError, TaskManagerCommand};
use crate::daemon::{
    config::TaskConfig,
    config_state::{
        ActiveConfig,
        ConfigState::{self, Active},
    },
};
use std::sync::Arc;

pub enum ShouldStopEventLoop {
    True,
    False,
}

impl Routine {
    pub async fn handle_command(
        &mut self,
        command: TaskManagerCommand,
    ) -> Result<ShouldStopEventLoop, ServerCommandError> {
        match command {
            TaskManagerCommand::ListProcesses(list_sender) => {
                let config_file_load_outcome =
                    self.get_active_config_file()?.config_file_load_outcome;

                list_sender
                    .send(
                        self.processes
                            .list_processes(config_file_load_outcome)
                            .await,
                    )
                    .expect("Receiver should never be dropped");
            }

            TaskManagerCommand::Reload(reload_args, result_sender) => {
                result_sender
                    .send(self.reload_config(reload_args).await?)
                    .expect("Receiver should never be dropped");
            }

            TaskManagerCommand::Starttask { task_name } => {
                self.get_active_config_file()?;

                self.handle_start_task_command(task_name).await?;
            }

            TaskManagerCommand::Restarttask { task_name } => {
                self.get_active_config_file()?;

                self.processes.stop_task(&task_name).await?;
                self.handle_start_task_command(task_name).await?;
            }

            TaskManagerCommand::Stoptask { task_name } => {
                self.get_active_config_file()?;

                self.processes.stop_task(task_name).await?;
            }

            TaskManagerCommand::SubscribeTotaskEvents { task_name, client } => {
                self.get_active_config_file()?;

                self.handle_subscribe_to_task_events(task_name, client)
                    .await?;
            }

            TaskManagerCommand::UnsubscribeTotaskEvents { task_name, client } => {
                self.get_active_config_file()?;

                self.handle_unsubscribe_to_task_events(task_name, client)
                    .await?;
            }

            TaskManagerCommand::StopAllProcesses => {
                self.get_active_config_file()?;

                self.processes.stop_and_join_all_processes().await;
            }

            TaskManagerCommand::RestoreConfigFile => {
                self.get_active_config_file()?;

                self.config_state.restore_config_file()?;
            }

            TaskManagerCommand::Shutdown => {
                self.processes.stop_and_join_all_processes().await;
                return Ok(ShouldStopEventLoop::True);
            }
        }
        Ok(ShouldStopEventLoop::False)
    }

    fn get_active_config_file(&self) -> Result<&ActiveConfig, ServerCommandError> {
        match &self.config_state {
            ConfigState::LoadError(invalid_config) => {
                Err(ServerCommandError::InvalidConfig(invalid_config.clone()))
            }
            ConfigState::Active(active_config) => Ok(active_config),
            ConfigState::Uninitialized => unreachable!(
                "ConfigState should never be Uninitialized by the point the routine that listens \
                 for events is started"
            ),
        }
    }

    async fn handle_start_task_command(
        &mut self,
        task_name: String,
    ) -> Result<(), ServerCommandError> {
        let task_config = self
            .get_task_config(task_name.as_str())
            .ok_or(super::ServerCommandError::NoSuchtask(task_name))?;
        self.processes
            .start_task(&task_config, &self.status_sender, &self.log_sender)
            .await;
        Ok(())
    }

    async fn handle_subscribe_to_task_events(
        &mut self,
        task_name: String,
        client: Client,
    ) -> Result<(), ServerCommandError> {
        self.clients
            .lock()
            .await
            .get(&task_name)
            .ok_or(super::ServerCommandError::NoSuchtask(task_name))?
            .add(client);
        Ok(())
    }

    async fn handle_unsubscribe_to_task_events(
        &mut self,
        task_name: String,
        client: Client,
    ) -> Result<(), ServerCommandError> {
        self.clients
            .lock()
            .await
            .get(&task_name)
            .ok_or(super::ServerCommandError::NoSuchtask(task_name))?
            .remove(client);
        Ok(())
    }

    fn get_task_config(&self, task_name: &str) -> Option<Arc<TaskConfig>> {
        if let Active(active_config) = &self.config_state {
            active_config.config.tasks.get(task_name).map(Arc::clone)
        } else {
            None
        }
    }
}
