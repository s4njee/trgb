mod cli;
mod controller;
mod replay;
mod socket;

use std::env;
use std::io;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{SigSet, Signal};
use nix::sys::signalfd::{SfdFlags, SignalFd};
use nix::sys::timerfd::{ClockId, Expiration, TimerFd, TimerFlags, TimerSetTimeFlags};
use trgb_core::config::{Config, ConfigError};
use trgb_core::engine::{Effect, Engine, Output};
use trgb_core::sensor::TctlSensor;

use crate::cli::Options;
use crate::controller::{Controller, RETRY};
use crate::socket::RuntimeSocket;

fn main() -> ExitCode {
    match cli::parse(env::args_os().skip(1)) {
        Ok(None) => {
            println!("{}", cli::USAGE);
            ExitCode::SUCCESS
        }
        Ok(Some(options)) => match run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("trgbd: {error}");
                ExitCode::FAILURE
            }
        },
        Err(error) => {
            eprintln!("trgbd: {error}\n{}", cli::USAGE);
            ExitCode::from(2)
        }
    }
}

fn run(options: Options) -> Result<(), Box<dyn std::error::Error>> {
    let config_path = match options.config {
        Some(path) => path,
        None => Config::default_path()?,
    };
    let config = match Config::load(&config_path) {
        Ok(config) => config,
        Err(error) => {
            eprintln!(
                "trgbd: {}: {error}\ntrgbd: using defaults",
                config_path.display()
            );
            Config::default()
        }
    };
    let mut engine = Engine::new(config).map_err(ConfigError::Invalid)?;
    if let Some(path) = options.replay {
        return replay::play(&path, &mut engine).map_err(Into::into);
    }

    live(engine, &config_path, options.verbose, options.dry_run)?;
    Ok(())
}

fn arm_timer(timer: &TimerFd, poll_ms: u64) -> io::Result<()> {
    timer.set(
        Expiration::Interval(Duration::from_millis(poll_ms).into()),
        TimerSetTimeFlags::empty(),
    )?;
    Ok(())
}

fn signal_fd() -> io::Result<SignalFd> {
    let mut mask = SigSet::empty();
    for signal in [Signal::SIGTERM, Signal::SIGINT, Signal::SIGHUP] {
        mask.add(signal);
    }
    mask.thread_block()?;
    Ok(SignalFd::with_flags(
        &mask,
        SfdFlags::SFD_CLOEXEC | SfdFlags::SFD_NONBLOCK,
    )?)
}

fn live(engine: Engine, _config_path: &Path, verbose: bool, dry_run: bool) -> io::Result<()> {
    let signals = signal_fd()?;
    let socket = RuntimeSocket::bind()?;
    let timer = TimerFd::new(
        ClockId::CLOCK_MONOTONIC,
        TimerFlags::TFD_NONBLOCK | TimerFlags::TFD_CLOEXEC,
    )?;
    arm_timer(&timer, engine.config().response.poll_ms)?;
    if dry_run {
        eprintln!("trgbd: dry run; no HID writes");
    }

    let mut gauge = Gauge {
        engine,
        sensor: Sensor::default(),
        controller: (!dry_run).then(Controller::default),
        verbose,
    };
    let clock = Instant::now();
    gauge.tick(clock.elapsed());
    loop {
        let hid = gauge.controller.as_ref().and_then(Controller::fd);
        let mut fds = [
            PollFd::new(signals.as_fd(), PollFlags::POLLIN),
            PollFd::new(timer.as_fd(), PollFlags::POLLIN),
            PollFd::new(socket.listener.as_fd(), PollFlags::POLLIN),
            PollFd::new(hid.unwrap_or_else(|| timer.as_fd()), PollFlags::empty()),
        ];
        let len = if hid.is_some() { 4 } else { 3 };
        match poll(&mut fds[..len], PollTimeout::NONE) {
            Ok(_) => {}
            Err(Errno::EINTR) => continue,
            Err(error) => return Err(error.into()),
        }
        let [signal_event, tick_event, socket_event, hid_event] =
            fds.map(|fd| fd.revents().unwrap_or_else(PollFlags::empty));

        if signal_event.contains(PollFlags::POLLIN) {
            while let Some(signal) = signals.read_signal()? {
                if signal.ssi_signo == Signal::SIGTERM as u32
                    || signal.ssi_signo == Signal::SIGINT as u32
                {
                    return Ok(());
                }
            }
        }

        let now = clock.elapsed();
        if hid_event.intersects(PollFlags::POLLERR | PollFlags::POLLHUP | PollFlags::POLLNVAL)
            && let Some(controller) = &mut gauge.controller
        {
            controller.lost(
                now,
                &io::Error::new(io::ErrorKind::NotConnected, "hidraw device disconnected"),
            );
        }

        if tick_event.contains(PollFlags::POLLIN) {
            timer.wait()?;
            gauge.tick(now);
        }

        if socket_event.contains(PollFlags::POLLIN) {
            // T2.3 adds the client protocol. Until then, don't leave queued
            // connections spinning the event loop.
            for _ in 0..4 {
                match socket.listener.accept() {
                    Ok((stream, _)) => drop(stream),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                    Err(error) => return Err(error),
                }
            }
        }
    }
}

struct Gauge {
    engine: Engine,
    sensor: Sensor,
    controller: Option<Controller>,
    verbose: bool,
}

impl Gauge {
    fn tick(&mut self, now: Duration) {
        if let Some(controller) = &mut self.controller {
            controller.discover(now);
        }
        let Some(tctl) = self.sensor.read(now) else {
            return;
        };
        let output = self.engine.tick(tctl, now);
        let wrote = self
            .controller
            .as_mut()
            .is_some_and(|controller| controller.apply(now, &self.engine.config().headers, output));
        if self.verbose && (wrote || self.controller.is_none() && output.changed) {
            eprintln!("trgbd: Tctl {:5.1} {}", tctl, format_output(output));
        }
    }
}

#[derive(Default)]
struct Sensor {
    handle: Option<TctlSensor>,
    retry: Duration,
    offline: bool,
}

impl Sensor {
    fn read(&mut self, now: Duration) -> Option<f64> {
        if now < self.retry {
            return None;
        }
        let sample = match self.handle.as_ref() {
            Some(handle) => handle.read_celsius(),
            None => TctlSensor::discover().and_then(|handle| {
                let reading = handle.read_celsius()?;
                self.handle = Some(handle);
                Ok(reading)
            }),
        };
        match sample {
            Ok(sample) => {
                if self.offline {
                    eprintln!("trgbd: k10temp sensor back");
                    self.offline = false;
                }
                Some(sample)
            }
            Err(error) => {
                self.handle = None;
                self.retry = now + RETRY;
                if !self.offline {
                    eprintln!("trgbd: k10temp sensor unavailable: {error}; retrying every 2 s");
                    self.offline = true;
                }
                None
            }
        }
    }
}

fn format_output(output: Output) -> String {
    let [r, g, b] = output.rgb;
    let effect = match output.effect {
        Effect::Static => "static",
        Effect::Flashing => "flashing",
    };
    format!(
        "smooth {:5.1} -> {effect} #{r:02X}{g:02X}{b:02X}",
        output.smoothed_c
    )
}
