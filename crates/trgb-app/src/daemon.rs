//! The editor's nonblocking client for the daemon. Dropping its task closes the subscription.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command as Process;
use std::time::Duration;

use async_channel::Sender;
use async_net::unix::UnixStream;
use futures_lite::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use gpui::BackgroundExecutor;
use trgb_core::protocol::{Command, Event, MAX_LINE_BYTES, Message, Reply, SOCKET_FILE};

pub const RECONNECT_DELAY: Duration = Duration::from_secs(2);

#[derive(Debug)]
pub enum Update {
    Event(Event),
    Disconnected,
}

pub fn socket_path() -> io::Result<PathBuf> {
    Ok(trgb_core::runtime::runtime_dir()?.join(SOCKET_FILE))
}

pub async fn watch(path: PathBuf, events: Sender<Update>, executor: BackgroundExecutor) {
    while !events.is_closed() {
        let _ = watch_connection(&path, &events).await;
        if events.send(Update::Disconnected).await.is_err() {
            break;
        }
        executor.timer(RECONNECT_DELAY).await;
    }
}

async fn watch_connection(path: &Path, events: &Sender<Update>) -> io::Result<()> {
    let stream = UnixStream::connect(path).await?;
    let mut writer = stream.clone();
    send(&mut writer, &Command::Subscribe).await?;
    send(&mut writer, &Command::Config).await?;
    let mut config_in_flight = true;
    let mut config_revision = None;
    let mut feed = BufReader::new(stream);
    let mut line = String::new();
    loop {
        let Message::Event(event) = receive(&mut feed, &mut line).await? else {
            continue;
        };
        match &event {
            Event::Status(status)
                if !config_in_flight && config_revision != Some(status.config_revision) =>
            {
                send(&mut writer, &Command::Config).await?;
                config_in_flight = true;
            }
            Event::Config { revision, .. } => {
                config_revision = Some(*revision);
                config_in_flight = false;
            }
            _ => {}
        }
        events.send(Update::Event(event)).await.map_err(|_| {
            io::Error::new(io::ErrorKind::BrokenPipe, "editor closed the daemon feed")
        })?;
    }
}

pub async fn request(path: &Path, command: &Command) -> io::Result<Reply> {
    deadline(Duration::from_secs(2), async {
        let stream = UnixStream::connect(path).await?;
        command_reply(stream, command).await
    })
    .await
}

pub(crate) async fn command_reply(mut stream: UnixStream, command: &Command) -> io::Result<Reply> {
    send(&mut stream, command).await?;
    match receive(&mut BufReader::new(stream), &mut String::new()).await? {
        Message::Reply(reply) => Ok(reply),
        _ => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a command reply from trgbd",
        )),
    }
}

pub(crate) async fn deadline<T>(
    duration: Duration,
    future: impl std::future::Future<Output = io::Result<T>>,
) -> io::Result<T> {
    futures_lite::future::race(future, async move {
        async_io::Timer::after(duration).await;
        Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "the daemon did not respond within the timeout",
        ))
    })
    .await
}

async fn send(stream: &mut UnixStream, command: &Command) -> io::Result<()> {
    let mut data = serde_json::to_vec(command).map_err(io::Error::other)?;
    data.push(b'\n');
    stream.write_all(&data).await
}

async fn receive(feed: &mut BufReader<UnixStream>, line: &mut String) -> io::Result<Message> {
    line.clear();
    if feed.read_line(line).await? == 0 {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "trgbd disconnected",
        ));
    }
    if line.len() > 4 * MAX_LINE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "trgbd message exceeds the supported size",
        ));
    }
    serde_json::from_str(line).map_err(io::Error::other)
}

pub fn start_user_service() -> Result<(), String> {
    #[cfg(target_os = "linux")]
    let (service_manager, args) = ("systemctl", ["--user", "start", "trgbd"]);
    #[cfg(target_os = "macos")]
    let target = format!("gui/{}/io.trgb.trgbd", unsafe { nix::libc::geteuid() });
    #[cfg(target_os = "macos")]
    let (service_manager, args) = ("launchctl", ["kickstart", &target]);
    let output = Process::new(service_manager)
        .args(args)
        .output()
        .map_err(|error| format!("Could not run {service_manager}: {error}"))?;
    if output.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&output.stderr);
    let reason = stderr.trim();
    Err(if reason.is_empty() {
        format!("Could not start trgbd ({})", output.status)
    } else {
        reason.replace('\n', " ")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader as SyncReader, Write};
    use std::os::unix::net::UnixListener;
    use std::thread;
    use trgb_core::{config::Config, protocol::Status};

    fn next_command(reader: &mut SyncReader<&std::os::unix::net::UnixStream>) -> Command {
        let mut line = String::new();
        assert!(reader.read_line(&mut line).unwrap() > 0);
        serde_json::from_str(&line).unwrap()
    }

    #[test]
    fn subscription_reads_history_and_refreshes_the_active_config_on_revision_change() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join(SOCKET_FILE);
        let listener = UnixListener::bind(&path).unwrap();
        let fixture = thread::spawn(move || {
            let (mut server, _) = listener.accept().unwrap();
            server
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let reader = &mut SyncReader::new(&server);
            assert_eq!(next_command(reader), Command::Subscribe);
            assert_eq!(next_command(reader), Command::Config);

            let mut writer = &server;
            for event in [
                Event::History {
                    tctl: vec![71.25, 71.5],
                },
                Event::Config {
                    config: Config::default(),
                    path: "/tmp/test.toml".into(),
                    revision: 0,
                },
                Event::Status(Status {
                    tctl: Some(73.0),
                    smooth: Some(72.5),
                    cpu_usage_pct: None,
                    rgb: Some("#4AFF00".into()),
                    effect: None,
                    writes_per_s: 2.0,
                    device: Some("hidraw3".into()),
                    config_ok: true,
                    config_revision: 1,
                }),
            ] {
                writeln!(writer, "{}", serde_json::to_string(&event).unwrap()).unwrap();
            }
            assert_eq!(next_command(reader), Command::Config);
            let config = Event::Config {
                config: Config::default(),
                path: "/tmp/new.toml".into(),
                revision: 1,
            };
            writeln!(server, "{}", serde_json::to_string(&config).unwrap()).unwrap();
        });

        futures_lite::future::block_on(async {
            let (tx, rx) = async_channel::bounded(8);
            assert_eq!(
                watch_connection(&path, &tx).await.unwrap_err().kind(),
                io::ErrorKind::UnexpectedEof
            );
            assert!(
                matches!(rx.try_recv().unwrap(), Update::Event(Event::History { tctl }) if tctl == [71.25, 71.5])
            );
            assert!(matches!(
                rx.try_recv().unwrap(),
                Update::Event(Event::Config { revision: 0, .. })
            ));
            assert!(
                matches!(rx.try_recv().unwrap(), Update::Event(Event::Status(s)) if s.device.as_deref() == Some("hidraw3"))
            );
            assert!(matches!(
                rx.try_recv().unwrap(),
                Update::Event(Event::Config { revision: 1, .. })
            ));
        });
        fixture.join().unwrap();
    }
}
