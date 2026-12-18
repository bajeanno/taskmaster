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

#[derive(Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[serde(from = "UserErrorRepr", into = "UserErrorRepr")]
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
        step: String,
    },
    #[error("Privilege de-escalation failed: process is still root after switching user")]
    StillRoot,
    #[error("Failed to resolve the user the current process runs as (uid {uid})")]
    CurrentUserCheck {
        #[source]
        error: std::io::Error,
        uid: Uid,
    },
    #[error("No passwd entry found for the current user (uid {uid})")]
    CurrentUserNotFound { uid: Uid },
}

#[derive(Debug, thiserror::Error, serde::Serialize, serde::Deserialize)]
#[serde(from = "CreatingUserErrorRepr", into = "CreatingUserErrorRepr")]
pub enum CreatingUserError {
    #[error("Failed to spawn user creation command")]
    CommandSpawn(#[source] std::io::Error),
    #[error("User creation command failed with exit code {exit_code}")]
    CommandFailure { exit_code: i32 },
}

// Serializable shadow representations of the error enums: io::Error and &'static str
// do not implement Serialize/Deserialize, so they are stored as strings
// (the ErrorKind and static lifetime of the original values are lost).
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum UserErrorRepr {
    UserCheck {
        error: String,
        username: String,
    },
    UserCheckAfterCreate {
        username: String,
    },
    UserCreate {
        error: CreatingUserErrorRepr,
        username: String,
    },
    UserNotFound {
        username: String,
    },
    SwitchUser {
        error: String,
        username: String,
        step: String,
    },
    StillRoot,
    CurrentUserCheck {
        error: String,
        uid: Uid,
    },
    CurrentUserNotFound {
        uid: Uid,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum CreatingUserErrorRepr {
    CommandSpawn(String),
    CommandFailure { exit_code: i32 },
}

// io::Error is neither Clone nor PartialEq, so Clone/PartialEq/Eq are implemented
// manually through the string-based shadow representation.
impl Clone for UserError {
    fn clone(&self) -> Self {
        UserError::from(UserErrorRepr::from(self))
    }
}

impl PartialEq for UserError {
    fn eq(&self, other: &Self) -> bool {
        UserErrorRepr::from(self) == UserErrorRepr::from(other)
    }
}

impl Eq for UserError {}

impl From<&UserError> for UserErrorRepr {
    fn from(err: &UserError) -> Self {
        match err {
            UserError::UserCheck { error, username } => Self::UserCheck {
                error: error.to_string(),
                username: username.clone(),
            },
            UserError::UserCheckAfterCreate { username } => Self::UserCheckAfterCreate {
                username: username.clone(),
            },
            UserError::UserCreate { error, username } => Self::UserCreate {
                error: CreatingUserErrorRepr::from(error),
                username: username.clone(),
            },
            UserError::UserNotFound { username } => Self::UserNotFound {
                username: username.clone(),
            },
            UserError::SwitchUser {
                error,
                username,
                step,
            } => Self::SwitchUser {
                error: error.to_string(),
                username: username.clone(),
                step: step.clone(),
            },
            UserError::StillRoot => Self::StillRoot,
            UserError::CurrentUserCheck { error, uid } => Self::CurrentUserCheck {
                error: error.to_string(),
                uid: *uid,
            },
            UserError::CurrentUserNotFound { uid } => Self::CurrentUserNotFound { uid: *uid },
        }
    }
}

impl From<UserError> for UserErrorRepr {
    fn from(err: UserError) -> Self {
        Self::from(&err)
    }
}

impl From<UserErrorRepr> for UserError {
    fn from(repr: UserErrorRepr) -> Self {
        match repr {
            UserErrorRepr::UserCheck { error, username } => Self::UserCheck {
                error: io::Error::other(error),
                username,
            },
            UserErrorRepr::UserCheckAfterCreate { username } => {
                Self::UserCheckAfterCreate { username }
            }
            UserErrorRepr::UserCreate { error, username } => Self::UserCreate {
                error: error.into(),
                username,
            },
            UserErrorRepr::UserNotFound { username } => Self::UserNotFound { username },
            UserErrorRepr::SwitchUser {
                error,
                username,
                step,
            } => Self::SwitchUser {
                error: io::Error::other(error),
                username,
                step,
            },
            UserErrorRepr::StillRoot => Self::StillRoot,
            UserErrorRepr::CurrentUserCheck { error, uid } => Self::CurrentUserCheck {
                error: io::Error::other(error),
                uid,
            },
            UserErrorRepr::CurrentUserNotFound { uid } => Self::CurrentUserNotFound { uid },
        }
    }
}

impl Clone for CreatingUserError {
    fn clone(&self) -> Self {
        CreatingUserError::from(CreatingUserErrorRepr::from(self))
    }
}

impl PartialEq for CreatingUserError {
    fn eq(&self, other: &Self) -> bool {
        CreatingUserErrorRepr::from(self) == CreatingUserErrorRepr::from(other)
    }
}

impl Eq for CreatingUserError {}

impl From<&CreatingUserError> for CreatingUserErrorRepr {
    fn from(err: &CreatingUserError) -> Self {
        match err {
            CreatingUserError::CommandSpawn(error) => Self::CommandSpawn(error.to_string()),
            CreatingUserError::CommandFailure { exit_code } => Self::CommandFailure {
                exit_code: *exit_code,
            },
        }
    }
}

impl From<CreatingUserError> for CreatingUserErrorRepr {
    fn from(err: CreatingUserError) -> Self {
        Self::from(&err)
    }
}

impl From<CreatingUserErrorRepr> for CreatingUserError {
    fn from(repr: CreatingUserErrorRepr) -> Self {
        match repr {
            CreatingUserErrorRepr::CommandSpawn(error) => {
                Self::CommandSpawn(io::Error::other(error))
            }
            CreatingUserErrorRepr::CommandFailure { exit_code } => {
                Self::CommandFailure { exit_code }
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct User {
    #[allow(unused)]
    name: String,
    pub uid: Uid,
    pub gid: Gid,
}

impl User {
    pub fn get_name(&self) -> &str {
        &self.name
    }
}

impl TryFrom<String> for User {
    type Error = UserError;
    fn try_from(username: String) -> Result<Self, Self::Error> {
        if let Some(user) = check_user_exists(&username)? {
            Ok(user)
        } else {
            Err(UserError::UserNotFound { username })
        }
    }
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
        "--no-user-group",
        "--shell",
        "/usr/sbin/nologin",
        name,
    ]);
    command
}

/// Creates a low-privilege system user and returns its uid.
pub fn create_user(username: &str) -> Result<User, UserError> {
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
    check_user_exists(username)?.ok_or(UserError::UserCheckAfterCreate {
        username: username.to_string(),
    })
}

/// De-escalates the process privileges to the given user: drops supplementary
/// groups to just the user's gid, then sets the group id, then the user id, and
/// finally verifies the process is no longer root.
///
/// The `user` is trusted as given: no lookup is performed, so the caller must
/// pass a `User` resolved from the system (e.g. via [`check_user_exists`]). An
/// invalid `user` (stale or forged uid/gid) is not rejected here — its uid/gid
/// are passed to the syscalls as-is, so `setgroups`, `setgid` or `setuid` can
/// fail (e.g. with `EPERM`) depending on the values provided.
///
/// # Safety
/// Only call while the process is still root and it is safe to change the
/// process-global credentials.
pub unsafe fn switch(user: User) -> Result<(), UserError> {
    let step = |name: &'static str| {
        move |err: std::io::Error| UserError::SwitchUser {
            error: err,
            username: user.name.to_owned(),
            step: name.to_string(),
        }
    };

    unsafe {
        if libc::unistd::setgroups(1, &user.gid) != 0 {
            return Err(step("setgroups")(io::Error::last_os_error()));
        }
        if libc::unistd::setgid(user.gid) != 0 {
            return Err(step("setgid")(io::Error::last_os_error()));
        }
        if libc::unistd::setuid(user.uid) != 0 {
            return Err(step("setuid")(io::Error::last_os_error()));
        }
        if (libc::unistd::getuid() == 0 || libc::unistd::geteuid() == 0) && user.uid != 0 {
            return Err(UserError::StillRoot);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::assert_matches;

    #[test]
    fn user_error_serde_roundtrip() {
        let errors = [
            UserError::UserNotFound {
                username: "ghost".to_string(),
            },
            UserError::StillRoot,
            UserError::SwitchUser {
                error: io::Error::other("setuid failed"),
                username: "taskmaster".to_string(),
                step: "setuid".to_string(),
            },
            UserError::UserCreate {
                error: CreatingUserError::CommandFailure { exit_code: 9 },
                username: "taskmaster".to_string(),
            },
        ];
        for err in errors {
            let json = serde_json::to_string(&err).unwrap();
            let back: UserError = serde_json::from_str(&json).unwrap();
            assert_eq!(err.to_string(), back.to_string());
            assert_eq!(err, back);
        }
    }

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
    fn switch_with_invalid_user_fails_at_first_syscall_when_not_root() {
        if unsafe { libc::unistd::geteuid() } == 0 {
            // as root an arbitrary uid/gid may be set successfully, so this
            // assertion only holds for unprivileged callers
            return;
        }
        let before_uid = unsafe { libc::unistd::getuid() };
        let ghost = User {
            name: "user_name_that_should_not_be_used".to_string(),
            uid: 424242,
            gid: 424242,
        };
        let result = unsafe { switch(ghost) };
        assert_matches!(
            result,
            Err(UserError::SwitchUser { .. }),
            "expected SwitchUser, got {result:?}"
        );
        assert_eq!(unsafe { libc::unistd::getuid() }, before_uid);
    }

    #[test]
    fn switch_fails_at_first_syscall_without_changing_credentials_when_not_root() {
        if unsafe { libc::unistd::geteuid() } == 0 {
            // as root this would really de-escalate the test process;
            // covered by create_and_switch_user_roundtrip (ignored, needs root)
            return;
        }
        let before_uid = unsafe { libc::unistd::getuid() };
        let before_gid = unsafe { libc::unistd::getgid() };
        let root = check_user_exists("root").unwrap().unwrap();
        let result = unsafe { switch(root) };
        match result {
            Err(UserError::SwitchUser { step, .. }) => assert_eq!(step, "setgroups"),
            other => panic!("expected SwitchUser at the setgroups step, got {other:?}"),
        }
        assert_eq!(unsafe { libc::unistd::getuid() }, before_uid);
        assert_eq!(unsafe { libc::unistd::getgid() }, before_gid);
    }

    #[test]
    #[ignore = "requires root and switches the whole test process uid: run alone with `sudo cargo test -p user -- --ignored --test-threads=1`"]
    fn create_and_switch_user_roundtrip() {
        let username = "taskmaster_test_user";
        let user = match check_user_exists(username).unwrap() {
            Some(user) => user,
            None => create_user(username).unwrap(),
        };
        unsafe { switch(user) }.unwrap();
        assert_ne!(unsafe { libc::unistd::getuid() }, 0);
        assert_ne!(unsafe { libc::unistd::geteuid() }, 0);
    }
}
