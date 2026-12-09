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
    #[cfg(target_os = "linux")]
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

use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;

use trgb_core::protocol::{Event, Message};

fn start_socket(dir: &Path, config: &Path) -> Running {
    let running = Running(
        Command::new(env!("CARGO_BIN_EXE_trgbd"))
            .env("XDG_RUNTIME_DIR", dir)
            .args(["-n", "-c"])
            .arg(config)
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    let start = Instant::now();
    while !dir.join("trgb.sock").exists() {
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "socket did not start"
        );
        thread::sleep(Duration::from_millis(10));
    }
    running
}

fn socket_peer(dir: &Path) -> UnixStream {
    let stream = UnixStream::connect(dir.join("trgb.sock")).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    stream
}

fn send(mut stream: &UnixStream, request: &str) {
    writeln!(stream, "{request}").unwrap();
}

fn receive(reader: &mut BufReader<&UnixStream>) -> Message {
    let mut line = String::new();
    assert!(
        reader.read_line(&mut line).unwrap() > 0,
        "connection closed"
    );
    serde_json::from_str(&line).unwrap()
}

#[test]
fn socket_sends_backfill_and_four_hertz_status_independent_of_polling() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    fs::write(&config, "[response]\npoll_ms = 1000\n").unwrap();
    let _running = start_socket(dir.path(), &config);
    let stream = socket_peer(dir.path());
    let mut reader = BufReader::new(&stream);
    send(&stream, r#"{"cmd":"subscribe"}"#);
    assert!(matches!(
        receive(&mut reader),
        Message::Event(Event::History { .. })
    ));
    assert!(matches!(
        receive(&mut reader),
        Message::Event(Event::Status(_))
    ));
    let then = Instant::now();
    assert!(matches!(
        receive(&mut reader),
        Message::Event(Event::Status(_))
    ));
    assert!(matches!(
        receive(&mut reader),
        Message::Event(Event::Status(_))
    ));
    assert!((Duration::from_millis(400)..Duration::from_millis(900)).contains(&then.elapsed()));
}

#[test]
fn reload_replies_with_errors_and_exposes_the_active_config() {
    let dir = tempfile::tempdir().unwrap();
    let config = dir.path().join("config.toml");
    let _running = start_socket(dir.path(), &config);
    let stream = socket_peer(dir.path());
    let mut reader = BufReader::new(&stream);

    fs::write(&config, "[response]\npoll_ms = 0\nrise_tau_s = -1.0\n").unwrap();
    send(&stream, r#"{"cmd":"reload"}"#);
    let Message::Reply(reply) = receive(&mut reader) else {
        panic!("expected reload reply")
    };
    assert!(!reply.ok);
    let error = reply.error.unwrap();
    assert!(error.contains("response.poll_ms") && error.contains("response.rise_tau_s"));

    send(&stream, r#"{"cmd":"config"}"#);
    assert!(
        matches!(receive(&mut reader), Message::Event(Event::Config { config, revision: 0, .. }) if config.response.poll_ms == 100)
    );
    fs::write(&config, "[response]\npoll_ms = 42\n").unwrap();
    send(&stream, r#"{"cmd":"reload"}"#);
    assert!(matches!(receive(&mut reader), Message::Reply(reply) if reply.ok));
    send(&stream, r#"{"cmd":"config"}"#);
    assert!(
        matches!(receive(&mut reader), Message::Event(Event::Config { config, revision: 1, .. }) if config.response.poll_ms == 42)
    );

    for (tctl, expected) in [("29", false), ("79", true), ("null", true)] {
        send(&stream, &format!(r#"{{"cmd":"preview","tctl":{tctl}}}"#));
        assert!(matches!(receive(&mut reader), Message::Reply(reply) if reply.ok == expected));
    }
}

#[test]
fn rejects_a_fifth_client_and_accepts_one_after_disconnect() {
    let dir = tempfile::tempdir().unwrap();
    let _running = start_socket(dir.path(), &dir.path().join("config.toml"));
    let mut clients = Vec::new();
    for _ in 0..4 {
        let peer = socket_peer(dir.path());
        send(&peer, r#"{"cmd":"config"}"#);
        assert!(matches!(
            receive(&mut BufReader::new(&peer)),
            Message::Event(Event::Config { .. })
        ));
        clients.push(peer);
    }
    let fifth = socket_peer(dir.path());
    let mut sink = String::new();
    match BufReader::new(&fifth).read_line(&mut sink) {
        Ok(0) => {}
        Err(error) if error.kind() == std::io::ErrorKind::ConnectionReset => {}
        result => panic!("fifth connection was not dropped: {result:?}"),
    }
    let gone = clients.pop().unwrap();
    gone.shutdown(std::net::Shutdown::Write).unwrap();
    assert_eq!(BufReader::new(&gone).read_line(&mut sink).unwrap(), 0);
    let replacement = socket_peer(dir.path());
    send(&replacement, r#"{"cmd":"config"}"#);
    assert!(matches!(
        receive(&mut BufReader::new(&replacement)),
        Message::Event(Event::Config { .. })
    ));
}
