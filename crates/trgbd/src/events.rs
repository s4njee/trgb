//! File-descriptor signal wakeups and platform-specific sampling timers.

use nix::poll::PollFlags;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::time::Duration;

#[derive(Default)]
pub struct SignalEvents {
    pub stop: bool,
    pub reload: bool,
}

#[cfg(target_os = "linux")]
mod linux {
    use super::*;
    use nix::sys::signal::{SigSet, Signal};
    use nix::sys::signalfd::{SfdFlags, SignalFd};
    use nix::sys::timerfd::{ClockId, Expiration, TimerFd, TimerFlags, TimerSetTimeFlags};

    pub struct Signals(SignalFd);

    impl Signals {
        pub fn new() -> io::Result<Self> {
            let mut mask = SigSet::empty();
            for signal in [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP] {
                mask.add(signal);
            }
            mask.thread_block()?;
            Ok(Self(SignalFd::with_flags(
                &mask,
                SfdFlags::SFD_CLOEXEC | SfdFlags::SFD_NONBLOCK,
            )?))
        }

        pub fn fd(&self) -> BorrowedFd<'_> {
            self.0.as_fd()
        }

        pub fn read(&self) -> io::Result<SignalEvents> {
            let mut events = SignalEvents::default();
            while let Some(signal) = self.0.read_signal()? {
                events.stop |= signal.ssi_signo == Signal::SIGTERM as u32
                    || signal.ssi_signo == Signal::SIGINT as u32;
                events.reload |= signal.ssi_signo == Signal::SIGHUP as u32;
            }
            Ok(events)
        }
    }

    pub struct Timer(TimerFd);

    impl Timer {
        pub fn new(poll_ms: u64) -> io::Result<Self> {
            let timer = Self(TimerFd::new(
                ClockId::CLOCK_MONOTONIC,
                TimerFlags::TFD_NONBLOCK | TimerFlags::TFD_CLOEXEC,
            )?);
            timer.arm(poll_ms, Duration::ZERO)?;
            Ok(timer)
        }

        pub fn arm(&self, poll_ms: u64, _: Duration) -> io::Result<()> {
            self.0.set(
                Expiration::Interval(Duration::from_millis(poll_ms).into()),
                TimerSetTimeFlags::empty(),
            )?;
            Ok(())
        }

        pub fn fd(&self) -> Option<BorrowedFd<'_>> {
            Some(self.0.as_fd())
        }

        pub fn deadline(&self) -> Option<Duration> {
            None
        }

        pub fn elapsed(&self, event: PollFlags, _: Duration) -> io::Result<bool> {
            let elapsed = event.contains(PollFlags::POLLIN);
            if elapsed {
                self.0.wait()?;
            }
            Ok(elapsed)
        }

        #[cfg(test)]
        pub fn period(&self) -> Duration {
            match self.0.get().unwrap().unwrap() {
                Expiration::Interval(period) | Expiration::IntervalDelayed(_, period) => {
                    period.into()
                }
                other => panic!("expected an interval timer, got {other:?}"),
            }
        }
    }
}

#[cfg(target_os = "linux")]
pub use linux::{Signals, Timer};

#[cfg(target_os = "macos")]
mod macos {
    use super::*;
    use nix::{
        libc,
        sys::signal::{self, SaFlags, SigAction, SigHandler, SigSet, Signal},
    };
    use std::cell::Cell;
    use std::io::Read;
    use std::os::{fd::AsRawFd, unix::net::UnixStream};
    use std::sync::atomic::{AtomicI32, AtomicU8, Ordering};

    static WRITER: AtomicI32 = AtomicI32::new(-1);
    static PENDING: AtomicU8 = AtomicU8::new(0);
    const STOP: u8 = 1;
    const RELOAD: u8 = 2;

    extern "C" fn notify(signum: i32) {
        PENDING.fetch_or(
            if signum == libc::SIGHUP { RELOAD } else { STOP },
            Ordering::Relaxed,
        );
        let fd = WRITER.load(Ordering::Relaxed);
        if fd >= 0 {
            // SAFETY: write to a nonblocking socket kept open until all
            // handlers are removed. A full buffer already wakes poll.
            unsafe {
                let errno = libc::__error();
                let saved = *errno;
                let byte = 1u8;
                libc::write(fd, (&raw const byte).cast(), 1);
                *errno = saved;
            }
        }
    }

