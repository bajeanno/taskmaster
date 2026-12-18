mod handle_command;
pub use handle_command::Error;

mod shell;

use std::time::Duration;

use tokio::time::sleep;

use crate::{
    client::handle_command::handle_command,
    rpc::{self, ClientHandle},
};

enum CommandContext {
    InteractiveShell,
    CommandLine,
}

pub fn run(
    maybe_rl: Option<rustyline::DefaultEditor>,
    args: Vec<String>,
) -> Result<(), crate::Error> {
    tokio::runtime::Runtime::new()
        .expect("Failed to init tokio runtime")
        .block_on(start_client(maybe_rl, args))
}

async fn start_client(
    maybe_rl: Option<rustyline::DefaultEditor>,
    args: Vec<String>,
) -> Result<(), crate::Error> {
    let client = connect_client().await?;

    if args.is_empty() {
        shell::run(client, maybe_rl).await?;
    } else {
        handle_command(&client, args.into_iter(), CommandContext::CommandLine).await?;
    }

    Ok(())
}

async fn connect_client() -> Result<ClientHandle, crate::Error> {
    let mut i = 0;
    loop {
        match rpc::connect_client().await {
            Ok(client) => return Ok(client),
            Err(err) => {
                if i >= 4 {
                    return Err(err.into());
                }

                i += 1;
                logging::info!("Daemon not accepting connections yet (attempt {i}/5): {err}");
                sleep(Duration::from_millis(400)).await;
            }
        }
    }
}
