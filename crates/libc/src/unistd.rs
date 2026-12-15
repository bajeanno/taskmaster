use std::ffi::{c_int, c_uint};
use std::os::raw::c_char;
#[allow(deprecated)]
use std::os::unix::raw::mode_t as unix_mode_t;

use crate::sys::types::{Gid, Uid};

#[allow(non_camel_case_types)]
#[allow(deprecated)]
pub type mode_t = unix_mode_t;

#[allow(non_camel_case_types)]
pub type size_t = usize;

#[allow(non_camel_case_types)]
pub type ssize_t = isize;

#[repr(C)]
pub struct GroupRaw {
    pub gr_name: *mut c_char,
    pub gr_passwd: *mut c_char,
    pub gr_gid: c_uint,
    pub gr_mem: *mut *mut c_char,
}

#[cfg(not(target_os = "macos"))]
#[repr(C)]
pub struct PasswdRaw {
    pub pw_name: *mut c_char,
    pub pw_passwd: *mut c_char,
    pub pw_uid: Uid,
    pub pw_gid: Gid,
    pub pw_gecos: *mut c_char,
    pub pw_dir: *mut c_char,
    pub pw_shell: *mut c_char,
}

#[cfg(target_os = "macos")]
#[repr(C)]
pub struct PasswdRaw {
    pub pw_name: *mut c_char,
    pub pw_passwd: *mut c_char,
    pub pw_uid: Uid,
    pub pw_gid: Gid,
    pub pw_change: std::os::raw::c_long,
    pub pw_class: *mut c_char,
    pub pw_gecos: *mut c_char,
    pub pw_dir: *mut c_char,
    pub pw_shell: *mut c_char,
    pub pw_expire: std::os::raw::c_long,
}

#[link(name = "c")]
unsafe extern "C" {
    pub fn fork() -> crate::sys::types::Pid;

    pub fn dup2(old_fd: c_int, new_fd: c_int) -> c_int;

    pub fn umask(cmask: mode_t) -> mode_t;

    pub fn read(fd: c_int, buf: *mut core::ffi::c_void, count: size_t) -> ssize_t;

    pub fn write(fd: c_int, buf: *const core::ffi::c_void, count: size_t) -> ssize_t;

    pub fn getuid() -> Uid;

    pub fn geteuid() -> Uid;

    pub fn getgid() -> Gid;

    pub fn setuid(uid: Uid) -> c_int;

    pub fn setgid(gid: Gid) -> c_int;

    #[cfg(not(target_os = "macos"))]
    pub fn setgroups(ngroups: size_t, grouplist: *const Gid) -> c_int;

    #[cfg(target_os = "macos")]
    pub fn setgroups(ngroups: c_int, grouplist: *const Gid) -> c_int;

    pub fn getgroups(gidsetsize: c_int, grouplist: *mut Gid) -> c_int;

    pub fn getgrnam_r(
        name: *const c_char,
        group: *mut GroupRaw,
        buffer: *mut c_char,
        buffer_len: usize,
        result: *mut *mut GroupRaw,
    ) -> c_int;

    pub fn getpwnam_r(
        name: *const c_char,
        passwd: *mut PasswdRaw,
        buffer: *mut c_char,
        buffer_len: usize,
        result: *mut *mut PasswdRaw,
    ) -> c_int;

}
