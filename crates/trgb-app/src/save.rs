//! A rejected Apply restores the prior bytes, including user-authored comments.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use async_net::unix::UnixStream;
use trgb_core::{config::Config, protocol::Command};

use crate::daemon;

const DEADLINE: Duration = Duration::from_secs(2);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stamp {
    modified: Option<SystemTime>,
    inode: u64,
    bytes: u64,
}

pub fn stamp(path: &Path) -> Option<Stamp> {
    use std::os::unix::fs::MetadataExt;
    fs::metadata(path).ok().map(|meta| Stamp {
        modified: meta.modified().ok(),
        inode: meta.ino(),
        bytes: meta.len(),
    })
}

type OldFile = Option<(Vec<u8>, fs::Permissions)>;

struct Change {
    path: PathBuf,
    old: OldFile,
    written: Vec<u8>,
}

impl Change {
    fn write(config: &Config, path: &Path) -> Result<Self, String> {
        let resolve = || -> io::Result<(PathBuf, OldFile)> {
            match fs::symlink_metadata(path) {
                Ok(_) => {
                    let actual = fs::canonicalize(path)?;
                    let mode = fs::metadata(&actual)?.permissions();
                    let old = fs::read(&actual)?;
                    Ok((actual, Some((old, mode))))
                }
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    Ok((path.to_owned(), None))
                }
                Err(error) => Err(error),
            }
        };
        let (path, old) = resolve().map_err(|error| error.to_string())?;
        let written = toml::to_string_pretty(config)
            .map_err(|error| error.to_string())?
            .into_bytes();
        config.save(&path).map_err(|error| error.to_string())?;
        Ok(Self { path, old, written })
    }

    fn rollback(self) -> io::Result<()> {
        if fs::read(&self.path)? != self.written {
            return Err(io::Error::other(
                "the file was changed by another program; those changes were not overwritten",
            ));
        }
        if let Some((bytes, permissions)) = self.old {
            let parent = self
                .path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or_else(|| Path::new("."));
            let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
            temporary.as_file().set_permissions(permissions)?;
            temporary.write_all(&bytes)?;
            temporary.as_file().sync_all()?;
            temporary.persist(self.path).map_err(|error| error.error)?;
        } else {
            fs::remove_file(self.path)?;
        }
        Ok(())
    }
}

pub async fn apply(config: &Config, path: &Path, socket: &Path) -> Result<(), String> {
    config.validate().map_err(|problems| {
        problems
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
            .join("\n")
    })?;
    let stream = daemon::deadline(DEADLINE, UnixStream::connect(socket))
        .await
        .map_err(|error| format!("Could not reach trgbd. Nothing was saved. {error}"))?;
    let change = Change::write(config, path)?;
    let result = daemon::deadline(DEADLINE, daemon::command_reply(stream, &Command::Reload)).await;
    let (reason, uncertain) = match result {
        Ok(reply) if reply.ok => return Ok(()),
        Ok(reply) => (
            reply
                .error
                .unwrap_or_else(|| "The daemon refused the configuration".into()),
            false,
        ),
        Err(error) => (error.to_string(), true),
    };
    change
        .rollback()
        .map_err(|error| format!("{reason}. Could not restore the prior file: {error}"))?;
    if uncertain {
        let _ = daemon::request(socket, &Command::Reload).await;
    }
    Err(format!("{reason}. The configuration was not saved."))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::os::unix::net::UnixListener;

    #[test]
    fn apply_acknowledgement_keeps_the_file_but_rejection_restores_exact_bytes() {
        for accept in [true, false] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("config.toml");
            let comment = "# my saved notes\nversion = 1\n";
            fs::write(&path, comment).unwrap();
            let socket = dir.path().join("test.sock");
            let listener = UnixListener::bind(&socket).unwrap();
            let seen_path = path.clone();
            let responder = std::thread::spawn(move || {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(DEADLINE)).unwrap();
                let mut line = String::new();
                BufReader::new(&stream).read_line(&mut line).unwrap();
                assert_eq!(line.trim(), r#"{"cmd":"reload"}"#);
                assert_eq!(Config::load(seen_path).unwrap().response.poll_ms, 225);
                let reply = if accept {
                    r#"{"ok":true}"#
                } else {
                    r#"{"ok":false,"error":"rejected for test"}"#
                };
                writeln!(stream, "{reply}").unwrap();
            });
            let mut config = Config::default();
            config.response.poll_ms = 225;
            let result = futures_lite::future::block_on(apply(&config, &path, &socket));
            responder.join().unwrap();
            if accept {
                assert!(result.is_ok());
                assert_eq!(Config::load(&path).unwrap(), config);
            } else {
                assert!(result.unwrap_err().contains("rejected for test"));
                assert_eq!(fs::read_to_string(&path).unwrap(), comment);
            }
        }
    }

    #[test]
    fn invalid_or_offline_apply_does_not_create_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let socket = dir.path().join("absent.sock");
        assert!(futures_lite::future::block_on(apply(&Config::default(), &path, &socket)).is_err());
        let mut config = Config::default();
        config.alarm.clear_below_c = config.alarm.flash_at_c;
        assert!(
            futures_lite::future::block_on(apply(&config, &path, &socket))
                .unwrap_err()
                .contains("alarm.clear_below_c")
        );
        assert!(!path.exists());
    }
}
