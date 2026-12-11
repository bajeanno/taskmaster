use libc::{sys::types::Gid, unistd::GroupRaw};
use std::{
    ffi::{CStr, CString},
    io,
    mem::size_of,
    process::Command,
    vec,
};

#[derive(Debug, thiserror::Error)]
pub enum GroupError {
    #[error("Failed to check if group already exists:")]
    GroupCheck {
        #[source]
        error: std::io::Error,
        group_name: String,
    },
    #[error("Failed to create group `{group_name}` on the system")]
    GroupCreate {
        #[source]
        error: CreatingGroupError,
        group_name: String,
    },
}

#[derive(Debug, thiserror::Error)]
pub enum CreatingGroupError {
    #[error("Failed to spawn group creation command")]
    CommandSpawn {
        #[source]
        error: std::io::Error,
    },
    #[error("Group creation command failed with exit code {exit_code}")]
    CommandFailure { exit_code: i32 },
}

#[derive(Debug)]
pub struct Group {
    #[allow(unused)]
    name: String,
    #[allow(unused)]
    password: String,
    pub gid: Gid,
    #[allow(unused)]
    members: Vec<String>,
}

/// Converts a raw group structure from the C library to a Rust Group struct.
/// This function is unsafe because it dereferences raw pointers and assumes the input is valid.
///
/// # Safety
/// The caller must ensure that `raw` points to a valid C `struct group`
/// and remains valid while this function copies its contents.
unsafe fn raw_to_group(raw: *const GroupRaw) -> Option<Group> {
    let raw = unsafe { raw.as_ref()? };

    if raw.gr_name.is_null() || raw.gr_passwd.is_null() || raw.gr_mem.is_null() {
        return None;
    }

    let name: String = unsafe { CStr::from_ptr(raw.gr_name) }
        .to_string_lossy()
        .to_string();
    let password: String = unsafe { CStr::from_ptr(raw.gr_passwd) }
        .to_string_lossy()
        .to_string();

    let mut members = Vec::new();
    let mut offset = 0;

    loop {
        let member = unsafe {
            std::ptr::read_unaligned(
                (raw.gr_mem as *const u8)
                    .add(offset)
                    .cast::<*mut std::ffi::c_char>(),
            )
        };
        if member.is_null() {
            break;
        }
        members.push(
            unsafe { CStr::from_ptr(member) }
                .to_string_lossy()
                .to_string(),
        );
        offset += size_of::<*mut std::ffi::c_char>();
    }

    Some(Group {
        name,
        password,
        gid: raw.gr_gid,
        members,
    })
}

impl Group {
    /// # Panics
    /// This function panics when called with `group_name` containing a 0 byte.
    pub fn from_name(group_name: &str) -> Result<Option<Group>, GroupError> {
        let name = CString::new(group_name).expect("Unexpected Null byte inside group_name");

        let mut buffer = vec![0u8; 16 * 1024];

        // Addressing ERANGE error code returned by getgrnam_r by doubling the buffer size
        // each time until the call passes or the buffer size jumps above the megabyte
        // any other error is returned immediately
        let (result_code, result) = loop {
            let mut group = std::mem::MaybeUninit::<GroupRaw>::uninit();
            let mut result: *mut GroupRaw = std::ptr::null_mut();
            let result_code = unsafe {
                libc::unistd::getgrnam_r(
                    name.as_ptr(),
                    group.as_mut_ptr(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                    &mut result,
                )
            };
            if result_code == libc::ERANGE && buffer.len() < 1024 * 1024 {
                buffer.resize(buffer.len() * 2, 0);
            } else {
                break (result_code, result);
            }
        };

        if result_code != 0 {
            return Err(io::Error::from_raw_os_error(result_code)).map_err(|err| {
                GroupError::GroupCheck {
                    error: err,
                    group_name: group_name.to_owned(),
                }
            });
        }

        if result.is_null() {
            return Ok(None);
        }

        Ok(unsafe { raw_to_group(result) })
    }
}

#[cfg(target_os = "macos")]
fn create_group_creation_command_for_os(name: &str) -> Command {
    let mut command = Command::new("/usr/sbin/dseditgroup");
    command.args(["-o", "create", "-n", ".", name]);
    command
}

#[cfg(not(target_os = "macos"))]
fn create_group_creation_command_for_os(name: &str) -> Command {
    let mut command = Command::new("groupadd");
    command.arg(name);
    command
}

pub fn create_group(name: &'static str) -> Result<u32, GroupError> {
    let group_create = create_group_creation_command_for_os(name)
        .spawn()
        .map_err(|err| GroupError::GroupCreate {
            error: CreatingGroupError::CommandSpawn { error: err },
            group_name: name.to_owned(),
        })?
        .wait()
        .map_err(|err| GroupError::GroupCreate {
            error: CreatingGroupError::CommandSpawn { error: err },
            group_name: name.to_owned(),
        })?;
    if !group_create.success() {
        return Err(GroupError::GroupCreate {
            error: CreatingGroupError::CommandFailure {
                exit_code: group_create.code().expect(
                    "exit code should be available because no signal was sent to the child process",
                ),
            },
            group_name: name.to_owned(),
        });
    }
    Ok(Group::from_name(name)?
        .expect("group has just been set and should be registered on the system")
        .gid)
}

pub fn is_in_group(name: &str) -> Result<bool, GroupError> {
    let res: i32 = unsafe { libc::unistd::getgroups(0, std::ptr::null_mut()) };
    if res < 0 {
        return Err(std::io::Error::from_raw_os_error(res)).map_err(|err| GroupError::GroupCheck {
            error: err,
            group_name: name.to_owned(),
        });
    }
    let count = res as usize;
    let mut groups = vec![0; count];
    let res: i32 = unsafe { libc::unistd::getgroups(groups.len() as i32, groups.as_mut_ptr()) };
    if res < 0 {
        return Err(std::io::Error::from_raw_os_error(res)).map_err(|err| GroupError::GroupCheck {
            error: err,
            group_name: name.to_owned(),
        });
    }

    match Group::from_name(name)? {
        Some(group) => {
            Ok(group.gid == unsafe { libc::unistd::getgid() } || groups.contains(&group.gid))
        }
        None => Ok(false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_in_group_valid() {
        assert!(
            is_in_group("test_group").is_ok(),
            "in order to check if the is_in_group function works we check if the current user \
             belongs to the test_group group, please add yourself to this group to run those tests"
        )
    }

    #[test]
    fn is_in_group_invalid() {
        assert!(
            is_in_group("group_name_that_should_not_be_used").is_ok(),
            "in order to check if the is_in_group function works we check if the current user \
             does not belong to the group_name_that_should_not_be_used group, please remove \
             yourself yourself from this group to run those tests"
        )
    }

    #[test]
    fn group_from_name_valid() {
        assert!(
            Group::from_name("test_group").unwrap().is_some(),
            "in order to check if the Group::from_name function works, we try it on the \
             test_group, please create it to run those tests"
        );
    }

    #[test]
    fn group_from_name_invalid() {
        match Group::from_name("group_name_that_should_not_be_used").unwrap() {
            None => {}
            Some(_) => {
                panic!(
                    "in order to check if the Group::from_name function works, we try it on the \
                 group_name_that_should_not_be_used, please make sure it doesn't exist to run \
                 those tests"
                )
            }
        }
    }
}
