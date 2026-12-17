#[cfg(test)]
mod tests;

mod error;
mod pid_file;
pub use error::ClaimError;

use signal::Signal;
use std::thread::sleep;
use tokio::net::unix::pid_t;

use crate::{
    daemon::claim_pid::{CheckInstanceAlive::ParsePgrep, pid_file::PidFileLock},
    rpc::RPC_UNIX_SOCKET_PATH,
    start_mode::StartMode,
};

use libc::signal::kill;
use std::{
    io::{self},
    os::raw::c_int,
    process::{Command, Stdio},
    str::FromStr,
    time::Duration,
};

#[cfg(not(test))]
const PID_FILE: &str = "/var/run/taskmaster.d/taskmaster.pid";
#[cfg(test)]
const PID_FILE: &str = "target/tests/pid/taskmaster.pid";

#[derive(Debug, thiserror::Error)]
pub enum CheckInstanceAlive {
    #[error("Failed to parse output of pgrep")]
    ReadPids(#[source] io::Error),
    #[error("Failed to parse pid from pgrep output")]
    SpawnPgrep(#[source] io::Error),
    #[error("Failed to parse pgrep output")]
    ParsePgrep(#[source] <i32 as FromStr>::Err),
}

enum AliveProcessFound {
    Yes,
    No,
}

#[derive(Debug)]
pub struct Claim {
    file: PidFileLock,
}

impl Claim {
    pub fn is_claimed() -> Result<bool, ClaimError> {
        match Self::get_running_pid() {
            Ok(Some(_)) => Ok(true),
            Ok(None) => Ok(false),
            Err(ClaimError::OpenFile(err)) if matches!(err.kind(), io::ErrorKind::NotFound) => {
                Ok(false)
            }
            Err(err) => Err(err),
        }
    }

    pub fn new(start_mode: StartMode) -> Result<Self, ClaimError> {
        Self::new_at(PID_FILE, start_mode)
    }

    fn new_at(pid_file_path: &str, start_mode: StartMode) -> Result<Self, ClaimError> {
        let mut pid_file = PidFileLock::open(pid_file_path)?;

        pid_file.with_lock(|file| {
            if let Some(pid) = file.read_pid()? {
                match start_mode {
                    StartMode::Force { .. } => {
                        logging::warning!(
                            "Force start: another instance is running (pid {pid}), killing it"
                        );
                        Self::kill_running_instance(pid as c_int)?;
                        let _ = std::fs::remove_file(RPC_UNIX_SOCKET_PATH);
                    }

                    StartMode::Acknowledge { .. } | StartMode::Classic => {
                        Err(ClaimError::OtherInstanceRunning)?
                    }
                }
            }
            file.write_pid()?;

            Ok(())
        })?;

        logging::info!("Claimed pid file at {pid_file_path}");
        Ok(Self { file: pid_file })
    }

    pub fn release_claim(self) {
        // Drop implementation does the logic required to release the claim so we can leave this
        // empty
    }

    fn get_running_pid() -> Result<Option<u32>, ClaimError> {
        PidFileLock::open_read_only(PID_FILE)?.lock()?.read_pid()
    }

    fn kill_running_instance(pid: c_int) -> Result<(), CheckInstanceAlive> {
        if cfg!(debug_assertions) {
            // Not checking process name in debug mode as integration tests will be named "test-.."
            unsafe { kill(pid, Signal::SIGKILL as c_int) };
            return Ok(());
        }

        if let AliveProcessFound::Yes = Self::is_there_an_instance_running(pid)? {
            unsafe { Self::signal_running_instance(pid, Signal::SIGTERM) };
            sleep(Duration::from_millis(100));
        }
        if let AliveProcessFound::Yes = Self::is_there_an_instance_running(pid)? {
            unsafe { Self::signal_running_instance(pid, Signal::SIGKILL) };
        }
        while let AliveProcessFound::Yes = Self::is_there_an_instance_running(pid)? {
            sleep(Duration::from_millis(50));
        }

        Ok(())
    }

    unsafe fn signal_running_instance(pid: pid_t, signal: Signal) {
        unsafe { kill(pid, signal as c_int) };
    }

    fn is_there_an_instance_running(pid: pid_t) -> Result<AliveProcessFound, CheckInstanceAlive> {
        let output = Command::new("pgrep")
            .arg("taskmaster")
            .stdout(Stdio::piped())
            .spawn()
            .map_err(CheckInstanceAlive::SpawnPgrep)?
            .wait_with_output()
            .map_err(CheckInstanceAlive::ReadPids)?;

        for line in String::from_utf8_lossy(&output.stdout).lines() {
            let pgrep_pid = line.parse::<i32>().map_err(ParsePgrep)?;

            if pid == pgrep_pid {
                return Ok(AliveProcessFound::Yes);
            }
        }
        Ok(AliveProcessFound::No)
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        match self.file.lock().map(|mut file| file.truncate()) {
            Ok(_) => {}
            Err(err) => logging::log_with_msg(
                "Error while clearing pid file",
                &err,
                logging::LogLevel::Error,
            ),
        }
    }
}
