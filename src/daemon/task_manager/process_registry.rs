use std::{collections::HashMap, sync::Arc};

use logging::info;
use tokio::sync::{Mutex, mpsc::UnboundedSender};

use super::{ServerCommandError, status::TasksManagerStatus};
use crate::daemon::{
    config::{ConfigFileLoadOutcome, TaskConfig},
    process::Process,
    process_handler::{LogSender, NominativeStatus, Status},
};

// TODO: remove that
#[allow(dead_code)]
pub struct ProcessRegistry(Mutex<HashMap<String, Vec<Process>>>);

// TODO: remove that
#[allow(dead_code)]
impl ProcessRegistry {
    pub fn new() -> Arc<Self> {
        Arc::new(Self(Mutex::new(HashMap::new())))
    }

    pub async fn start_task(
        &self,
        task_config: &Arc<TaskConfig>,
        status_sender: &UnboundedSender<NominativeStatus>,
        log_sender: &LogSender,
    ) {
        let mut process_registry = self.0.lock().await;
        match process_registry.get_mut(task_config.name()) {
            Some(process_vec) => {
                process_vec
                    .iter_mut()
                    .for_each(|p| p.start(status_sender, log_sender));
            }
            None => {
                process_registry.insert(
                    task_config.name().clone(),
                    self.create_processes_vec(task_config, status_sender, log_sender)
                        .await,
                );
            }
        }
    }

    async fn create_processes_vec(
        &self,
        task_config: &Arc<TaskConfig>,
        status_sender: &UnboundedSender<NominativeStatus>,
        log_sender: &LogSender,
    ) -> Vec<Process> {
        (0..*task_config.num_procs() as usize)
            .map(|id| Process::new(task_config.clone(), id).auto_start(status_sender, log_sender))
            .collect()
    }

    pub async fn stop_task(
        &self,
        task_name: impl AsRef<str> + Into<String>,
    ) -> Result<(), ServerCommandError> {
        let mut processes = self.0.lock().await;

        for process in processes
            .get_mut(task_name.as_ref())
            .ok_or_else(|| ServerCommandError::NoSuchtask(task_name.into()))?
            .iter_mut()
        {
            process.stop_and_join_if_running().await;
        }
        Ok(())
    }

    pub async fn stop_and_remove_task(&self, task_name: &str) -> Result<(), ServerCommandError> {
        let mut processes = self.0.lock().await;

        for process in processes
            .get_mut(task_name)
            .ok_or_else(|| ServerCommandError::NoSuchtask(task_name.into()))?
            .iter_mut()
        {
            process.stop_and_join_if_running().await;
        }
        processes.remove(task_name);
        Ok(())
    }

    pub async fn stop_and_join_all_processes(&self) {
        let mut processes = self.0.lock().await;

        for process in processes
            .iter_mut()
            .flat_map(|(_, process_vec)| process_vec.iter_mut())
        {
            process.stop_and_join_if_running().await;
        }
    }

    pub async fn list_processes(
        &self,
        config_file_load_outcome: ConfigFileLoadOutcome,
    ) -> TasksManagerStatus {
        self.0.lock().await.values().fold(
            TasksManagerStatus::new(config_file_load_outcome),
            |mut acc, processes| {
                let Some(first_process) = processes.first() else {
                    unreachable!(
                        "Should always have at least one process. Having 0 should lead to a \
                         parsing error"
                    );
                };

                acc.push(
                    &first_process.task_config(),
                    processes
                        .iter()
                        .map(|process| process.nominative_status.clone())
                        .collect(),
                );

                acc
            },
        )
    }

    pub async fn get_task_config_for_process(&self, key: &str) -> Option<Arc<TaskConfig>> {
        Some(Arc::clone(
            &self.0.lock().await.get(key)?.first()?.task_config(),
        ))
    }

    pub async fn update_processes_task_data(&self, task_name: &str, new_config: &Arc<TaskConfig>) {
        for process in self
            .0
            .lock()
            .await
            .get_mut(task_name)
            .expect("task is absent from processes")
            .iter_mut()
        {
            process.update_task_config(Arc::clone(new_config)).await;
        }
    }

    pub async fn handle_num_procs_diff(
        &self,
        new_task_config: &Arc<TaskConfig>,
        current_num_procs: usize,
        new_num_procs: usize,
        task_name: &str,
        status_sender: &UnboundedSender<NominativeStatus>,
        log_sender: &LogSender,
    ) {
        let procs_delta = current_num_procs as isize - new_num_procs as isize;

        if procs_delta > 0 {
            info!(
                "stopping {} processes for task {}",
                procs_delta.abs(),
                new_task_config.name()
            );
            // new_num_procs cannot be 0 as it's checked in the parsing
            let mut processes_hashmap = self.0.lock().await;
            let process_vec = processes_hashmap.get_mut(task_name).unwrap();
            for process in process_vec.iter_mut().rev().take(procs_delta as usize) {
                process.stop_and_join_if_running().await;
            }
            process_vec.truncate(new_num_procs);

            for process in process_vec.iter_mut() {
                process
                    .update_task_config(Arc::clone(new_task_config))
                    .await;
                process.auto_start_on_reload(status_sender, log_sender);
            }
        } else if procs_delta < 0 {
            info!(
                "starting {} new processes for task {}",
                procs_delta.abs(),
                new_task_config.name()
            );
            let mut lock = self.0.lock().await;
            let Some(process_vec) = lock.get_mut(task_name) else {
                panic!("task is uninitialized");
            };

            for id in current_num_procs..new_num_procs {
                process_vec.push(Process::new(Arc::clone(new_task_config), id));
            }

            for process in process_vec.iter_mut() {
                process
                    .update_task_config(Arc::clone(new_task_config))
                    .await;
                process.auto_start_on_reload(status_sender, log_sender);
            }
        }
    }

    pub async fn store_status_and_join_task_if_terminated(
        &self,
        nominative_status: NominativeStatus,
    ) {
        let mut processes = self.0.lock().await;
        let process_id = nominative_status.process_id.clone();
        if let Some(processes) = processes.get_mut(&process_id.task_name)
            && let Some(process) = processes.get_mut(process_id.id)
        {
            if let Status::NotRestarting { instance_id } = nominative_status.status
                && process.instance_id() == instance_id
            {
                process.join_if_running().await;
            }
            process.nominative_status = nominative_status;
        }
    }

    #[cfg(test)]
    pub fn as_inner(&self) -> &Mutex<HashMap<String, Vec<Process>>> {
        &self.0
    }
}
