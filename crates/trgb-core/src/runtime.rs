//! Locate the private Unix-socket directory used by both processes.

use std::{env, io, path::PathBuf};

pub fn runtime_dir() -> io::Result<PathBuf> {
    if let Some(dir) = env::var_os("XDG_RUNTIME_DIR") {
        let dir = PathBuf::from(dir);
        return if dir.is_absolute() {
            Ok(dir)
        } else {
            Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "XDG_RUNTIME_DIR must be absolute",
            ))
        };
    }
    #[cfg(target_os = "macos")]
    return macos_runtime_dir();
    #[cfg(not(target_os = "macos"))]
    Err(io::Error::new(
        io::ErrorKind::NotFound,
        "XDG_RUNTIME_DIR not set",
    ))
}

#[cfg(target_os = "macos")]
fn macos_runtime_dir() -> io::Result<PathBuf> {
    use nix::libc;
    use std::ffi::OsStr;
    use std::fs::{self, DirBuilder};
    use std::os::unix::{
        ffi::OsStrExt,
        fs::{DirBuilderExt, MetadataExt},
    };
    use std::ptr;

    // Ask Darwin, not TMPDIR, so a terminal and a LaunchAgent agree.
    let key = libc::_CS_DARWIN_USER_TEMP_DIR;
    let size = unsafe { libc::confstr(key, ptr::null_mut(), 0) };
    if size == 0 {
        return Err(io::Error::last_os_error());
    }
    let mut bytes = vec![0u8; size];
    let n = unsafe { libc::confstr(key, bytes.as_mut_ptr().cast(), bytes.len()) };
    if n != size || bytes.pop() != Some(0) {
        return Err(io::Error::other("invalid Darwin user temporary directory"));
    }
    let dir = PathBuf::from(OsStr::from_bytes(&bytes)).join("trgb");
    if !dir.is_absolute() {
        return Err(io::Error::other(
            "Darwin user temporary directory is not absolute",
        ));
    }
    match DirBuilder::new().mode(0o700).create(&dir) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error),
    }
    let meta = fs::symlink_metadata(&dir)?;
    if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o777 != 0o700 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "trgb runtime directory must be private and owned by the current user",
        ));
    }
    Ok(dir)
}
