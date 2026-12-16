use std::{fmt::Display, sync::Arc};

use crate::daemon::{
    config::{ConfigFileLoadOutcome, TaskConfig},
    process_handler::{NominativeStatus, Status},
};

#[allow(dead_code)]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct TasksManagerStatus {
    pub(super) list: Vec<StatusList>,
    pub config_file_load_outcome: ConfigFileLoadOutcome,
}

#[allow(dead_code)]
impl TasksManagerStatus {
    pub fn new(config_file_load_outcome: ConfigFileLoadOutcome) -> Self {
        Self {
            list: Vec::new(),
            config_file_load_outcome,
        }
    }

    pub fn push(&mut self, task_config: &Arc<TaskConfig>, list: Vec<NominativeStatus>) {
        let list = StatusList {
            list,
            task_name: task_config.name().clone(),
            command: task_config.cmd().to_string(),
        };
        self.list.push(list);
    }
}

impl Display for TasksManagerStatus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            self.list
                .iter()
                .enumerate()
                .fold(String::new(), |acc, (i, list)| {
                    format!(
                        "{acc}{} ({}):\n\t{}{}",
                        list.task_name,
                        list.command,
                        list,
                        if i == self.list.len() - 1 { "" } else { "\n\n" }
                    )
                })
        )
    }
}

#[allow(dead_code)]
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(super) struct StatusList {
    pub(super) list: Vec<NominativeStatus>,
    task_name: String,
    command: String,
}

impl StatusList {
    // TODO remove allow dead code
    #[allow(dead_code)]
    fn collect_statuses(&self) -> String {
        let mut not_running_count = 0;
        let mut routine_starting_count = 0;
        let mut starting_count = 0;
        let mut running_count = 0;
        let mut failed_to_start_count = 0;
        let mut impossible_to_start_count = 0;
        let mut failed_to_deescalate_count = 0;
        let mut startup_error_count = 0;
        let mut exited_count = 0;
        let mut not_restarting_count = 0;

        self.list.iter().for_each(|nstatus| match nstatus.status {
            Status::NotRunning => not_running_count += 1,
            Status::RoutineStarting => routine_starting_count += 1,
            Status::Starting => starting_count += 1,
            Status::Running => running_count += 1,
            Status::FailedToStartProcess { .. } => failed_to_start_count += 1,
            Status::ImpossibleToStartProcess { .. } => impossible_to_start_count += 1,
            Status::FailedToDeescalate { .. } => failed_to_deescalate_count += 1,
            Status::ErrorDuringStartup(_) => startup_error_count += 1,
            Status::Exited(_) => exited_count += 1,
            Status::NotRestarting { instance_id: _ } => not_restarting_count += 1,
        });

        let mut statuses = String::new();
        statuses = append_status(statuses, "Not running", not_running_count);
        statuses = append_status(statuses, "Routine starting", routine_starting_count);
        statuses = append_status(statuses, "Starting", starting_count);
        statuses = append_status(statuses, "Running", running_count);
        statuses = append_status(statuses, "Failed to start process", failed_to_start_count);
        statuses = append_status(
            statuses,
            "Impossible to start process",
            impossible_to_start_count,
        );
        statuses = append_status(
            statuses,
            "Failed to de-escalate",
            failed_to_deescalate_count,
        );
        statuses = append_status(statuses, "Startup error", startup_error_count);
        statuses = append_status(statuses, "Exited", exited_count);
        statuses = append_status(statuses, "Not restarting", not_restarting_count);
        statuses
    }
}

fn append_status(mut statuses: String, status_name: &str, status_count: usize) -> String {
    if status_count != 0 {
        if !statuses.is_empty() {
            statuses += ", ";
        }
        statuses += status_name;
        statuses += " -> ";
        statuses += status_count.to_string().as_str();
    }
    statuses
}

impl Display for StatusList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.collect_statuses())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::daemon::{
        process::ProcessId,
        process_handler::{NominativeStatus, Status},
    };

    fn create_tasks_yaml_content() -> String {
        r#"tasks:
    nginx:
        cmd: "/usr/bin/nginx -conf /etc/nginx.conf"
        num-procs: 4
    postgres:
        cmd: "/usr/bin/postgres"
        num-procs: 4"#
            .to_string()
    }

    #[test]
    fn status_list_print() {
        let vec = vec![
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 0,
                },
                status: Status::NotRunning,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 0,
                },
                status: Status::NotRunning,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 0,
                },
                status: Status::NotRunning,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 0,
                },
                status: Status::NotRunning,
            },
        ];
        let list = StatusList {
            list: vec,
            task_name: "nginx".to_string(),
            command: "/bin/nginx".to_string(),
        };
        assert_eq!(list.to_string(), "Not running -> 4".to_string())
    }

    #[test]
    fn process_list_print() {
        let list = vec![
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 0,
                },
                status: Status::Running,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 1,
                },
                status: Status::Starting,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 2,
                },
                status: Status::Starting,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "nginix".to_string(),
                    id: 3,
                },
                status: Status::RoutineStarting,
            },
        ];
        let list2 = vec![
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "postgres".to_string(),
                    id: 0,
                },
                status: Status::Running,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "postgres".to_string(),
                    id: 1,
                },
                status: Status::Running,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "postgres".to_string(),
                    id: 2,
                },
                status: Status::Running,
            },
            NominativeStatus {
                process_id: ProcessId {
                    task_name: "postgres".to_string(),
                    id: 3,
                },
                status: Status::Starting,
            },
        ];
        let content = create_tasks_yaml_content();
        let config =
            crate::daemon::config::Config::from_reader(std::io::Cursor::new(content)).unwrap();
        let mut process_list = TasksManagerStatus::new(ConfigFileLoadOutcome::Loaded);
        process_list.push(config.tasks.get("nginx").unwrap(), list);
        process_list.push(config.tasks.get("postgres").unwrap(), list2);
        println!("{process_list}");
        assert_eq!(
            process_list.to_string(),
            "nginx (/usr/bin/nginx [\"-conf\", \"/etc/nginx.conf\"]):\n\t\
                Routine starting -> 1, Starting -> 2, Running -> 1\n\
            \n\
            postgres (/usr/bin/postgres):\n\t\
                Starting -> 1, Running -> 3"
        )
    }
}
