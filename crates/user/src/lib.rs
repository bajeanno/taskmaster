use libc::{
    sys::types::{Gid, Uid},
    unistd::PasswdRaw,
};
use std::{
    ffi::{CStr, CString},
    io,
    process::Command,
    vec,
};

#[derive(Debug, thiserror::Error)]
pub enum UserError {
    #[error("Failed to check if user `{username}` already exists")]
    UserCheck {
        #[source]
        error: std::io::Error,
        username: String,
    },
    #[error("Failed to check if user `{username}` exists after creating it")]
    UserCheckAfterCreate { username: String },
    #[error("Failed to create user `{username}` on the system")]
    UserCreate {
        #[source]
        error: CreatingUserError,
        username: String,
    },
    #[error("User `{username}` does not exist on the system")]
    UserNotFound { username: String },
    #[error("Failed to de-escalate privileges while switching to user `{username}`")]
    SwitchUser {
        #[source]
        error: std::io::Error,
        username: String,
        step: &'static str,
    },
    #[error("Privilege de-escalation failed: process is still root after switching user")]
    StillRoot,
}

#[derive(Debug, thiserror::Error)]
pub enum CreatingUserError {
    #[error("Failed to spawn user creation command")]
    CommandSpawn(#[source] std::io::Error),
    #[error("User creation command failed with exit code {exit_code}")]
    CommandFailure { exit_code: i32 },
}

#[derive(Debug)]
pub struct User {
    #[allow(unused)]
    name: String,
    pub uid: Uid,
    pub gid: Gid,
}

/// Converts a raw passwd structure from the C library to a Rust User struct.
/// This function is unsafe because it dereferences raw pointers and assumes the input is valid.
///
/// # Safety
/// The caller must ensure that `raw` points to a valid C `struct passwd`
/// and remains valid while this function copies its contents.
unsafe fn raw_to_user(raw: *const PasswdRaw) -> Option<User> {
    let raw = unsafe { raw.as_ref()? };

    if raw.pw_name.is_null() {
        return None;
    }

    let name: String = unsafe { CStr::from_ptr(raw.pw_name) }
        .to_string_lossy()
        .to_string();

    Some(User {
        name,
        uid: raw.pw_uid,
        gid: raw.pw_gid,
    })
}

/// Looks up a user by name, returning `Ok(None)` if the user does not exist.
///
/// # Panics
/// This function panics when called with `username` containing a 0 byte.
pub fn check_user_exists(username: &str) -> Result<Option<User>, UserError> {
    let name = CString::new(username).expect("Unexpected Null byte inside username");

    let mut buffer = vec![0u8; 16 * 1024];
    let mut passwd = std::mem::MaybeUninit::<PasswdRaw>::uninit();
    let mut result: *mut PasswdRaw = std::ptr::null_mut();

    // Addressing ERANGE error code returned by getpwnam_r by doubling the buffer size
    // each time until the call passes or the buffer size jumps above the megabyte
    // any other error is returned immediately
    let result_code = loop {
        let code = unsafe {
            libc::unistd::getpwnam_r(
                name.as_ptr(),
                passwd.as_mut_ptr(),
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                &mut result,
            )
        };
        if code == libc::ERANGE && buffer.len() < 1024 * 1024 {
            buffer.resize(buffer.len() * 2, 0);
        } else {
            break code;
        }
    };

    if result_code != 0 {
        return Err(io::Error::from_raw_os_error(result_code)).map_err(|err| {
            UserError::UserCheck {
                error: err,
                username: username.to_owned(),
            }
        });
    }

    if result.is_null() {
        return Ok(None);
    }

    Ok(unsafe { raw_to_user(result) })
}

#[cfg(target_os = "macos")]
fn create_user_command_for_os(name: &str) -> Command {
    let mut command = Command::new("/usr/sbin/sysadminctl");
    command.args([
        "-addUser",
        name,
        "-shell",
        "/usr/bin/false",
        "-home",
        "/var/empty",
    ]);
    command
}

#[cfg(not(target_os = "macos"))]
fn create_user_command_for_os(name: &str) -> Command {
    let mut command = Command::new("useradd");
    command.args([
        "--system",
        "--no-create-home",
        "--shell",
        "/usr/sbin/nologin",
        name,
    ]);
    command
}

/// Creates a low-privilege system user and returns its uid.
pub fn create_user(username: &str) -> Result<Uid, UserError> {
    let user_create = create_user_command_for_os(username)
        .spawn()
        .map_err(|err| UserError::UserCreate {
            error: CreatingUserError::CommandSpawn(err),
            username: username.to_owned(),
        })?
        .wait()
        .map_err(|err| UserError::UserCreate {
            error: CreatingUserError::CommandSpawn(err),
            username: username.to_owned(),
        })?;
    if !user_create.success() {
        return Err(UserError::UserCreate {
            error: CreatingUserError::CommandFailure {
                exit_code: user_create.code().expect(
                    "exit code should be available because no signal was sent to the child process",
                ),
            },
            username: username.to_owned(),
        });
    }
    Ok(check_user_exists(username)?
        .ok_or(UserError::UserCheckAfterCreate {
            username: username.to_string(),
        })?
        .uid)
}

/// De-escalates the process privileges to the given user and group: drops
/// supplementary groups to just `gid`, then sets the group id to `gid`, then
/// the user id, and finally verifies the process is no longer root.
///
/// When called with `custom_gid` set to `None`, the function only adds the
/// user's default (login) gid: the supplementary group list is reduced to
/// that gid and the process group id is set to it.
///
/// # Safety
/// Only call while the process is still root and it is safe to change the
/// process-global credentials.
pub unsafe fn switch_user(username: &str, custom_gid: Option<Gid>) -> Result<(), UserError> {
    let user = check_user_exists(username)?.ok_or_else(|| UserError::UserNotFound {
        username: username.to_owned(),
    })?;

    let step = |name: &'static str| {
        move |err: std::io::Error| UserError::SwitchUser {
            error: err,
            username: username.to_owned(),
            step: name,
        }
    };

