//! Own the daemon's private Unix socket and the lock guarding its lifetime.

use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};

pub struct RuntimeSocket {
    pub listener: UnixListener,
    _lock: File,
    path: PathBuf,
    inode: (u64, u64),
}

impl RuntimeSocket {
    pub fn bind() -> io::Result<Self> {
        let dir = env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    "XDG_RUNTIME_DIR must name an absolute directory",
                )
            })?;
        Self::bind_in(&dir)
    }

    fn bind_in(dir: &Path) -> io::Result<Self> {
        // Keep the lock file in place across runs so no process can take a
        // lock on a different inode during a restart.
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(dir.join("trgb.lock"))?;
        match lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(io::Error::new(
                    io::ErrorKind::AddrInUse,
                    "trgbd already running",
                ));
            }
            Err(TryLockError::Error(error)) => return Err(error),
        }

        let path = dir.join("trgb.sock");
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_socket() => fs::remove_file(&path)?,
            Ok(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "trgb.sock exists and is not a socket",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }

        let listener = UnixListener::bind(&path)?;
        let meta = fs::symlink_metadata(&path)?;
        let socket = Self {
            listener,
            _lock: lock,
            path,
            inode: (meta.dev(), meta.ino()),
        };
        fs::set_permissions(&socket.path, fs::Permissions::from_mode(0o600))?;
        socket.listener.set_nonblocking(true)?;
        Ok(socket)
    }
}

impl Drop for RuntimeSocket {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path).is_ok_and(|meta| (meta.dev(), meta.ino()) == self.inode)
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_stale_socket_sets_mode_and_rejects_a_second_server() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trgb.sock");
        drop(UnixListener::bind(&path).unwrap());
        let runtime = RuntimeSocket::bind_in(dir.path()).unwrap();
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert_eq!(
            RuntimeSocket::bind_in(dir.path())
                .err()
                .unwrap()
                .to_string(),
            "trgbd already running"
        );
        drop(runtime);
        assert!(!path.exists());
        RuntimeSocket::bind_in(dir.path()).unwrap();
    }

    #[test]
    fn does_not_remove_a_regular_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trgb.sock");
        fs::write(&path, "keep me").unwrap();
        assert_eq!(
            RuntimeSocket::bind_in(dir.path()).err().unwrap().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep me");
    }
}
