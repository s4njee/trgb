#!/usr/bin/env python3
"""Record and replay Tctl traces, or measure a running verbose trgbd user service."""

import argparse
import contextlib
import json
import os
from pathlib import Path
import signal
import subprocess
import tempfile
import time


def tctl_path():
    for entry in Path("/sys/class/hwmon").glob("hwmon*"):
        try:
            if (entry / "name").read_text().strip() == "k10temp":
                return entry / "temp1_input"
        except FileNotFoundError:
            continue
    raise RuntimeError("k10temp Tctl sensor not found")


@contextlib.contextmanager
def cpu_load(workers):
    with contextlib.ExitStack() as stack:
        for _ in range(workers):
            worker = stack.enter_context(subprocess.Popen(
                ["nice", "-n", "15", "yes"], stdout=subprocess.DEVNULL,
            ))
            stack.callback(worker.terminate)
        yield


def record(args):
    interval = args.poll_ms / 1000
    count = round(args.seconds / interval)
    if count < 2:
        raise ValueError("trace needs at least two samples")
    if args.workers and not 0 < args.load_start < args.load_stop < args.seconds:
        raise ValueError("load step must start and stop inside the trace")
    values = []
    with tctl_path().open("rb", buffering=0) as sensor, args.output.open("x") as out:
        with contextlib.ExitStack() as load:
            origin = time.monotonic()
            for i in range(count):
                expected = origin + i * interval
                if (delay := expected - time.monotonic()) > 0:
                    time.sleep(delay)
                if args.workers and i == round(args.load_start / interval):
                    load.enter_context(cpu_load(args.workers))
                if args.workers and i == round(args.load_stop / interval):
                    load.close()
                millis = round(1000 * (time.monotonic() - origin))
                millis = max(millis, values[-1][0] + 1) if values else 0
                value = int(os.pread(sensor.fileno(), 32, 0))
                values.append((millis, value))
                out.write(f"{millis} {value}\n")
    temperatures = [value / 1000 for _, value in values]
    print(f"{count} samples over {values[-1][0] / 1000:.2f} s; Tctl {min(temperatures):.3f}–{max(temperatures):.3f} °C")


def compare(args):
    with tempfile.TemporaryDirectory(prefix="trgb-replay-") as directory:
        # Match the prototype's legacy flash setting, independent of both the
        # workstation config and the Rust daemon's solid-red default.
        parity_config = Path(directory, "parity.toml")
        parity_config.write_text("[alarm]\nenabled = true\n")
        original = subprocess.check_output(
            [args.prototype, "-n", "--replay", args.trace], text=True,
        ).splitlines()
        replacement = subprocess.check_output(
            [args.daemon, "-n", "-c", parity_config, "--replay", args.trace], text=True,
        ).splitlines()
    if len(original) != len(replacement) or not original:
        raise RuntimeError("different sample counts or empty trace")
    maximum = [0] * 3
    for i, (a, b) in enumerate(zip(original, replacement, strict=True), start=1):
        c, rust = a.split(), b.split()
        if c[:2] != rust[:2] or c[-2] != rust[-2]:
            raise RuntimeError(f"sample {i} trace/effect mismatch: {a!r} vs {b!r}")
        for channel, (old, new) in enumerate(zip(bytes.fromhex(c[-1][1:]), bytes.fromhex(rust[-1][1:]), strict=True)):
            delta = abs(old - new)
            if delta > 1:
                raise RuntimeError(f"sample {i} differs by {delta} on channel {channel}: {a!r} vs {b!r}")
            maximum[channel] = max(maximum[channel], delta)
    print(f"{len(original)} samples, effects match, largest channel differences (R/G/B): {maximum}")


def proc_stats(pid):
    base = Path("/proc", str(pid))
    fields = (base / "stat").read_text().rsplit(") ", 1)[1].split()
    rss = next(int(line.split()[1]) for line in (base / "smaps_rollup").read_text().splitlines() if line.startswith("Rss:"))
    return dict(ticks=int(fields[11]) + int(fields[12]), threads=int(fields[17]),
                starttime=int(fields[19]), rss_kib=rss)


def writes(unit, pid, start, finish):
    result = subprocess.check_output([
        "journalctl", "--user-unit", unit, "--boot", "--output=json", "--no-pager",
        "--quiet", f"_PID={pid}",
    ], text=True)
    count = 0
    repeats = 0
    previous = None
    for line in result.splitlines():
        entry = json.loads(line)
        when = int(entry["__MONOTONIC_TIMESTAMP"]) / 1_000_000
        message = entry.get("MESSAGE", "")
        if start <= when <= finish and message.startswith("trgbd: Tctl "):
            desired = message.rsplit(" -> ", 1)[1]
            repeats += desired == previous
            previous = desired
            count += 1
    return count, repeats