    let gid = custom_gid.map_or(user.gid, |custom_gid| custom_gid);

    unsafe {
        if libc::unistd::setgroups(1, &gid) != 0 {
            return Err(step("setgroups")(io::Error::last_os_error()));
        }
        if libc::unistd::setgid(gid) != 0 {
            return Err(step("setgid")(io::Error::last_os_error()));
        }
        if libc::unistd::setuid(user.uid) != 0 {
            return Err(step("setuid")(io::Error::last_os_error()));
        }
        if libc::unistd::getuid() == 0 || libc::unistd::geteuid() == 0 {
            return Err(UserError::StillRoot);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn check_user_exists_valid() {
        assert!(
            check_user_exists("root").unwrap().is_some(),
            "the root user should always exist on the system"
        )
    }

    #[test]
    fn check_user_exists_invalid() {
        assert!(
            check_user_exists("user_name_that_should_not_be_used")
                .unwrap()
                .is_none(),
            "user_name_that_should_not_be_used should not exist on the system"
        )
    }

    #[test]
    fn check_user_exists_empty_name() {
        assert!(
            check_user_exists("").unwrap().is_none(),
            "the empty string should not resolve to any user"
        )
    }

    #[test]
    #[should_panic(expected = "Unexpected Null byte inside username")]
    fn check_user_exists_null_byte_panics() {
        let _ = check_user_exists("bad\0name");
    }

    #[test]
    fn switch_user_nonexistent_user_fails_before_escalating() {
        // must fail at the lookup step, before any credential-changing syscall,
        // so it is safe to run as non-root
        let result = unsafe { switch_user("user_name_that_should_not_be_used", None) };
        assert!(
            matches!(result, Err(UserError::UserNotFound { .. })),
            "expected UserNotFound, got {result:?}"
        );
    }

    #[test]
    #[ignore = "requires root and switches the whole test process uid: run alone with `sudo cargo test -p user -- --ignored --test-threads=1`"]
    fn create_and_switch_user_roundtrip() {
        let username = "taskmaster_test_user";
        if check_user_exists(username).unwrap().is_none() {
            create_user(username).unwrap();
        }
        unsafe { switch_user(username, None) }.unwrap();
        assert_ne!(unsafe { libc::unistd::getuid() }, 0);
        assert_ne!(unsafe { libc::unistd::geteuid() }, 0);
    }
}
