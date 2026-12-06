use crate::daemon;
use async_channel::{Receiver, Sender};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use trgb_core::protocol::Command;

const INTERVAL: Duration = Duration::from_millis(50);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Change {
    Show(f64),
    End,
}
impl Change {
    fn temperature(self) -> Option<f64> {
        match self {
            Self::Show(t) => Some(t),
            Self::End => None,
        }
    }
}
type Latest = Arc<Mutex<Option<Change>>>;

pub struct Input {
    signal: Sender<()>,
    value: Latest,
}
pub struct Feed {
    signal: Receiver<()>,
    value: Latest,
}

pub fn channel() -> (Input, Feed) {
    let (tx, rx) = async_channel::bounded(1);
    let value = Arc::new(Mutex::new(None));
    (
        Input {
            signal: tx,
            value: value.clone(),
        },
        Feed { signal: rx, value },
    )
}

impl Input {
    pub fn push(&self, change: Change) {
        if let Ok(mut latest) = self.value.lock() {
            *latest = Some(change);
        }
        let _ = self.signal.try_send(());
    }
}

pub async fn run(path: PathBuf, feed: Feed, errors: Sender<String>) {
    let mut next = Instant::now();
    while feed.signal.recv().await.is_ok() {
        let delay = next.saturating_duration_since(Instant::now());
        if !delay.is_zero() {
            async_io::Timer::after(delay).await;
        }
        let value = feed.value.lock().ok().and_then(|mut latest| latest.take());
        if let Some(change) = value {
            next = Instant::now() + INTERVAL;
            let result = daemon::request(
                &path,
                &Command::Preview {
                    tctl: change.temperature(),
                },
            )
            .await;
            match result {
                Ok(reply) if reply.ok => {}
                Ok(reply) => {
                    let _ = errors.try_send(
                        reply
                            .error
                            .unwrap_or_else(|| "Daemon rejected LED preview".into()),
                    );
                }
                Err(error) => {
                    let _ = errors.try_send(format!("LED preview unavailable: {error}"));
                }
            }
        }
    }
}

pub async fn clear(path: &Path) {
    let _ = daemon::request(path, &Command::Preview { tctl: None }).await;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_newest_value_wins_and_cancel_supersedes_queued_colours() {
        let (input, feed) = channel();
        input.push(Change::Show(70.0));
        input.push(Change::Show(80.0));
        assert_eq!(*feed.value.lock().unwrap(), Some(Change::Show(80.0)));
        input.push(Change::End);
        assert_eq!(*feed.value.lock().unwrap(), Some(Change::End));
        assert_eq!(feed.signal.len(), 1);
        assert_eq!(INTERVAL, Duration::from_millis(50));
    }
}