def measure(args):
    pid = int(subprocess.check_output(
        ["systemctl", "--user", "show", args.unit, "--property=MainPID", "--value"], text=True,
    ))
    if pid <= 0:
        raise RuntimeError(f"{args.unit} is not running")
    cmd = Path("/proc", str(pid), "cmdline").read_bytes().rstrip(b"\0").split(b"\0")
    if b"-v" not in cmd and b"--verbose" not in cmd:
        raise RuntimeError("measurement needs -v to count actual HID writes")
    if b"-n" in cmd or b"--dry-run" in cmd or b"--replay" in cmd:
        raise RuntimeError("measurement needs live HID output")
    with cpu_load(args.workers):
        with tctl_path().open("rb", buffering=0) as sensor:
            start = time.monotonic()
            initial = proc_stats(pid)
            latest = initial
            rss = initial["rss_kib"]
            threads = initial["threads"]
            tctl_min = tctl_max = int(os.pread(sensor.fileno(), 32, 0))
            print(f"Measuring {args.phase}: PID {pid}, {args.seconds:.0f} s, {args.workers} load workers", flush=True)
            while (remaining := start + args.seconds - time.monotonic()) > 0:
                time.sleep(min(remaining, 1))
                latest = proc_stats(pid)
                if latest["starttime"] != initial["starttime"]:
                    raise RuntimeError("daemon restarted during measurement")
                rss = max(rss, latest["rss_kib"])
                threads = max(threads, latest["threads"])
                temp = int(os.pread(sensor.fileno(), 32, 0))
                tctl_min, tctl_max = min(tctl_min, temp), max(tctl_max, temp)
            finish = time.monotonic()
    elapsed = finish - start
    count, repeats = writes(args.unit, pid, start, finish)
    cpu = (latest["ticks"] - initial["ticks"]) / os.sysconf("SC_CLK_TCK") / elapsed * 100
    result = dict(phase=args.phase, elapsed_s=round(elapsed, 3), load_workers=args.workers,
                  cpu_percent_one_core=round(cpu, 4), rss_peak_kib=rss, threads_peak=threads,
                  hid_writes=count, writes_per_s=round(count / elapsed, 4),
                  consecutive_duplicate_writes=repeats,
                  tctl_min_c=tctl_min / 1000, tctl_max_c=tctl_max / 1000,
                  budget_pass=(cpu < 0.1 and rss * 1024 < 3_000_000 and threads == 1 and repeats == 0))
    encoded = json.dumps(result, indent=2)
    if args.output:
        with args.output.open("x") as out:
            out.write(encoded + "\n")
    print(encoded)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(required=True)
    trace = commands.add_parser("record", help="record k10temp with an optional bounded CPU load step")
    trace.add_argument("output", type=Path)
    trace.add_argument("--seconds", type=float, default=120)
    trace.add_argument("--poll-ms", type=int, default=100)
    trace.add_argument("--workers", type=int, default=4)
    trace.add_argument("--load-start", type=float, default=20)
    trace.add_argument("--load-stop", type=float, default=80)
    trace.set_defaults(run=record)
    parity = commands.add_parser("compare", help="replay the trace through both implementations")
    parity.add_argument("trace", type=Path)
    parity.add_argument("--prototype", type=Path, default=Path("prototype/trgb"))
    parity.add_argument("--daemon", type=Path, default=Path("target/release/trgbd"))
    parity.set_defaults(run=compare)
    budget = commands.add_parser("measure", help="sample CPU ticks, RSS, thread count and the write log")
    budget.add_argument("phase", choices=["idle", "load"])
    budget.add_argument("--unit", default="trgb-live.service")
    budget.add_argument("--seconds", type=float, default=600)
    budget.add_argument("--workers", type=int)
    budget.add_argument("--output", type=Path)
    budget.set_defaults(run=measure)
    args = parser.parse_args()
    if getattr(args, "workers", None) is None and args.run == measure:
        args.workers = 0 if args.phase == "idle" else 4
    if getattr(args, "seconds", 1) <= 0 or getattr(args, "workers", 0) < 0 or getattr(args, "poll_ms", 100) < 20:
        parser.error("duration and poll interval must be positive (poll ≥ 20 ms), workers cannot be negative")
    args.run(args)


if __name__ == "__main__":
    def shutdown(signum, _frame):
        raise SystemExit(128 + signum)

    signal.signal(signal.SIGTERM, shutdown)
    main()
