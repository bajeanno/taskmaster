#[macro_use]
mod macros;
#[cfg(test)]
mod tests;

use rpc_genie::SendSingleRequest as _;

use crate::{
    client::CommandContext,
    daemon::{ConfigFileLoadOutcome, ReloadType, ServerCommandError},
    rpc::ServerStub,
};

#[derive(Debug, thiserror::Error)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub enum Error {
    #[error("Error parsing command")]
    Parsing(#[from] ParseError),
    #[error("RPC request failed")]
    Rpc(#[from] rpc_genie::CallError),
    #[error("Command failed")]
    CommandExecution(#[from] ServerCommandError),
}

#[derive(Debug, thiserror::Error)]
#[cfg_attr(test, derive(PartialEq, Eq))]
pub enum ParseError {
    #[error("Command can not be empty")]
    EmptyCommand,
    #[error("Unknown command: {0}")]
    UnknownCommand(String),
    #[error("UnexpectedArg: {0}")]
    UnexpectedArg(String),
    #[error("{arg_name} may not start with '-': found {found}")]
    InvalidDashArg {
        arg_name: &'static str,
        found: String,
    },
    #[error("Missing argument {}", if let Some(arg_name) = .0 { arg_name } else { "" })]
    MissingArgument(Option<&'static str>),
}

#[cfg_attr(test, derive(Eq, PartialEq, Debug))]
pub enum ShellAction {
    Break,
    Continue,
}

pub async fn handle_command(
    client: &impl ServerStub,
    mut args: impl Iterator<Item = String>,
    command_context: CommandContext,
) -> Result<ShellAction, Error> {
    handle_command! {
        args;

        /// Prints the status of the tasks handled by taskmaster
        "status" | "ps" => handle_status_command(client).await?,

        /// Reload config file
        "reload" => sub_commands! {
            /// Reload config file from the default config file
            "--default" => handle_reload_command(client, ReloadType::UseDefault).await?,

            /// Reload config file from the current config file
            "--current" => handle_reload_command(client, ReloadType::UseCurrent).await?,

            /// Reload config file at config_file_path and set it as the new default
            "--new-default", config_file_path => {
                handle_reload_command(client, ReloadType::NewDefault(config_file_path)).await?
            },

            /// Reload config file at config_file_path
            config_file_path => {
                handle_reload_command(client, ReloadType::TempConfig(config_file_path)).await?
            },
        },

        /// Starts the task named `task_name`
        "start", task_name => handle_start_command(client, task_name).await?,

        /// Restarts the task named `task_name`
        "restart", task_name => handle_restart_command(client, task_name).await?,

        /// Stops tasks
        "stop" => sub_commands! {
            /// Stops all tasks handled by taskmaster
            "--all" => handle_stop_all_command(client).await?,

            /// Stops the task named `task_name`
            task_name => handle_stop_command(client, task_name).await?,
        },

        /// Rewrites the active config to the last used config file
        "restore-config-file" => handle_restore_config_file_command(client).await?,

        /// Stops all tasks and shutdowns the daemon
        "shutdown" => {
            handle_shutdown_command(client).await?;
            return Ok(ShellAction::Break);
        },

        /// Exits the shell
        "exit" => {
            match command_context {
                CommandContext::CommandLine => return Err(
                    Error::Parsing(ParseError::UnknownCommand("exit".to_owned()))
                ),
                CommandContext::InteractiveShell => return Ok(ShellAction::Break),
            }
        },
    }
    Ok(ShellAction::Continue)
}

async fn handle_status_command(client: &impl ServerStub) -> Result<(), Error> {
    let status = client.status().call().await??;
    println!("{status}");
    Ok(())
}

async fn handle_reload_command(
    client: &impl ServerStub,
    reload_type: ReloadType,
) -> Result<(), Error> {
    match client.reload(reload_type).call().await?? {
        ConfigFileLoadOutcome::Loaded => println!("reload"),
        ConfigFileLoadOutcome::DefaultConfigCreated => {
            println!("reload: file was not found so a new one with a template config was created")
        }
        ConfigFileLoadOutcome::TemplateConfig => {
            println!("reload: current config contains the template config")
        }
    }
    Ok(())
}

async fn handle_start_command(client: &impl ServerStub, task_name: String) -> Result<(), Error> {
    client.start(task_name.clone()).call().await??;
    println!("{task_name} started");
    Ok(())
}

async fn handle_restart_command(client: &impl ServerStub, task_name: String) -> Result<(), Error> {
    client.restart(task_name.clone()).call().await??;
    println!("{task_name} restarted");
    Ok(())
}

async fn handle_stop_command(client: &impl ServerStub, task_name: String) -> Result<(), Error> {
    client.stop(task_name.clone()).call().await??;
    println!("{task_name} stopped");
    Ok(())
}

async fn handle_stop_all_command(client: &impl ServerStub) -> Result<(), Error> {
    client.stop_all_processes().call().await??;
    println!("stopped all tasks");
    Ok(())
}

async fn handle_restore_config_file_command(client: &impl ServerStub) -> Result<(), Error> {
    client.restore_config_file().call().await??;
    println!("config file restored");
    Ok(())
}

async fn handle_shutdown_command(client: &impl ServerStub) -> Result<(), Error> {
    client.shutdown().call().await??;
    println!("shutdown");
    Ok(())
}

fn get_next_arg(
    args: &mut impl Iterator<Item = String>,
    arg_name: Option<&'static str>,
) -> Result<String, ParseError> {
    args.next().ok_or(ParseError::MissingArgument(arg_name))
}

fn check_no_additional_args(mut args: impl Iterator<Item = String>) -> Result<(), ParseError> {
    match args.next() {
        Some(arg) => Err(ParseError::UnexpectedArg(arg)),
        None => Ok(()),
    }
}

fn get_next_arg_without_dash(
    args: &mut impl Iterator<Item = String>,
    arg_name: &'static str,
) -> Result<String, ParseError> {
    let arg = get_next_arg(args, Some(arg_name))?;
    check_doesnt_start_with_dash(arg, arg_name)
}

fn check_doesnt_start_with_dash(s: String, arg_name: &'static str) -> Result<String, ParseError> {
    if s.starts_with("-") {
        return Err(ParseError::InvalidDashArg { arg_name, found: s });
    }
    Ok(s)
}
