mod cli;
mod controller;
mod events;
mod openrgb;
mod replay;
mod socket;
mod telemetry;

use std::env;
use std::io;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use trgb_core::config::{Config, ConfigError};
use trgb_core::cpu_usage::CpuUsage;
use trgb_core::engine::{Effect, Engine, Output};
use trgb_core::protocol::{Command, Event, Reply};
use trgb_core::sensor::TctlSensor;

use crate::cli::Options;
use crate::controller::{Controller, RETRY};
use crate::events::{Signals, Timer};
use crate::socket::{Clients, MAX_CLIENTS, RuntimeSocket};
use crate::telemetry::Telemetry;

const STATUS_INTERVAL: Duration = Duration::from_millis(250);
const PREVIEW_INTERVAL: Duration = Duration::from_millis(50);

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
    if options.probe {
        return probe().map_err(Into::into);
    }
    let config_path = std::path::absolute(match options.config {
        Some(path) => path,
        None => Config::default_path()?,
    })?;
    let (config, config_ok) = match Config::load(&config_path) {
        Ok(config) => (config, true),
        Err(error) => {
            eprintln!(
                "trgbd: {}: {error}\ntrgbd: using defaults",
                config_path.display()
            );
            (Config::default(), false)
        }
    };
    let mut engine = Engine::new(config).map_err(ConfigError::Invalid)?;
    if let Some(path) = options.replay {
        return replay::play(&path, &mut engine).map_err(Into::into);
    }

    live(
        engine,
        &config_path,
        config_ok,
        options.verbose,
        options.dry_run,
    )?;
    Ok(())
}

fn probe() -> io::Result<()> {
    use trgb_core::device::MysticDevice;

    let controller = MysticDevice::discover();
    let sensor = TctlSensor::discover().and_then(|sensor| sensor.read_celsius());
    match &controller {
        Ok(device) => println!(
            "RGB controller: {} (185-byte report read successfully)",
            device.layout().name
        ),
        Err(error) => eprintln!("RGB controller: {error}"),
    }
    match &sensor {
        Ok(temp) => println!("CPU package temperature: {temp:.2} °C"),
        Err(error) => eprintln!("CPU package temperature: {error}"),
    }
    controller?;
    sensor?;
    Ok(())
}

