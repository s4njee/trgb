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
