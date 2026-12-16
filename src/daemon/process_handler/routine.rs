use super::{
    Handle, KillCommandReceiver, LogSender, ReloadEventReceiver, Status, StatusSender, command,
};
use crate::daemon::{
    config::{TaskConfig, task::AutoRestart},
    output_file::OutputFile,
    process::ProcessId,
    process_handler::{Log, LogType, Outputs},
};
use libc::{signal::kill, unistd::umask};
use signal::Signal;
use std::{
    io::ErrorKind::{self, NotFound},
    panic,
    process::Stdio,
    sync::Arc,
};
use tokio::{
    io::{AsyncBufRead, AsyncBufReadExt, Error},
    process::{Child, Command},
    sync::mpsc,
    time::{Duration, sleep},
};
use user::UserError;
#[cfg(not(debug_assertions))]
use user::{check_user_exists, create_user, switch_user};

#[derive(Debug, thiserror::Error)]
pub enum SpawnError {
    #[error("Failed to spawn child")]
    ChildSpawn(#[from] Error),
    #[error("Failed to de-escalate child process")]
    Deescalation(#[from] UserError),
}

pub struct Routine {
    status_sender: StatusSender,
    log_sender: LogSender,
    kill_command_receiver: KillCommandReceiver,
    reload_event_receiver: ReloadEventReceiver,
    config: Arc<TaskConfig>,
    start_attempts: u32,
    command: Command,
    process_id: ProcessId,
    kill_command_received: bool,
    instance_id: usize,
}

enum ShouldRestart {
    True,
    WaitThenRestart,
    False,
}

impl Routine {
    pub fn spawn(
        config: Arc<TaskConfig>,
        status_sender: StatusSender,
        log_sender: LogSender,
        process_id: ProcessId,
        instance_id: usize,
    ) -> Handle {
        let (kill_command_sender, kill_command_receiver) = mpsc::channel(1);
        let (reload_event_sender, reload_event_receiver) = mpsc::channel(1);
        let command = command::create_command(&config);

        let join_handle = tokio::spawn(async move {
            Self {
                config,
                log_sender,
                status_sender,
                kill_command_receiver,
                reload_event_receiver,
                start_attempts: 0,
                command,
                process_id,
                kill_command_received: false,
                instance_id,
            }
            .routine()
            .await
        });
        Handle::new(join_handle, kill_command_sender, reload_event_sender)
    }

    async fn routine(mut self) {
        loop {
            let status = self.run_task().await;

            let should_try_restart = match self.should_try_restart(&status).await {
                ShouldRestart::True => true,
                ShouldRestart::WaitThenRestart => {
                    sleep(Duration::from_millis(500)).await;
                    true
                }
                ShouldRestart::False => false,
            };

            self.status_sender.send_new_status_to_task_manager(status);
            if self.kill_command_received || !should_try_restart {
                self.status_sender
                    .send_new_status_to_task_manager(Status::NotRestarting {
                        instance_id: self.instance_id,
                    });
                break;
            }
        }
    }

    async fn run_task(&mut self) -> Status {
        match self.child_spawn() {
            Ok(child) => {
                self.status_sender
                    .send_new_status_to_task_manager(Status::Starting);
                self.handle_running_child(child).await
            }
            Err(err) => match err {
                SpawnError::ChildSpawn(err) => match err.kind() {
                    NotFound => Status::ImpossibleToStartProcess {
                        error: err.to_string(),
                        error_kind: err.kind().to_string(),
                        cmd: self.config.cmd.to_string(),
                    },
                    _ => Status::FailedToStartProcess {
                        error: err.to_string(),
                        error_kind: err.kind().to_string(),
                        cmd: self.config.cmd.to_string(),
                    },
                },
                SpawnError::Deescalation(user_error) => Status::FailedToDeescalate { user_error },
            },
        }
    }

    async fn handle_running_child(&mut self, mut child: Child) -> Status {
        let outputs = Outputs::new(&mut child);
        let listen_task = tokio::spawn(Self::listen(
            outputs,
            Arc::clone(self.config.stdout()),
            Arc::clone(self.config.stderr()),
            self.log_sender.clone(),
            self.process_id.clone(),
        ));

        loop {
            let maybe_status = tokio::select! {
                wait_status = Self::wait_for_child(
                    &mut child,
                    *self.config.start_time(),
                    &mut self.status_sender,
                ) => {
                     Some(wait_status)
                }

                new_config = self.reload_event_receiver.recv() => {
                    self.config = new_config.expect("reload_event_receiver channel closed");
                    None
                }

                _ = self.kill_command_receiver.recv() => {
                    self.kill_command_received = true;
                    Some(Self::kill_subprocess(
                        &mut child,
                        self.config.stop_signal(),
                        self.config.stop_time(),
                    ).await)
                }
            };

            if let Some(status) = maybe_status {
                listen_task
                    .await
                    .expect("error while listening task's output");
                return status;
            }
        }
    }

    async fn kill_subprocess(child: &mut Child, stop_signal: &Signal, stop_time: &u32) -> Status {
        if let Some(pid) = child.id() {
            unsafe { kill(-(pid as i32), *stop_signal as i32) };
        };

        tokio::select! {
            status = child.wait() => {
                Status::Exited(status.expect("error waiting for child after sending stop signal"))
            }
            _ = tokio::time::sleep(Duration::from_secs(*stop_time as u64)) => {
                // sending SIGKILL signal to force a process to stop
                // SIGKILL cannot be caught by the subprocess and constitutes a way to force processes to stop
                if let Some(pid) = child.id() {
                    unsafe { kill(-(pid as i32), Signal::SIGKILL as i32) };
                }
                Status::Exited(child.wait().await.expect("error waiting for child after sending SIGTERM"))
            }
        }
    }

    async fn wait_for_child(
        child: &mut Child,
        start_time: u32,
        status_sender: &mut StatusSender,
    ) -> Status {
        if start_time != 0 {
            tokio::select! {
                _ = tokio::time::sleep(Duration::from_secs(start_time as u64)) => {}

                // Wait for process to terminate or crash before start_time
                exit_status = child.wait() => {
                    return Status::ErrorDuringStartup(
                        exit_status.expect("Failed to get exit status"),
                    );
                }
            }
        }

        status_sender.send_new_status_to_task_manager(Status::Running);
        // Wait for process to terminate or crash
        Status::Exited(child.wait().await.expect("error waiting for child"))
    }

    /// Condition for restart:
    /// - The task could not be spawned:
    ///   - `ImpossibleToStartProcess` (e.g. executable not found): return false,
    ///     retrying can never succeed
    ///   - `WouldBlock` (e.g. process table full): retry indefinitely with a
    ///     short wait between attempts, it is transient and may resolve on its own
    ///   - any other spawn failure (`FailedToStartProcess`): same budget as a
    ///     startup crash (see below)
    /// - The task crashed before `config.start_time` seconds elapsed
    ///   (`ErrorDuringStartup`), or could not be spawned (non-`WouldBlock`):
    ///   retry until the initial attempt plus `config.start_retries` retries
    ///   have all been used (the count resets whenever the task starts successfully)
    ///
    /// - The task exited after a proper start:
    ///   - `config.auto_restart` is `false`: Return false (we don't want to restart)
    ///   - `config.auto_restart` is `unexpected` and the exit status is in `config.exit-codes`: Return false (we don't want to restart)
    ///   - otherwise return true (we want to restart)
    async fn should_try_restart(&mut self, status: &Status) -> ShouldRestart {
        match status {
            Status::FailedToStartProcess { error_kind, .. }
                if *error_kind == ErrorKind::WouldBlock.to_string() =>
            {
                ShouldRestart::WaitThenRestart
            }

            Status::FailedToStartProcess { .. } | Status::ErrorDuringStartup(_) => {
                if self.start_attempts <= *self.config.start_retries() {
                    ShouldRestart::True
                } else {
                    ShouldRestart::False
                }
            }

            Status::ImpossibleToStartProcess { .. } => ShouldRestart::False,

            _ => {
                self.start_attempts = 0;

                match *self.config.auto_restart() {
                    AutoRestart::False => ShouldRestart::False,
                    AutoRestart::OnFailure => {
                        if self.is_expected_status(status) {
                            ShouldRestart::False
                        } else {
                            ShouldRestart::True
                        }
                    }
                    AutoRestart::True => ShouldRestart::True,
                }
            }
        }
    }

    fn is_expected_status(&self, status: &Status) -> bool {
        if let Status::Exited(exit_status) = status {
            match exit_status.code() {
                Some(exit_status) => self.config.exit_codes().contains(&(exit_status as u8)),
                None => false,
            }
        } else {
            false
        }
    }

    /// Spawns the child and upgrades the start_attempts counter
    fn child_spawn(&mut self) -> Result<Child, SpawnError> {
        self.start_attempts += 1;
        let config_umask = *self.config.umask();
        let workdir = self.config.working_dir().clone();
        #[cfg(not(debug_assertions))]
        let user = match user::check_user_exists(&self.config.user)? {
            Some(user) => user,
            None => {
                return Err(SpawnError::Deescalation(UserError::UserNotFound {
                    username: self.config.user.to_owned(),
                }));
            }
        };

        let child = unsafe {
            self.command
                .process_group(0)
                .pre_exec(move || {
                    umask(config_umask);
                    #[cfg(not(debug_assertions))]
                    user::switch_user(user.uid, user.gid)
                        .inspect_err(|err| logging::log(err, logging::LogLevel::Error))
                        .unwrap();
                    std::env::set_current_dir(workdir.as_str())
                })
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?
        };
        Ok(child)
    }

    ///  Listens to the outputs of a child process and logs them.
    ///
    ///  This function reads from both stdout and stderr streams of a child process,
    ///  splitting the output by newlines and logging each line as it arrives.
    ///
    ///  The function uses `tokio::select!` to concurrently read from both streams,
    ///  continuing until either stream is exhausted (read returns 0 bytes) or an
    ///  error occurs. After the main loop exits, it flushes any remaining data that
    ///  may not have been terminated by a newline character.
    ///
    ///  # Arguments
    ///
    ///  * `outputs` - An `Outputs` struct containing the stdout and stderr handles
    ///    from the child process.
    ///
    ///  # Panics
    ///
    ///  Will panic if the log sender has been dropped, which would indicate a
    ///  critical failure in the channel communication.
    async fn listen(
        outputs: Outputs,
        stdout_file: Arc<OutputFile>,
        stderr_file: Arc<OutputFile>,
        log_sender: LogSender,
        process_id: ProcessId,
    ) {
        let stdout = outputs.stdout;
        let stderr = outputs.stderr;

        tokio::join!(
            listen_and_log(
                stdout,
                log_sender.clone(),
                stdout_file,
                LogType::Stdout,
                &process_id
            ),
            listen_and_log(
                stderr,
                log_sender,
                stderr_file,
                LogType::Stderr,
                &process_id
            ),
        );
    }
}

async fn listen_and_log<R: AsyncBufRead + Unpin>(
    mut output: R,
    mut sender: LogSender,
    output_file: Arc<OutputFile>,
    log_type: LogType,
    id: &ProcessId,
) {
    loop {
        let mut buffer = Vec::new();
        let bytes_read = output.read_until(b'\n', &mut buffer).await;

        match bytes_read {
            Ok(0) => break,
            Ok(_) => {
                Log::new(log_type, &buffer, id)
                    .dispatch_log(&mut sender, Arc::clone(&output_file))
                    .await;
            }
            Err(err) => {
                eprintln!("Taskmaster error: {id}: Error encountered while reading stderr: {err}");
                break;
            }
        }
    }
}
