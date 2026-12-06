use std::fs;
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use nix::sys::signal::{Signal, kill};
use nix::unistd::Pid;

struct Running(Child);

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn replay_runs_offline_with_deterministic_output() {
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("test.trace");
    let config = dir.path().join("nonexistent.toml");
    fs::write(&trace, "0 70000\n100 79000\n200 85000\n1500 88000\n").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_trgbd"))
        .env_remove("XDG_RUNTIME_DIR")
        .args(["-n", "-c"])
        .arg(config)
        .arg("--replay")
        .arg(trace)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert_eq!(text.lines().count(), 4);
    assert!(
        text.starts_with("0 70000 smooth  70.0 -> static #00FF00\n"),
        "{text}"
    );
    assert!(
        text.contains("1500 88000 smooth  87.9 -> static #FF0200\n"),
        "{text}"
    );
}

#[test]
fn dry_run_has_single_thread_and_releases_its_socket_on_term() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("trgb.sock");
    let config = dir.path().join("nonexistent.toml");
    let mut child = Running(
        Command::new(env!("CARGO_BIN_EXE_trgbd"))
            .env("XDG_RUNTIME_DIR", dir.path())
            .args(["-n", "-c"])
            .arg(config)
            .stderr(Stdio::piped())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while !socket.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "socket did not start"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let pid = child.0.id();
    assert_eq!(
        fs::read_dir(format!("/proc/{pid}/task")).unwrap().count(),
        1
    );
    kill(Pid::from_raw(pid as i32), Signal::SIGTERM).unwrap();
    loop {
        if let Some(status) = child.0.try_wait().unwrap() {
            assert!(status.success());
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "daemon did not stop"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert!(!socket.exists());
}

#[test]
fn sighup_reports_every_validation_failure_and_then_recovers() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let socket = dir.path().join("trgb.sock");
    let log = dir.path().join("stderr.log");
    let child = Running(
        Command::new(env!("CARGO_BIN_EXE_trgbd"))
            .env("XDG_RUNTIME_DIR", dir.path())
            .args(["-n", "-c"])
            .arg(&path)
            .stderr(fs::File::create(&log).unwrap())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while !socket.exists() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "socket did not start"
        );
        thread::sleep(Duration::from_millis(10));
    }
    let pid = Pid::from_raw(child.0.id() as i32);
    let wait_log = |needle| loop {
        let text = fs::read_to_string(&log).unwrap();
        if text.contains(needle) {
            break text;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "missing {needle}: {text}"
        );
        thread::sleep(Duration::from_millis(10));
    };

    fs::write(&path, "[response]\npoll_ms = 10\nfall_tau_s = -1.0\n").unwrap();
    kill(pid, Signal::SIGHUP).unwrap();
    let errors = wait_log("keeping the previous configuration");
    assert!(errors.contains("response.poll_ms"));
    assert!(errors.contains("response.fall_tau_s"));
    fs::write(&path, "[response]\npoll_ms = 23\n").unwrap();
    kill(pid, Signal::SIGHUP).unwrap();
    wait_log("configuration reloaded after error");
}
