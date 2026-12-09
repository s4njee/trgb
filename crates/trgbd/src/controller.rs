use std::io;
#[cfg(target_os = "linux")]
use std::os::fd::{AsFd, BorrowedFd};
use std::time::Duration;

use trgb_core::config::Headers;
use trgb_core::device::MysticDevice;
use trgb_core::engine::Output;
use trgb_core::mystic185::{Report, SAVE_OFFSET};

pub const RETRY: Duration = Duration::from_secs(2);

#[derive(Default)]
pub struct Controller {
    connection: Option<Connection>,
    next_discovery: Duration,
    offline_announced: bool,
    #[cfg(target_os = "macos")]
    next_health_check: Duration,
}

struct Connection {
    device: MysticDevice,
    last_sent: Report,
    synced: bool,
    modified: bool,
}

impl Controller {
    #[cfg(target_os = "linux")]
    pub fn fd(&self) -> Option<BorrowedFd<'_>> {
        self.connection.as_ref().map(|c| c.device.as_fd())
    }

    pub fn name(&self) -> Option<&str> {
        #[cfg(target_os = "macos")]
        return self.connection.as_ref().map(|c| c.device.layout().name);
        #[cfg(target_os = "linux")]
        self.connection
            .as_ref()?
            .device
            .node()
            .file_name()?
            .to_str()
    }

    pub fn retry_deadline(&self) -> Option<Duration> {
        self.connection.is_none().then_some(self.next_discovery)
    }

    pub fn discover(&mut self, now: Duration) {
        #[cfg(target_os = "macos")]
        if now >= self.next_health_check
            && let Some(connection) = &self.connection
        {
            // IOKit has no descriptor to poll for removal. Check the
            // feature report periodically even if the colour is steady.
            self.next_health_check = now + RETRY;
            if let Err(error) = connection.device.get_report() {
                self.lost(now, &error);
            }
        }
        if self.connection.is_some() || now < self.next_discovery {
            return;
        }
        match MysticDevice::discover() {
            Ok(device) => {
                if self.offline_announced {
                    crate::openrgb::warn_if_running();
                }
                let status = if self.offline_announced {
                    "controller back"
                } else {
                    "controller ready"
                };
                #[cfg(target_os = "linux")]
                eprintln!(
                    "trgbd: {status}: {} · {}",
                    device.layout().name,
                    device.node().display()
                );
                #[cfg(target_os = "macos")]
                {
                    eprintln!("trgbd: {status}: {}", device.layout().name);
                    self.next_health_check = now + RETRY;
                }
                self.offline_announced = false;
                let mut last_sent = *device.original_report();
                last_sent[SAVE_OFFSET] = 0;
                self.connection = Some(Connection {
                    device,
                    last_sent,
                    synced: false,
                    modified: false,
                });
            }
            Err(error) => self.lost(now, &error),
        }
    }

    pub fn lost(&mut self, now: Duration, error: &io::Error) {
        self.connection = None;
        self.next_discovery = now + RETRY;
        if !self.offline_announced {
            eprintln!("trgbd: controller lost: {error}; retrying every 2 s");
            self.offline_announced = true;
        }
    }

    /// Return whether an actual HID write succeeded.
    pub fn apply(&mut self, now: Duration, headers: &Headers, output: Output) -> bool {
        let Some(connection) = &mut self.connection else {
            return false;
        };
        if !output.changed && connection.synced {
            return false;
        }
        let mut report = *connection.device.original_report();
        connection
            .device
            .layout()
            .paint(&mut report, headers, output.effect, output.rgb);
        connection.synced = true;
        if report == connection.last_sent {
            return false;
        }
        match connection.device.set_report(&report) {
            Ok(()) => {
                connection.last_sent = report;
                connection.modified = true;
                true
            }
            Err(error) => {
                self.lost(now, &error);
                false
            }
        }
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Some(connection) = self.connection.take()
            && connection.modified
        {
            match connection.device.restore() {
                Ok(()) => eprintln!("trgbd: restored original controller report"),
                Err(error) => {
                    eprintln!("trgbd: could not restore original controller report: {error}")
                }
            }
        }
    }
}
