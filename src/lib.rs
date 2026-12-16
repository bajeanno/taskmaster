mod client;
mod daemon;
mod rpc;
mod start_mode;

use std::{process::ExitCode, thread::sleep, time::Duration};

use daemonize::{Daemonized, DaemonizedOk, try_daemonized, try_daemonized_outside};
use libc::sys::types::Uid;

#[cfg(not(debug_assertions))]
use {
    group::{Group, create_group},
    libc::sys::types::Gid,
};

use logging::LogLevel;
use rustyline::error::ReadlineError;

use crate::daemon::{ClaimError, is_daemon_started};
pub use crate::start_mode::StartMode;

#[cfg(not(debug_assertions))]
const ETC_DIR: &str = "/etc/taskmaster.d";
#[cfg(not(debug_assertions))]
const VAR_DIR: &str = "/var/run/taskmaster.d";

#[derive(Debug, thiserror::Error)]
enum Error {
    #[error("Failed to parse args")]
    FailedToParseArgs(#[from] start_mode::Error),
    #[cfg(not(debug_assertions))]
    #[error("Taskmaster daemon needs to be started as root (uid 0)")]
    NotRoot,
    #[cfg(not(debug_assertions))]
    #[error("Taskmaster failed to create setup directory: {dir_name}")]
    CreateDirs {
        #[source]
        error: std::io::Error,
        dir_name: String,
    },
    #[error("Taskmaster failed to set up system group")]
    GroupError(#[from] group::GroupError),
    #[error("Taskmaster failed to set up system user")]
    UserError(#[from] user::UserError),

    // Daemon errors
    #[error("Failed to check if daemon is started")]
    CheckingIfDaemonIsStarted(#[from] ClaimError),
    #[error("Failed to start daemon")]
    StartingDaemon(#[from] daemon::Error),

    // Client errors
    #[error("Failed to connect to taskmaster daemon")]
    ConnectingToDaemon(#[from] rpc::ConnectClientError),
    #[error("Failed to check current configuration state")]
    CheckingCurrentConfigState(#[source] rpc_genie::CallError),
    #[error("Failed to init cli editor")]
    InitCliEditor(#[source] ReadlineError),
    #[error("Failed to read line from cli")]
    ReadingLine(#[source] ReadlineError),
    #[error("Error while handling command")]
    Command(#[from] client::Error),
}

/// # Safety
///
/// Only call when it is safe to call fork()
pub unsafe fn entrypoint(args: Vec<String>) -> ExitCode {
    match run(args) {
        Daemonized::InsideDaemon(Ok(())) | Daemonized::OutsideDaemon(Ok(())) => ExitCode::SUCCESS,
        Daemonized::InsideDaemon(Err(err)) => {
            match &err {
                Error::StartingDaemon(daemon::Error::RedirectingDaemonIO(err)) => {
                    logging::log_with_msg(
                        "Daemon failed to redirect it's IO",
                        &err,
                        LogLevel::Stderr,
                    )
                }
                _ => logging::log(&err, LogLevel::Error),
            }
            ExitCode::FAILURE
        }
        Daemonized::OutsideDaemon(Err(err)) => {
            logging::log(&err, LogLevel::Stderr);
            ExitCode::FAILURE
        }
    }
}

fn run(mut args: Vec<String>) -> Daemonized<(), Error, (), Error> {
    let mut maybe_rl = None;

    let start_mode = try_daemonized_outside!(StartMode::from_args(&mut args));

    let is_daemon_started = if start_mode.is_force() {
        false
    } else {
        try_daemonized_outside!(is_daemon_started())
    };

    if !is_daemon_started {
        let mut rl =
            try_daemonized_outside!(rustyline::DefaultEditor::new().map_err(Error::InitCliEditor));

        if !try_daemonized_outside!(should_start_daemon(&mut rl, &start_mode)) {
            return Daemonized::OutsideDaemon(Ok(()));
        }

        #[cfg(debug_assertions)]
        let (taskmaster_uid, taskmaster_gid) =
            (Option::<Uid>::None, unsafe { libc::unistd::getgid() });
        #[cfg(not(debug_assertions))]
        // not checking root in tests (would require sudo and hide unwanted permission errors)
        let (taskmaster_uid, taskmaster_gid) = {
            try_daemonized_outside!(check_root());
            try_daemonized_outside!(create_directories());
            let uid = try_daemonized_outside!(get_taskmaster_user_id());
            let gid = try_daemonized_outside!(get_taskmaster_group_id());
            (Some(uid), gid)
        };

        maybe_rl = Some(rl);

        match try_daemonized!(unsafe { daemon::run(start_mode, taskmaster_uid, taskmaster_gid) }) {
            DaemonizedOk::InsideDaemon(()) => return Daemonized::InsideDaemon(Ok(())),
            DaemonizedOk::OutsideDaemon(_pid) => {
                // waiting a bit for the daemon to start before starting client
                sleep(Duration::from_millis(400));
            }
        }
    }

    if !start_mode.should_start_client() {
        return Daemonized::OutsideDaemon(Ok(()));
    }

    Daemonized::OutsideDaemon(client::run(maybe_rl, args))
}

#[cfg(not(debug_assertions))] // release profile only checks for root user
fn check_root() -> Result<(), Error> {
    if unsafe { libc::unistd::getuid() } != 0 {
        Err(Error::NotRoot)?;
    }
    Ok(())
}

#[cfg(not(debug_assertions))] // release profile only creates system directories
fn create_directories() -> Result<(), Error> {
    for dir in [VAR_DIR, ETC_DIR] {
        std::fs::create_dir_all(dir).map_err(|err| Error::CreateDirs {
            error: err,
            dir_name: dir.to_string(),
        })?;
    }
    Ok(())
}

#[cfg(not(debug_assertions))]
fn get_taskmaster_user_id() -> Result<Uid, Error> {
    let user_name = "taskmaster";
    Ok(match user::check_user_exists(user_name)? {
        Some(user) => user.uid,
        None => user::create_user(user_name)?.uid,
    })
}

#[cfg(not(debug_assertions))]
fn get_taskmaster_group_id() -> Result<Gid, Error> {
    let group_name = "taskmaster";
    let gid = match Group::from_name(group_name)? {
        Some(group) => group.gid,
        None => create_group(group_name)?,
    };
    unsafe {
        libc::unistd::setgid(gid);
    }
    Ok(gid)
}

fn should_start_daemon(
    rl: &mut rustyline::DefaultEditor,
    start_mode: &StartMode,
) -> Result<bool, Error> {
    if matches!(
        start_mode,
        StartMode::Force { .. } | StartMode::Acknowledge { .. }
    ) {
        return Ok(true);
    }

    loop {
        let line = rl
            .readline(
                "Daemon is not started, type yes to start it, no to cancel the command (Y/n): ",
            )
            .map_err(Error::ReadingLine)?;

        match line.trim().to_lowercase().as_str() {
            "y" | "yes" | "" => return Ok(true),
            "n" | "no" => return Ok(false),
            _ => {
                eprintln!("Please write yes / no");
            }
        }
    }
}
