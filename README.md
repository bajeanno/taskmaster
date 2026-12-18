# Taskmaster

Taskmaster is a Unix process supervisor written in Rust. It runs configured tasks as managed processes and provides a command-line client for checking their status, starting and stopping them, and reloading configuration.

## Features

- Run one or more processes for each configured task.
- Automatically start tasks at daemon startup or after a configuration reload.
- Restart processes always, only after unexpected exits, or never.
- Configure working directories, environment variables, umask, stop signal, and stdout/stderr output files.
- Reload configuration while the daemon is running. Changes to process count are applied directly; changes to process launch settings restart affected processes.
- Use an interactive `tmcli>` shell or pass a single command as arguments.

## Requirements

Taskmaster uses Unix facilities including Unix domain sockets, process signals, file locking, and `fork`. It uses `/etc/taskmaster.d/` for configuration, `/var/run/taskmaster.d/` for its socket and PID file, and `/var/log/taskmaster.log` for daemonized output. Ensure those directories exist and the account running Taskmaster has the required access. A normal release run daemonizes, debug builds run the daemon in the foreground.

### Required permissions

On each start, a release build of the daemon checks for or creates a `taskmaster` system group and a `taskmaster` system user (`useradd` on Linux, `sysadminctl -addUser` on macOS) and uses them to own the Unix socket. Debug builds skip this and keep the current uid and gid.

This, together with writing the PID file, requires the daemon to be started as root. It also means only users who are members of the `taskmaster` group on your system can interact with Taskmaster, as we believe it may become a powerful part of the system.

The Unix socket is created with mode `0o660` (read/write for the owner and the `taskmaster` group, no access for anyone else): the daemon sets a restrictive umask around the `bind()` call so the socket is created with those permissions, then sets its owner to the `taskmaster` user and its group to the `taskmaster` group (in debug builds the owner is left unchanged).

| Action            | Permission needed                             |
| ----------------- | --------------------------------------------- |
| start the daemon  | `root` or `sudo` (uid 0)                      |
| use the CLI/shell | `root`, `sudo`, or part of `taskmaster` group |

### Privilege de-escalation

The daemon itself keeps running as root, but every task process is de-escalated to the user configured for that task before `exec`: the supplementary group list is dropped to the user's group, then `setgid`, then `setuid`, and the child verifies it is no longer root. If de-escalation fails, the process is not started and is reported with the `Failed to de-escalate` status.

In release builds, the `user` configured for each task must exist on the system when the configuration is loaded, otherwise the configuration is rejected. Debug builds skip all user checks and run task processes as the current user (i.e. de-escalation DOES NOT occurs on debug builds).

## Build and run

Build the release binary with Rust and Cargo:

```sh
cargo build --release
```

Run it with the permissions and runtime directories described above:

As root:
```sh
./target/release/taskmaster
```

Or with `sudo`:
```sh
sudo ./target/release/taskmaster
```

On its first run, Taskmaster uses `/etc/taskmaster.d/taskmaster.yaml` as the default config path and creates that YAML file with a small template if it does not exist. It stores the selected default path in `/etc/taskmaster.d/taskmaster.ron`. Create `/etc/taskmaster.d/` before starting Taskmaster, and edit the YAML file to configure tasks. Starting without a command opens the interactive shell. If the daemon is not running, the client prompts to start it.

To run a single command, append it and its arguments:

```sh
./target/release/taskmaster status
```

## Configuration

The configuration file is YAML with a top-level `tasks` mapping. Each task key is its name. Names may not contain digits or start with `-`. The `cmd` value is a command line string parsed with shell-style quoting.

```yaml
tasks:
  web:
    cmd: "./server --port 8080"
    user: taskmaster
    num-procs: 2
    working-dir: /srv/web
    auto-start: true
    auto-start-on-reload: false
    auto-restart: unexpected
    exit-codes: [0]
    start-retries: 3
    start-time: 5
    stop-signal: TERM
    stop-time: 10
    stdout: /var/log/web.out
    stderr: /var/log/web.err
    clear-env: false
    env:
      APP_ENV: production
    umask: "0o022"
```

`cmd` is required. Other fields are optional and default as follows:

