use crate::{
    client::{
        CommandContext,
        handle_command::{Error, ParseError, ShellAction},
    },
    daemon::{ConfigFileLoadOutcome, ReloadType, TasksManagerStatus},
    rpc::ServerStubMock,
};

use super::handle_command;

#[tokio::test]
async fn status() {
    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .status()
            .call()
            .returns(Ok(TasksManagerStatus::new(ConfigFileLoadOutcome::Loaded)));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["status".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock.clone(),
        vec!["status".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock.clone(),
        vec!["ps".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["ps".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn reload_default() {
    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .reload(ReloadType::UseDefault)
            .call()
            .returns(Ok(ConfigFileLoadOutcome::Loaded));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["reload".to_owned(), "--default".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["reload".to_owned(), "--default".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn reload_current() {
    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .reload(ReloadType::UseCurrent)
            .call()
            .returns(Ok(ConfigFileLoadOutcome::Loaded));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["reload".to_owned(), "--current".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["reload".to_owned(), "--current".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn reload_new_default() {
    let new_default_path = "path";

    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .reload(ReloadType::NewDefault(new_default_path.to_owned()))
            .call()
            .returns(Ok(ConfigFileLoadOutcome::Loaded));
    });

    let res = handle_command(
        &mock.clone(),
        vec![
            "reload".to_owned(),
            "--new-default".to_owned(),
            new_default_path.to_owned(),
        ]
        .into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec![
            "reload".to_owned(),
            "--new-default".to_owned(),
            new_default_path.to_owned(),
        ]
        .into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn reload_with_tmp_config() {
    let file_path = "path";

    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .reload(ReloadType::TempConfig(file_path.to_owned()))
            .call()
            .returns(Ok(ConfigFileLoadOutcome::Loaded));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["reload".to_owned(), file_path.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["reload".to_owned(), file_path.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn reload_with_invalid_tmp_config() {
    let file_path = "-dash-not-allowed-as-first-char";

    let mock = ServerStubMock::new(|_expectation_setter| {
        // the stub should not be used
    });

    let res = handle_command(
        &mock.clone(),
        vec!["reload".to_owned(), file_path.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "config_file_path",
            found: file_path.to_owned()
        }),
    );

    let res = handle_command(
        &mock,
        vec!["reload".to_owned(), file_path.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "config_file_path",
            found: file_path.to_owned()
        }),
    );
}

#[tokio::test]
async fn start() {
    let task_name = "foo";

    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .start(task_name.to_owned())
            .call()
            .returns(Ok(()));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["start".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["start".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn start_with_invalid_task_name() {
    let task_name = "-dash-not-allowed-as-first-char";

    let mock = ServerStubMock::new(|_expectation_setter| {
        // the stub should not be used
    });

    let res = handle_command(
        &mock.clone(),
        vec!["start".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "task_name",
            found: task_name.to_owned()
        }),
    );

    let res = handle_command(
        &mock,
        vec!["start".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "task_name",
            found: task_name.to_owned()
        }),
    );
}

#[tokio::test]
async fn restart() {
    let task_name = "foo";

    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .restart(task_name.to_owned())
            .call()
            .returns(Ok(()));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["restart".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["restart".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn restart_with_invalid_task_name() {
    let task_name = "-dash-not-allowed-as-first-char";

    let mock = ServerStubMock::new(|_expectation_setter| {
        // the stub should not be used
    });

    let res = handle_command(
        &mock.clone(),
        vec!["restart".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "task_name",
            found: task_name.to_owned()
        }),
    );

    let res = handle_command(
        &mock,
        vec!["restart".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "task_name",
            found: task_name.to_owned()
        }),
    );
}

#[tokio::test]
async fn stop() {
    let task_name = "foo";

    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .stop(task_name.to_owned())
            .call()
            .returns(Ok(()));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["stop".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["stop".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn stop_all() {
    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .stop_all_processes()
            .call()
            .returns(Ok(()));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["stop".to_owned(), "--all".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["stop".to_owned(), "--all".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn stop_with_invalid_task_name() {
    let task_name = "-dash-not-allowed-as-first-char";

    let mock = ServerStubMock::new(|_expectation_setter| {
        // the stub should not be used
    });

    let res = handle_command(
        &mock.clone(),
        vec!["stop".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "task_name",
            found: task_name.to_owned()
        }),
    );

    let res = handle_command(
        &mock,
        vec!["stop".to_owned(), task_name.to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::InvalidDashArg {
            arg_name: "task_name",
            found: task_name.to_owned()
        }),
    );
}

#[tokio::test]
async fn restore_config_file() {
    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter
            .restore_config_file()
            .call()
            .returns(Ok(()));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["restore-config-file".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);

    let res = handle_command(
        &mock,
        vec!["restore-config-file".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Continue);
}

#[tokio::test]
async fn shutdown() {
    let mock = ServerStubMock::new(|expectation_setter| {
        expectation_setter.shutdown().call().returns(Ok(()));
    });

    let res = handle_command(
        &mock.clone(),
        vec!["shutdown".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Break);

    let res = handle_command(
        &mock,
        vec!["shutdown".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Break);
}

#[tokio::test]
async fn exit() {
    let mock = ServerStubMock::new(|_expectation_setter| {
        // the stub should not be used
    });

    let res = handle_command(
        &mock.clone(),
        vec!["exit".to_owned()].into_iter(),
        CommandContext::InteractiveShell,
    )
    .await
    .unwrap();
    assert_eq!(res, ShellAction::Break);

    let res = handle_command(
        &mock,
        vec!["exit".to_owned()].into_iter(),
        CommandContext::CommandLine,
    )
    .await
    .unwrap_err();
    assert_eq!(
        res,
        Error::Parsing(ParseError::UnknownCommand("exit".to_owned()))
    );
}