    pub struct Signals {
        reader: UnixStream,
        _writer: UnixStream,
        previous: Vec<(Signal, SigAction)>,
    }

    impl Signals {
        pub fn new() -> io::Result<Self> {
            let (reader, writer) = UnixStream::pair()?;
            reader.set_nonblocking(true)?;
            writer.set_nonblocking(true)?;
            WRITER
                .compare_exchange(-1, writer.as_raw_fd(), Ordering::Relaxed, Ordering::Relaxed)
                .map_err(|_| io::Error::other("signal reader already installed"))?;
            let mut signals = Self {
                reader,
                _writer: writer,
                previous: Vec::new(),
            };
            let action = SigAction::new(
                SigHandler::Handler(notify),
                SaFlags::empty(),
                SigSet::empty(),
            );
            for sig in [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP] {
                // SAFETY: notify uses only lock-free atomics and async-signal-safe write.
                signals
                    .previous
                    .push((sig, unsafe { signal::sigaction(sig, &action) }?));
            }
            Ok(signals)
        }

        pub fn fd(&self) -> BorrowedFd<'_> {
            self.reader.as_fd()
        }

        pub fn read(&self) -> io::Result<SignalEvents> {
            let mut buffer = [0u8; 128];
            loop {
                match (&self.reader).read(&mut buffer) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error),
                }
            }
            let pending = PENDING.swap(0, Ordering::Relaxed);
            Ok(SignalEvents {
                stop: pending & STOP != 0,
                reload: pending & RELOAD != 0,
            })
        }
    }

    impl Drop for Signals {
        fn drop(&mut self) {
            for (sig, action) in self.previous.drain(..).rev() {
                // SAFETY: restore the action saved by sigaction.
                let _ = unsafe { signal::sigaction(sig, &action) };
            }
            WRITER.store(-1, Ordering::Relaxed);
            PENDING.store(0, Ordering::Relaxed);
        }
    }

    pub struct Timer {
        period: Cell<Duration>,
        next: Cell<Duration>,
    }

    impl Timer {
        pub fn new(poll_ms: u64) -> io::Result<Self> {
            let period = Duration::from_millis(poll_ms);
            Ok(Self {
                period: Cell::new(period),
                next: Cell::new(period),
            })
        }

        pub fn arm(&self, poll_ms: u64, now: Duration) -> io::Result<()> {
            let period = Duration::from_millis(poll_ms);
            self.period.set(period);
            self.next.set(now + period);
            Ok(())
        }

        pub fn fd(&self) -> Option<BorrowedFd<'_>> {
            None
        }

        pub fn deadline(&self) -> Option<Duration> {
            Some(self.next.get())
        }

        pub fn elapsed(&self, _: PollFlags, now: Duration) -> io::Result<bool> {
            let Some(next) = next_sample_deadline(self.next.get(), self.period.get(), now) else {
                return Ok(false);
            };
            self.next.set(next);
            Ok(true)
        }

        #[cfg(test)]
        pub fn period(&self) -> Duration {
            self.period.get()
        }
    }
}

#[cfg(target_os = "macos")]
pub use macos::{Signals, Timer};

#[cfg(any(target_os = "macos", test))]
fn next_sample_deadline(deadline: Duration, period: Duration, now: Duration) -> Option<Duration> {
    let elapsed = now.checked_sub(deadline)?;
    let remainder = elapsed.as_nanos() % period.as_nanos();
    Some(now + period - Duration::from_nanos(remainder as u64))
}

#[cfg(test)]
#[test]
fn polling_clock_keeps_its_phase_after_a_late_wakeup() {
    let ms = Duration::from_millis;
    assert_eq!(next_sample_deadline(ms(100), ms(100), ms(99)), None);
    assert_eq!(
        next_sample_deadline(ms(100), ms(100), ms(100)),
        Some(ms(200))
    );
    assert_eq!(
        next_sample_deadline(ms(100), ms(100), ms(328)),
        Some(ms(400))
    );
}