| Field                  | Default     | Meaning                                                                                                                  |
| ---------------------- | ----------- | ------------------------------------------------------------------------------------------------------------------------ |
| `user`                 | `taskmaster` | System user the task's processes run as. Must exist on the system at config load (release builds only); changing it restarts all processes of the task. |
| `umask`                | `0o022`     | File creation mask; provide an explicit octal value such as `"0o027"`.                                                   |
| `num-procs`            | `1`         | Number of processes to maintain; must be greater than zero.                                                              |
| `working-dir`          | `/`         | Working directory for spawned processes.                                                                                 |
| `auto-start`           | `false`     | Start this task when the daemon starts.                                                                                  |
| `auto-start-on-reload` | `false`     | Start this task when configuration is reloaded.                                                                          |
| `auto-restart`         | `false`     | Restart policy: `false`, `true` (always), or `unexpected` (only on an unexpected exit).                                  |
| `exit-codes`           | `[0]`       | Exit codes treated as expected.                                                                                          |
| `start-retries`        | `0`         | How many times taskmaster should try restart a process stuck in initialisation phase (exited before `start-time` seconds). See `Retry semantics` below for more informations |
| `start-time`           | `0`         | Seconds allowed for a process to reach its started state.                                                                |
| `stop-signal`          | `TERM`      | Signal sent before Taskmaster escalates to `SIGKILL`. The `SIG` prefix is optional.                                      |
| `stop-time`            | `0`         | Seconds to wait after the stop signal before escalation.                                                                 |
| `stdout`, `stderr`     | discarded   | Output destinations. An empty string also discards the corresponding output.                                             |
| `clear-env`            | `false`     | Clear inherited environment variables before applying `env`.                                                             |
| `env`                  | `{}`        | Environment variables passed to the process.                                                                             |

Unknown fields are rejected. Output files are opened while loading the configuration.

Retry semantics: `start-retries` bounds processes that exited during `start-time` (one initial attempt plus `start-retries` retries) and spawn failures other than `WouldBlock`/`ENOENT`. A `WouldBlock` failure (`EAGAIN`, e.g. the process table being full) is transient, so it is retried indefinitely with a 500 ms delay between attempts. A missing executable (`ENOENT`) is reported as impossible to start and stops immediately.

## Stopping task behavior

Each task's main process is started in its own process group. When you stop a
task, Taskmaster sends the configured `stop-signal` to that process group and
waits up to `stop-time` for the main process to exit. If it is still running
when that grace period expires, Taskmaster sends `SIGKILL` to the process group
and waits for the main process to exit.

Taskmaster waits for the main process, not every process in the group. If the
main process exits after the first signal, stopping is considered complete and
Taskmaster does not send the escalated `SIGKILL`, even if other group members
remain. Those members receive the initial signal, but may continue running if
they ignore it. To ensure remaining group members receive `SIGKILL`, configure
the main process to stay alive after the initial signal until `stop-time`
expires (for example, by handling or ignoring that signal). Processes that
leave the task's process group are not affected by its group signals.

## Commands

These commands work in the interactive shell and as arguments to the executable:

| Command                       | Description                                                  |
| ----------------------------- | ------------------------------------------------------------ |
| `help`                        | Show the available client commands.                          |
| `status`                      | Show managed program and process status.                     |
| `ps`                          | Identical to `status`                                        |
| `start <program>`             | Start a program.                                             |
| `restart <program>`           | Restart a program.                                           |
| `stop <program>`              | Stop a program.                                              |
| `stop --all`                  | Stop all managed programs.                                   |
| `reload --default`            | Reload the configured default YAML file.                     |
| `reload --current`            | Reload the file used by the current active configuration.    |
| `reload <path>`               | Load a YAML file for this reload only.                       |
| `reload --new-default <path>` | Set the default path and load that YAML file.                |
| `restore-config-file`         | Write the active configuration back to its source YAML file. |
| `shutdown`                    | Stop all tasks and shut down the daemon.                     |

Examples:

```sh
taskmaster status
taskmaster reload --current
taskmaster start web
taskmaster stop --all
taskmaster shutdown
```

The client and daemon communicate through `/var/run/taskmaster.d/taskmaster.sock`; the daemon PID claim is stored at `/var/run/taskmaster.d/taskmaster.pid`.
