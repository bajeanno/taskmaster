use std::{
    os::raw::c_int,
    process::{Child, Command, ExitStatus},
    thread::sleep,
    time::Duration,
};

use libc::{signal::kill, sys::types::Pid};
use signal::Signal;

/// Path to the taskmaster binary built by cargo for this integration test.
///
/// The scenarios spawn this binary (fork + exec) instead of forking the test
/// process and calling `entrypoint` in the child: a forked child of a
/// multi-threaded parent must not touch the Objective-C runtime on macOS
/// before exec, and the daemon does (reqwest's system-proxy lookup on the
/// first ntfy POST), which made the forked child abort.
const TASKMASTER_BIN: &str = env!("CARGO_BIN_EXE_taskmaster");

#[test]
fn integration_tests() {
    eprintln!("running test 1");
    cannot_start_after_crash();
    eprintln!("finished test 1");

    eprintln!("running test 2");
    force_start();
    eprintln!("finished test 2");

    eprintln!("running test 3");
    check_force_start_kills_running_daemon();
    eprintln!("finished test 3");

    eprintln!("running test 4");
    check_sigint_kills_running_daemon();
    eprintln!("finished test 4");
}

fn start_taskmaster(args: &[&str]) -> Child {
    Command::new(TASKMASTER_BIN)
        .args(args)
        .spawn()
        .expect("failed to spawn taskmaster binary")
}

fn send_signal(child: &Child, sig: c_int) {
    unsafe { kill(child.id() as Pid, sig) };
}

fn wait_for(child: &mut Child) -> ExitStatus {
    child.wait().expect("failed to wait on taskmaster process")
}

fn cannot_start_after_crash() {
    let mut daemon = start_taskmaster(&["-f", "-d"]);

    sleep(Duration::from_millis(400));
    send_signal(&daemon, Signal::SIGKILL as c_int);

    let status = wait_for(&mut daemon);
    assert!(
        status.code().is_none(),
        "process exited before being killed"
    );

    let status = Command::new(TASKMASTER_BIN)
        .arg("-y")
        .status()
        .expect("failed to run taskmaster client");
    assert_eq!(
        status.code(),
        Some(1),
        "client should fail to start after the daemon crashed"
    );
}

fn force_start() {
    let mut daemon = start_taskmaster(&["--force", "--daemon-only"]);

    sleep(Duration::from_millis(400));
    send_signal(&daemon, Signal::SIGINT as c_int);

    let status = wait_for(&mut daemon);
    assert!(status.success(), "daemon did not exit cleanly");
}

fn check_force_start_kills_running_daemon() {
    let mut daemon = start_taskmaster(&["-y", "-d"]);

    sleep(Duration::from_millis(400));
    let mut force = start_taskmaster(&["--force", "--daemon-only"]);

    let status = wait_for(&mut daemon);
    assert!(
        status.code().is_none(),
        "process exited before being killed"
    );

    send_signal(&force, Signal::SIGINT as c_int);
    wait_for(&mut force);
}

fn check_sigint_kills_running_daemon() {
    let mut daemon = start_taskmaster(&["-y", "-d"]);
    sleep(Duration::from_millis(400));

    send_signal(&daemon, Signal::SIGINT as c_int);
    wait_for(&mut daemon);
}
