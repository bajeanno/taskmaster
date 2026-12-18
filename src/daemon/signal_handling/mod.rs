mod signal_channel;

use crate::daemon::{config_state::LoadType, task_manager::Handle};
use signal::Signal;
use signal_channel::SignalChannel;
use std::{
    ffi::{CStr, CString, c_char, c_int},
    sync::Arc,
};
use tokio::sync::oneshot;

unsafe extern "C" {
    /// Declares sighandler for SIGHUP, SIGTERM and SIGINT
    ///
    /// This function is implemented inside interface.c file (this is C code linking with the Rust binary)
    ///
    /// # Return value
    /// - On Success -> `NULL`
    /// - On Failure -> Result of `strerror(errno)` that doesn't need to be freed
    fn declare_sighandlers() -> *const c_char;
}

#[derive(Debug, thiserror::Error)]
pub enum SignalError {
    #[error("error binding signal handler: sigaction failed: {0:?}")]
    SigAction(CString),

    #[error("Signal channel was broken")]
    Channel(#[from] signal_channel::ChannelError),
}

#[allow(unused)]
#[unsafe(no_mangle)]
extern "C" fn on_signal(signum: c_int) {
    unsafe {
        SignalChannel::send(signum);
    };
}

/// Creates the self-pipe and installs taskmaster's signal handlers. The pipe is created first so
/// that the handler installed below is only ever able to perform a raw `write`.
fn install_sighandlers() -> Result<SignalChannel, SignalError> {
    let channel = SignalChannel::init();

    unsafe {
        let errno = declare_sighandlers();
        if !errno.is_null() {
            return Err(SignalError::SigAction(CStr::from_ptr(errno).to_owned()));
        }
    }

    Ok(channel)
}

pub async fn handle_signals(
    tasks_manager_handle: Arc<Handle>,
    error_sender: oneshot::Sender<SignalError>,
) {
    let _channel = match install_sighandlers() {
        Ok(channel) => channel,
        Err(err) => {
            let _ = error_sender.send(err);
            return;
        }
    };
    logging::info!("Signal handlers installed");

    loop {
        match tokio::task::spawn_blocking(|| unsafe { SignalChannel::recv() })
            .await
            .expect("task panicked")
        {
            Ok(signum) => {
                if react_to_signal(signum, &tasks_manager_handle).await {
                    return;
                }
            }
            Err(err) => {
                let _ = error_sender.send(err.into());
                return;
            }
        }
    }
}

/// Returns true if a shutdown command was sent, false otherwise
async fn react_to_signal(signum: c_int, tasks_manager_handle: &Handle) -> bool {
    if let Ok(signal) = Signal::from_c_int(signum) {
        match signal {
            Signal::SIGHUP => {
                logging::info!("Received SIGHUP, reloading configuration");
                let _ = tasks_manager_handle.reload(LoadType::UseCurrent).await;
            }

            Signal::SIGINT | Signal::SIGTERM => {
                logging::info!("Received {signal}, shutting down");
                let _ = tasks_manager_handle.shutdown().await;
                return true;
            }

            _ => {
                logging::warning!(
                    "Received signal {signum}, this signal is not meant to be handled by \
                    taskmaster, please open an issue with the signal name or a pull \
                    request with the solution to this issue"
                );
            }
        }
    } else {
        logging::warning!(
            "Received signal {signum} and didn't recognized it, taskmaster will ignore it. \
            Please open an issue with the signal name or a pull \
            request with the solution to this issue"
        );
    }

    false
}

#[cfg(test)]
mod test {
    use super::*;
    use libc::signal::kill;
    use std::time::Duration;
    use tokio::time::sleep;
    const TEST_SIGNAL: c_int = 2;

    async fn test_loop() {
        assert_eq!(unsafe { SignalChannel::recv().unwrap() }, TEST_SIGNAL);
    }

    async fn run_loop_and_assert_result() {
        tokio::select! {
            _ = test_loop() => {
            },
            _ = sleep(Duration::from_secs(1)) => {
                panic!("timed out waiting for signal");
            },
        }
    }

    #[tokio::test]
    async fn test_signal_handling() {
        assert!(
            install_sighandlers().is_ok(),
            "installing signal handlers must succeed"
        );

        let handle = tokio::spawn(run_loop_and_assert_result());

        let pid = std::process::id();
        unsafe {
            kill(pid as i32, TEST_SIGNAL);
        }
        let _ = handle.await;
    }
}