fn live(
    engine: Engine,
    config_path: &Path,
    config_ok: bool,
    verbose: bool,
    dry_run: bool,
) -> io::Result<()> {
    let signals = Signals::new()?;
    let socket = RuntimeSocket::bind()?;
    let timer = Timer::new(engine.config().response.poll_ms)?;
    if dry_run {
        eprintln!("trgbd: dry run; no HID writes");
    } else {
        openrgb::warn_if_running();
    }

    let mut gauge = Gauge {
        engine,
        sensor: Sensor::default(),
        cpu_usage: None,
        controller: (!dry_run).then(Controller::default),
        verbose,
        config_ok,
        config_revision: 0,
        telemetry: Telemetry::default(),
        last_tick: Duration::ZERO,
    };
    let mut clients = Clients::default();
    let mut status_due: Option<Duration> = None;
    let mut preview_due: Option<Duration> = None;
    let clock = Instant::now();
    gauge.tick(clock.elapsed());
    loop {
        #[cfg(target_os = "linux")]
        let hid = gauge.controller.as_ref().and_then(Controller::fd);
        let mut fds: [PollFd<'_>; 4 + MAX_CLIENTS] =
            std::array::from_fn(|_| PollFd::new(socket.listener.as_fd(), PollFlags::empty()));
        fds[0] = PollFd::new(signals.fd(), PollFlags::POLLIN);
        if let Some(fd) = timer.fd() {
            fds[1] = PollFd::new(fd, PollFlags::POLLIN);
        }
        fds[2] = PollFd::new(socket.listener.as_fd(), PollFlags::POLLIN);
        #[cfg(target_os = "linux")]
        if let Some(hid) = hid {
            fds[3] = PollFd::new(hid, PollFlags::empty());
        }
        clients.poll_fds(&mut fds[4..]);
        let retry_due = gauge
            .controller
            .as_ref()
            .and_then(Controller::retry_deadline);
        let until = wake_timeout(
            clock.elapsed(),
            [
                status_due,
                preview_due,
                gauge.engine.preview_deadline(),
                retry_due,
                timer.deadline(),
            ],
        );
        match poll(&mut fds, until) {
            Ok(_) => {}
            Err(Errno::EINTR) => continue,
            Err(error) => return Err(error.into()),
        }
        let [
            signal_event,
            tick_event,
            socket_event,
            _hid_event,
            client_events @ ..,
        ] = fds.map(|fd| fd.revents().unwrap_or_else(PollFlags::empty));

        let mut should_reload = false;
        if signal_event.contains(PollFlags::POLLIN) {
            let events = signals.read()?;
            if events.stop {
                return Ok(());
            }
            should_reload = events.reload;
        }

        let now = clock.elapsed();
        #[cfg(target_os = "linux")]
        if _hid_event.intersects(PollFlags::POLLERR | PollFlags::POLLHUP | PollFlags::POLLNVAL)
            && let Some(controller) = &mut gauge.controller
        {
            controller.lost(
                now,
                &io::Error::new(io::ErrorKind::NotConnected, "hidraw device disconnected"),
            );
        }

        let timer_elapsed = timer.elapsed(tick_event, now)?;
        let mut reloaded = should_reload && gauge.reload(config_path, &timer, now).is_ok();
        for (id, event) in client_events
            .into_iter()
            .enumerate()
            .filter(|(_, event)| !event.is_empty())
        {
            for request in clients.receive(id, event) {
                match request {
                    Ok(Command::Subscribe) => {
                        clients.subscribe(id);
                        clients.send(id, &gauge.telemetry.history(now));
                    }
                    Ok(Command::Config) => clients.send(
                        id,
                        &Event::Config {
                            config: gauge.engine.config().clone(),
                            path: config_path.to_string_lossy().into_owned(),
                            revision: gauge.config_revision,
                        },
                    ),
                    Ok(Command::Reload) => {
                        let result = gauge.reload(config_path, &timer, now);
                        reloaded |= result.is_ok();
                        clients.send(id, &Reply::from_result(result));
                    }
                    Ok(Command::Preview { tctl }) => {
                        let result = if gauge.engine.set_preview(tctl, now) {
                            preview_due
                                .get_or_insert((gauge.last_tick + PREVIEW_INTERVAL).max(now));
                            Ok(())
                        } else {
                            Err("preview temperature must be from 30 to 100 °C".to_owned())
                        };
                        clients.send(id, &Reply::from_result(result));
                    }
                    Err(error) => clients.send(id, &Reply::from_result(Err(error))),
                }
            }
        }

        if socket_event.contains(PollFlags::POLLIN) {
            clients.accept(&socket.listener)?;
        }

        let now = clock.elapsed();
        if timer_elapsed
            || reloaded
            || preview_due.is_some_and(|when| now >= when)
            || gauge
                .engine
                .preview_deadline()
                .is_some_and(|when| now >= when)
            || gauge
                .controller
                .as_ref()
                .and_then(Controller::retry_deadline)
                .is_some_and(|when| now >= when)
        {
            gauge.tick(now);
            preview_due = None;
        }

        if clients.has_subscribers() {
            let when = status_due.get_or_insert(now);
            if now >= *when {
                let device = gauge.controller.as_ref().and_then(Controller::name);
                clients.broadcast(&gauge.telemetry.status(
                    now,
                    device,
                    gauge.config_ok,
                    gauge.config_revision,
                ));
                *when = now + STATUS_INTERVAL;
            }
        } else {
            status_due = None;
        }
    }
}

fn wake_timeout(now: Duration, deadlines: [Option<Duration>; 5]) -> PollTimeout {
    deadlines
        .into_iter()
        .flatten()
        .min()
        .map_or(PollTimeout::NONE, |when| {
            let ms = when.saturating_sub(now).as_nanos().div_ceil(1_000_000);
            PollTimeout::try_from(ms).unwrap_or(PollTimeout::MAX)
        })
}

struct Gauge {
    engine: Engine,
    sensor: Sensor,
    cpu_usage: Option<CpuUsage>,
    controller: Option<Controller>,
    verbose: bool,
    config_ok: bool,
    config_revision: u64,
    telemetry: Telemetry,
    last_tick: Duration,
}

impl Gauge {
    fn reload(&mut self, path: &Path, timer: &Timer, now: Duration) -> Result<(), String> {
        let result = (|| {
            let config = Config::load(path).map_err(|error| error.to_string())?;
            if config.response.poll_ms != self.engine.config().response.poll_ms {
                timer
                    .arm(config.response.poll_ms, now)
                    .map_err(|error| error.to_string())?;
            }
            if &config != self.engine.config() {
                self.engine
                    .set_config(config)
                    .map_err(|error| ConfigError::Invalid(error).to_string())?;
                self.config_revision = self.config_revision.saturating_add(1);
            }
            Ok(())
        })();
        match &result {
            Ok(()) => {
                let recovery = if self.config_ok { "" } else { " after error" };
                eprintln!(
                    "trgbd: configuration reloaded{recovery}: {}",
                    path.display()
                );
            }
            Err(error) => eprintln!(
                "trgbd: {}: {error}\ntrgbd: keeping the previous configuration",
                path.display()
            ),
        }
        self.config_ok = result.is_ok();
        result
    }

    fn tick(&mut self, now: Duration) {
        self.last_tick = now;
        if let Some(controller) = &mut self.controller {
            controller.discover(now);
        }
        let Some(tctl) = self.sensor.read(now) else {
            self.telemetry.sample(now, None, false);
            return;
        };
        let usage = if self.engine.config().response.cpu_usage_boost_pct == 0 {
            self.cpu_usage = None;
            None
        } else {
            self.cpu_usage
                .get_or_insert_with(CpuUsage::default)
                .sample(now)
        };
        let output = self.engine.tick_with_usage(tctl, usage, now);
        let wrote = self
            .controller
            .as_mut()
            .is_some_and(|controller| controller.apply(now, &self.engine.config().headers, output));
        if self.verbose && (wrote || self.controller.is_none() && output.changed) {
            eprintln!("trgbd: Tctl {:5.1} {}", tctl, format_output(output));
        }
        self.telemetry.sample(now, Some(output), wrote);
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
                    eprintln!("trgbd: CPU temperature sensor back");
                    self.offline = false;
                }
                Some(sample)
            }
            Err(error) => {
                self.handle = None;
                self.retry = now + RETRY;
                if !self.offline {
                    eprintln!(
                        "trgbd: CPU temperature sensor unavailable: {error}; retrying every 2 s"
                    );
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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reload_keeps_old_config_on_error_and_rearms_timer_only_after_validation() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        let timer = Timer::new(100).unwrap();
        let mut gauge = Gauge {
            engine: Engine::new(Config::default()).unwrap(),
            sensor: Sensor::default(),
            cpu_usage: None,
            controller: None,
            verbose: false,
            config_ok: true,
            config_revision: 0,
            telemetry: Telemetry::default(),
            last_tick: Duration::ZERO,
        };

        fs::write(
            &path,
            "[response]\npoll_ms = 23\nrise_tau_s = -1.0\nfall_tau_s = 20.0\n",
        )
        .unwrap();
        let error = gauge.reload(&path, &timer, Duration::ZERO).unwrap_err();
        assert!(error.contains("response.rise_tau_s"));
        assert!(error.contains("response.fall_tau_s"));
        assert!(!gauge.config_ok);
        assert_eq!(gauge.engine.config().response.poll_ms, 100);
        assert_eq!(timer.period(), Duration::from_millis(100));

        fs::write(&path, "[response]\npoll_ms = 23\n").unwrap();
        gauge.reload(&path, &timer, Duration::ZERO).unwrap();
        assert!(gauge.config_ok);
        assert_eq!(gauge.engine.config().response.poll_ms, 23);
        assert_eq!(timer.period(), Duration::from_millis(23));
    }
}
