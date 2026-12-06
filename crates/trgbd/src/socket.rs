//! Own the daemon's private Unix socket and the lock guarding its lifetime.

use std::env;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use nix::poll::{PollFd, PollFlags};
use serde::Serialize;
use trgb_core::protocol::{Command, Event, MAX_LINE_BYTES, SOCKET_FILE};

pub const MAX_CLIENTS: usize = 4;
const MAX_COMMANDS_PER_READ: usize = 16;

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

        let path = dir.join(SOCKET_FILE);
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

pub struct Clients {
    slots: [Option<Client>; MAX_CLIENTS],
}

impl Default for Clients {
    fn default() -> Self {
        Self {
            slots: std::array::from_fn(|_| None),
        }
    }
}

struct Client {
    stream: UnixStream,
    pending: Vec<u8>,
    subscribed: bool,
}

impl Client {
    fn new(stream: UnixStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self {
            stream,
            pending: Vec::new(),
            subscribed: false,
        })
    }

    fn read_commands(&mut self) -> io::Result<Vec<Result<Command, String>>> {
        let mut chunk = [0; MAX_LINE_BYTES];
        let bytes = match self.stream.read(&mut chunk) {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                return Ok(Vec::new());
            }
            result => result?,
        };
        if bytes == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "client closed",
            ));
        }

        self.pending.extend_from_slice(&chunk[..bytes]);
        let mut commands = Vec::new();
        let mut start = 0;
        for (i, &byte) in self.pending.iter().enumerate() {
            if byte != b'\n' {
                continue;
            }
            if i - start > MAX_LINE_BYTES || commands.len() == MAX_COMMANDS_PER_READ {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "socket command limit exceeded",
                ));
            }
            commands.push(
                serde_json::from_slice(&self.pending[start..i]).map_err(|error| error.to_string()),
            );
            start = i + 1;
        }
        self.pending.drain(..start);
        if self.pending.len() > MAX_LINE_BYTES {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "socket command is too long",
            ));
        }
        Ok(commands)
    }
}

impl Clients {
    pub fn accept(&mut self, listener: &UnixListener) -> io::Result<()> {
        // Bound work per poll iteration even if a burst of clients arrives.
        for _ in 0..MAX_CLIENTS {
            match listener.accept() {
                Ok((stream, _)) => {
                    if let Some(vacant) = self.slots.iter_mut().find(|slot| slot.is_none()) {
                        *vacant = Client::new(stream).ok();
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    pub fn poll_fds<'a>(&'a self, fds: &mut [PollFd<'a>]) {
        for (slot, fd) in self.slots.iter().zip(fds) {
            if let Some(client) = slot {
                *fd = PollFd::new(client.stream.as_fd(), PollFlags::POLLIN);
            }
        }
    }

    pub fn receive(&mut self, id: usize, event: PollFlags) -> Vec<Result<Command, String>> {
        let slot = &mut self.slots[id];
        if event.contains(PollFlags::POLLIN)
            && let Some(client) = slot
        {
            match client.read_commands() {
                Ok(commands) => return commands,
                Err(_) => *slot = None,
            }
        } else if event.intersects(PollFlags::POLLERR | PollFlags::POLLHUP | PollFlags::POLLNVAL) {
            *slot = None;
        }
        Vec::new()
    }

    pub fn subscribe(&mut self, id: usize) {
        if let Some(client) = &mut self.slots[id] {
            client.subscribed = true;
        }
    }

    pub fn has_subscribers(&self) -> bool {
        self.slots.iter().flatten().any(|client| client.subscribed)
    }

    pub fn send(&mut self, id: usize, message: &impl Serialize) {
        if let Some(data) = encode_line(message) {
            send_line(&mut self.slots[id], &data);
        }
    }

    pub fn broadcast(&mut self, message: &Event) {
        if let Some(data) = encode_line(message) {
            for slot in &mut self.slots {
                if slot.as_ref().is_some_and(|client| client.subscribed) {
                    send_line(slot, &data);
                }
            }
        }
    }
}

fn encode_line(message: &impl Serialize) -> Option<Vec<u8>> {
    let mut data = serde_json::to_vec(message).ok()?;
    data.push(b'\n');
    Some(data)
}

fn send_line(slot: &mut Option<Client>, data: &[u8]) {
    if let Some(client) = slot
        && client.stream.write_all(data).is_err()
    {
        // All descriptors are nonblocking. An incomplete write, including a
        // full kernel buffer, disconnects this client instead of stalling HID.
        *slot = None;
    }
}

#[cfg(test)]
mod client_tests {
    use super::*;

    #[test]
    fn reads_partial_lines_and_multiple_commands_in_order() {
        let (server, mut peer) = UnixStream::pair().unwrap();
        let mut client = Client::new(server).unwrap();
        peer.write_all(br#"{"cmd":"subscr"#).unwrap();
        assert!(client.read_commands().unwrap().is_empty());
        peer.write_all(b"ibe\"}\n{\"cmd\":\"reload\"}\n").unwrap();
        assert_eq!(
            client.read_commands().unwrap(),
            vec![Ok(Command::Subscribe), Ok(Command::Reload)]
        );
    }

    #[test]
    fn fails_closed_on_unbounded_lines() {
        let (server, mut peer) = UnixStream::pair().unwrap();
        let mut client = Client::new(server).unwrap();
        peer.write_all(&[b'x'; MAX_LINE_BYTES + 1]).unwrap();
        assert!(client.read_commands().unwrap().is_empty());
        assert_eq!(
            client.read_commands().unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    #[test]
    fn backpressured_client_is_dropped_without_waiting_for_a_reader() {
        let (server, _peer) = UnixStream::pair().unwrap();
        let mut slot = Some(Client::new(server).unwrap());
        for _ in 0..4096 {
            send_line(&mut slot, &[0; 4096]);
            if slot.is_none() {
                break;
            }
        }
        assert!(slot.is_none());
    }
}
