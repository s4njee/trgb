//! Forward a later launch to the existing editor without touching the daemon socket.

use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

pub enum Launch {
    Editor(Primary, UnixListener),
    Forwarded,
}

pub struct Primary {
    path: PathBuf,
    identity: (u64, u64),
    _lock: File,
}

pub fn claim() -> io::Result<Launch> {
    let dir = env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "XDG_RUNTIME_DIR not set"))?;
    claim_in(&dir)
}

fn claim_in(dir: &Path) -> io::Result<Launch> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(dir.join("trgb-gui.lock"))?;
    let path = dir.join("trgb-gui.sock");
    for _ in 0..50 {
        match lock.try_lock() {
            Ok(()) => {
                match fs::symlink_metadata(&path) {
                    Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&path)?,
                    Ok(_) => {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "trgb-gui.sock is not a socket",
                        ));
                    }
                    Err(error) if error.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
                let listener = UnixListener::bind(&path)?;
                let meta = fs::symlink_metadata(&path)?;
                let primary = Primary {
                    identity: (meta.dev(), meta.ino()),
                    path,
                    _lock: lock,
                };
                fs::set_permissions(&primary.path, fs::Permissions::from_mode(0o600))?;
                return Ok(Launch::Editor(primary, listener));
            }
            Err(TryLockError::WouldBlock) => match UnixStream::connect(&path) {
                // The connection itself is the activation request. There is no payload.
                Ok(_) => return Ok(Launch::Forwarded),
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound
                    ) =>
                {
                    thread::sleep(Duration::from_millis(10));
                }
                Err(error) => return Err(error),
            },
            Err(TryLockError::Error(error)) => return Err(error),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::TimedOut,
        "the existing trgb window did not accept activation",
    ))
}

impl Drop for Primary {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|meta| (meta.dev(), meta.ino()) == self.identity)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn another_launch_notifies_only_the_primary_listener() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trgb-gui.sock");
        drop(UnixListener::bind(&path).unwrap()); // stale after a crash
        let Launch::Editor(primary, listener) = claim_in(dir.path()).unwrap() else {
            panic!("expected the first editor to claim the socket");
        };
        listener.set_nonblocking(true).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(matches!(claim_in(dir.path()).unwrap(), Launch::Forwarded));
        assert!(listener.accept().is_ok());
        drop(primary);
        assert!(!path.exists());
    }
}
