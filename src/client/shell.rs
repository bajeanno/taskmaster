use crate::{
    client::{
        CommandContext,
        handle_command::{self, ParseError, ShellAction, handle_command},
    },
    daemon::ServerCommandError,
    rpc::{ClientHandle, ServerStub as _},
};
use logging::LogLevel;
use rpc_genie::SendSingleRequest as _;
use rustyline::error::ReadlineError;

pub async fn run(
    client: ClientHandle,
    maybe_rl: Option<rustyline::DefaultEditor>,
) -> Result<(), crate::Error> {
    let mut rl = init_rustyline_editor(maybe_rl)?;

    check_current_config_state(&client).await?;

    loop {
        let Some((rl_tmp, line)) = tokio::task::spawn_blocking(|| read_line(rl))
            .await
            .expect("blocking task panicked")?
        else {
            println!("^D");
            break Ok(());
        };
        rl = rl_tmp;

        let command = match shell_words::split(&line) {
            Ok(command) => command,
            Err(err) => {
                logging::log_with_msg("Failed to parse command", &err, LogLevel::Stderr);
                continue;
            }
        };

        match handle_command(
            &client,
            command.into_iter(),
            CommandContext::InteractiveShell,
        )
        .await
        {
            Ok(ShellAction::Break) => break Ok(()),
            Ok(ShellAction::Continue) => {}
            Err(handle_command::Error::Parsing(ParseError::EmptyCommand)) => {}
            Err(handle_command::Error::Parsing(err)) => logging::log(&err, LogLevel::Stderr),
            Err(handle_command::Error::CommandExecution(err)) => {
                logging::log(&err, LogLevel::Stderr)
            }
            Err(err @ handle_command::Error::Rpc(_)) => break Err(err.into()),
        }
    }
}

async fn check_current_config_state(client: &ClientHandle) -> Result<(), crate::Error> {
    let status_result = client
        .status()
        .call()
        .await
        .map_err(crate::Error::CheckingCurrentConfigState)?;

    match status_result {
        Ok(status) => {
            if status.config_file_load_outcome
                == crate::daemon::ConfigFileLoadOutcome::DefaultConfigCreated
                || status.config_file_load_outcome
                    == crate::daemon::ConfigFileLoadOutcome::TemplateConfig
            {
                logging::warning!(
                    "The current config file contains the template config. Edit it to configure \
                     your tasks."
                );
            }
        }
        Err(ref err @ ServerCommandError::InvalidConfig(ref _error_parsing_config_file)) => {
            logging::log(err, LogLevel::Warning);
        }
        Err(err) => {
            logging::log_with_msg(
                "Unrecognized error when checking if current daemon config is valid",
                &err,
                LogLevel::Error,
            );
        }
    }

    Ok(())
}

fn init_rustyline_editor(
    maybe_rl: Option<rustyline::DefaultEditor>,
) -> Result<rustyline::DefaultEditor, crate::Error> {
    match maybe_rl {
        Some(rl) => Ok(rl),
        None => rustyline::DefaultEditor::new().map_err(crate::Error::InitCliEditor),
    }
}

fn read_line(
    mut rl: rustyline::DefaultEditor,
) -> Result<Option<(rustyline::DefaultEditor, String)>, crate::Error> {
    loop {
        match rl.readline("tmcli> ") {
            Ok(line) => {
                if let Err(err) = rl.add_history_entry(&line) {
                    logging::log_with_msg(
                        "Failed to add command to history",
                        &err,
                        logging::LogLevel::Stderr,
                    );
                }
                break Ok(Some((rl, line)));
            }
            Err(ReadlineError::Interrupted) => {
                continue;
            }
            Err(ReadlineError::Eof) => {
                break Ok(None);
            }
            Err(err) => {
                break Err(crate::Error::ReadingLine(err));
            }
        }
    }
}
