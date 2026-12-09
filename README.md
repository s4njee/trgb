<div align="center">

<img src="docs/assets/logo.png" alt="trgb logo" width="128" height="128">

# trgb

**Turn your motherboard's RGB into a live CPU thermal gauge.**

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
[![Rust](https://img.shields.io/badge/rust-1.98-orange?logo=rust&logoColor=white)](rust-toolchain.toml)
[![Edition](https://img.shields.io/badge/edition-2024-orange)](Cargo.toml)
[![Platform](https://img.shields.io/badge/platform-Linux%20%7C%20macOS-informational?logo=linux&logoColor=white)](#install)
[![GUI](https://img.shields.io/badge/GUI-GPUI-7c3aed)](https://www.gpui.rs)
[![Hardware](https://img.shields.io/badge/hardware-MSI%20Mystic%20Light-e11d48)](#supported-hardware)
[![CPU](https://img.shields.io/badge/CPU-AMD%20Ryzen-ed1c24?logo=amd&logoColor=white)](#how-the-colour-tracks-the-cpu)
[![Root](https://img.shields.io/badge/root-not%20required-success)](packaging/README.md)

[How it works](#how-the-colour-tracks-the-cpu) ·
[Tech stack](#tech-stack) ·
[Install](#install) ·
[Configuration](#configuration) ·
[Socket API](#local-socket-api) ·
[Add a board](#adding-a-board)

</div>

---

`trgb` reads your AMD CPU's control temperature (Tctl) ten times a second and paints
your MSI Mystic Light headers along a **green → yellow → red** gradient, so a glance at
the case tells you how close the chip is to its thermal limit. A small Rust daemon,
`trgbd`, owns the sensor and the USB controller; the `trgb` desktop app lets you shape
the temperature curve live without ever stopping the gauge.

- 🌡️ **Thermal gauge, not a light show** – colour is a function of how hard the CPU is pushing against its thermal budget.
- 🎛️ **Editable curve** – Quiet / Balanced / Aggressive presets, draggable knobs, undo/redo, live preview.
- ⚡ **Load-aware (optional)** – CPU utilization can "warm" the colour before the temperature catches up.
- 🟣 **Limit indicator** – optional ease to purple at 95 °C, and an opt-in flashing-red overheat alarm.
- 🛡️ **Safe by design** – volatile writes only, never touches flash, restores the original controller report on exit.
- 🐧🍎 **Linux and macOS** (AMD Hackintosh) from one shared core.

## How the colour tracks the CPU

Modern Ryzen CPUs don't idle at a fixed clock: Precision Boost keeps raising clocks until
the chip hits one of its limits – package power (PPT, derived from the TDP rating),
current (TDC/EDC), or temperature. On Ryzen 7000 the thermal limit (Tjmax) is **95 °C**
and the CPU is *designed* to run up to it under sustained load. That makes Tctl the most
honest single signal of "how much of its thermal/power budget is the CPU using right
now": as power draw climbs toward the TDP envelope, Tctl climbs toward Tjmax.

`trgb` maps that budget onto colour with a small, fully deterministic pipeline that runs
on every poll (100 ms by default):

```mermaid
flowchart LR
    A[k10temp Tctl<br/>or AppleSMC TC0E] --> B[Asymmetric EMA<br/>rise 0.25 s / fall 1 s]
    B --> C[Piecewise-linear curve<br/>°C → heat 0…1]
    U[CPU usage %] -.optional boost.-> D
    C --> D[heat → hue<br/>120° green → 0° red]
    D --> E[Purple ease<br/>94 → 95 °C]
    E --> F{Alarm?}
    F -- yes --> G[Flashing red]
    F -- no --> H[Static colour]
    G & H --> I[Write HID report<br/>only on change]
```

1. **Sample.** On Linux, Tctl comes from the `k10temp` hwmon driver; on macOS it comes from
   the AppleSMC-compatible service (`TC0E`/`TC0P`) exposed by VirtualSMC/SMCAMDProcessor.
2. **Smooth.** An exponential moving average with *separate* rise and fall time constants
   (`rise_tau_s = 0.25`, `fall_tau_s = 1.0`). Heating shows up almost immediately; cooling
   fades gently, so short boost spikes don't strobe the LEDs. The filter is time-based
   (`α = 1 − e^(−Δt/τ)`), so it behaves the same at any poll rate.
3. **Curve.** The smoothed temperature is linearly interpolated through your curve points
   into a *heat* value from 0 to 1. The Balanced preset is `70 °C → 0`, `79 °C → 0.5`,
   `88 °C → 1`: idle and light work stay green, heavy sustained load passes through
   yellow, and red means you're within a few degrees of the thermal limit.
4. **Load boost (optional).** With `cpu_usage_boost_pct > 0`, aggregate CPU utilization
   adds `usage × boost` to the heat. Utilization reacts in milliseconds while the die and
   cooler take seconds to warm, so this shows *where the temperature is heading*. At 50 %
   boost and 100 % load, a 70 °C CPU already shows yellow. The result is clamped at red.
5. **Hue.** Heat maps linearly onto hue from 120° (green) to 0° (red) at full saturation,
   giving the exact golden colours `#00FF00 → #FFFF00 → #FF0000`.
6. **At the limit.** If enabled, the colour eases (smoothstep) from red to purple
   `#1000FC` between 94 °C and 95 °C – i.e. "the CPU is now thermally throttling by
   design". The blend is rate-limited so a full transition takes at least 800 ms.
7. **Alarm.** An opt-in flashing-red alarm fires after the temperature holds at or above
   a threshold (95 °C for 10 s by default) and clears only below a lower one (92 °C),
   so it can't flap. It overrides everything, including the editor preview.
8. **Write.** A HID feature report is written to the controller only when the colour,
   effect or set of enabled headers actually changes, keeping USB traffic near zero at
   steady state.

The editor's on-screen swatch and the LEDs use the **same** `trgb-core` function, so
what you preview is exactly what the hardware shows.

## Tech stack

| Layer | Technology |
|---|---|
| Language | **Rust 1.98**, edition 2024, Cargo workspace |
| Shared core (`trgb-core`) | Curve, EMA filter, colour mapping, alarm, TOML config, and the Mystic Light 185-byte report encoder. Pure, unit-tested logic with checked-in hardware captures as fixtures. |
| Daemon (`trgbd`) | Single-threaded `poll(2)` loop via `nix`; hidraw ioctls on Linux, IOKit on macOS; JSON-lines over a Unix socket (`serde_json`); SIGHUP reload; offline trace replay. |
| Desktop app (`trgb`) | [GPUI](https://www.gpui.rs) (the GPU-accelerated UI framework behind the Zed editor) with Wayland/X11 backends, plus the [`mkit`](https://github.com/s4njee/mkit) component kit; async socket client on `async-net`. |
| Sensors | `k10temp` hwmon (Linux) · AppleSMC `TC0E`/`TC0P` (macOS) · `/proc/stat` or Mach host stats for CPU usage |
| Packaging | `make install` to `~/.local`, systemd **user** unit, udev rule, `.desktop` entry; LaunchAgent + `.app` bundle on macOS |

Design decisions are recorded as ADRs in [`docs/adr/`](docs/adr), and the hardware
verification record lives in [`plan.md`](plan.md) and [`docs/verification/`](docs/verification).

```
crates/
├── trgb-core/   shared logic: curve, filter, colour, alarm, config, protocol, device encoders
├── trgbd/       the daemon: sensor + HID controller + local socket
└── trgb-app/    the GPUI curve editor and live inspector
packaging/       systemd unit, udev rule, desktop entry, icons, macOS installer
prototype/       original C prototype, kept for replay comparisons
```

## Supported hardware

MSI Mystic Light controllers using the 185-byte feature report `0x52`:

| Motherboard | USB ID | Outputs |
|---|---|---|
| PRO B650-VC WIFI (MS-7D78) | `1462:7d78` | JRAINBOW1/2, JRGB1/2, on-board LEDs |
| PRO X670-P WIFI (MS-7D67) | `1462:7d67` | JARGB_V2_1/2 (shown as JRAINBOW1/2), JRGB1 |

`trgb` changes volatile settings only and restores the original report on a clean
shutdown. Unknown controllers are refused, never guessed at. Run one controller writer
at a time – **close OpenRGB before starting `trgbd`**.

## Install

### Linux

Requires Rust 1.98 (via rustup), a C toolchain, and GPUI's system libraries
(xkbcommon, fontconfig, a working GPU driver on Wayland or X11).

```sh
make check
make install
systemctl --user enable --now trgbd.service
trgb
```

Binaries go to `~/.local/bin`, the unit to `~/.config/systemd/user`, and the desktop entry
and icons to `~/.local/share`. The daemon does **not** need root: if you don't already
have OpenRGB's udev rule, install the bundled device-specific rule described in
[packaging/README.md](packaging/README.md). `make uninstall` removes everything except
your configuration.

### macOS (AMD Hackintosh)

Requires the Rust toolchain, the Xcode SDK, and an existing VirtualSMC/SMCAMDProcessor
setup that exposes `TC0E` or `TC0P`. The installer never touches kexts or OpenCore.

```sh
cargo run --release --locked -p trgbd -- --probe   # read-only sanity check
sh packaging/install-macos.sh                      # add --daemon-only to skip the app
```

This installs `trgb.app` into `~/Applications` and a per-user LaunchAgent
(`io.trgb.trgbd`) that logs to `~/Library/Logs/trgb/trgbd.log`.

### From source

```sh
cargo run --release -p trgbd -- -v   # terminal 1: the daemon
cargo run -p trgb-app                # terminal 2: the editor
```

| Flag | Purpose |
|---|---|
| `trgbd -n` | Read Tctl without writing to HID (dry run) |
| `trgbd -n --replay FILE` | Replay a recorded trace offline, no socket or controller |
| `trgbd -c PATH` | Use a specific config file |
| `TRGB_THEME=system\|light trgb` | Follow the desktop theme or force light mode (default dark) |

## Using the editor

- Pick **Quiet**, **Balanced** or **Aggressive**, then drag the knobs or edit the points
  table. Points must be at least 1 °C apart.
- Arrow keys nudge by 0.5 °C / 1° hue (Shift: 5 °C / 10°). Delete removes a point, Plus adds one.
- **Preview at** shows any temperature on-screen; **Preview on LEDs** (off by default)
  mirrors it to the hardware and expires 5 s after your last change.
- **Apply to daemon** (Ctrl+S) validates, saves atomically and hot-reloads the daemon.
  **Revert** reloads the saved file. Ctrl+Z / Ctrl+Shift+Z undo and redo.

## Configuration

`$XDG_CONFIG_HOME/trgb/config.toml` (or `~/.config/trgb/config.toml`). Missing keys use
these defaults:

```toml
version = 1

[curve]
preset = "balanced"
points = [[70.0, 0.0], [79.0, 0.5], [88.0, 1.0]]   # [Tctl °C, heat 0..1]

[response]
poll_ms = 100              # 20–1000
rise_tau_s = 0.25          # 0–5, 0 disables smoothing when heating
fall_tau_s = 1.0           # 0–10, 0 disables smoothing when cooling
cpu_usage_boost_pct = 0    # 0–100, 0 = temperature only
indigo_at_limit = false    # ease to purple between 94 and 95 °C

[alarm]
enabled = false
flash_at_c = 95.0
hold_s = 10.0
clear_below_c = 92.0

[headers]
jrainbow1 = true
jrainbow2 = true
jrgb1 = true
jrgb2 = true
onboard = true
```

An invalid reload is rejected and the daemon keeps running with its previous settings.
At least one output must stay enabled.

## Local socket API

`$XDG_RUNTIME_DIR/trgb.sock` is an owner-only Unix socket speaking one JSON object per
line (up to four clients).

| Request | Response |
|---|---|
| `{"cmd":"subscribe"}` | One `history` message (recent 1 Hz samples), then `status` at 4 Hz |
| `{"cmd":"config"}` | Active configuration, file path and revision |
| `{"cmd":"reload"}` | `{"ok":true}` or `{"ok":false,"error":"…"}` (SIGHUP also reloads) |
| `{"cmd":"preview","tctl":81.5}` | Temporarily show the curve colour for 81.5 °C |
| `{"cmd":"preview","tctl":null}` | Clear the preview |

`status` carries Tctl, smoothed Tctl, RGB hex, effect, writes per second, controller
name, config validity/revision and `cpu_usage_pct`. Unavailable values are JSON `null`.
Full wire shapes are in [plan.md](plan.md).

## Adding a board

A report of the same length does not imply the same zone layout, so `trgb` refuses to
write to unknown controllers. To add one:

1. Identify the USB vendor/product and dump the HID feature reports **read-only**
   (see [`scripts/dump_report.py`](scripts/dump_report.py)).
2. Map the effect and RGB bytes for each zone and note what must stay untouched –
   especially any save-to-flash flag.
3. Add the product and layout to [`crates/trgb-core/src/mystic185.rs`](crates/trgb-core/src/mystic185.rs)
   (or a new encoder), check in the captured report, and test that only the intended
   bytes change.
4. Verify each zone and clean-exit restoration on real hardware before advertising support.

## Acknowledgements

The desktop app bundles the IBM Plex Sans and Mono typefaces under the SIL Open Font
License; see [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md). Thanks to the
[OpenRGB](https://openrgb.org) project, whose udev rule `trgb` can reuse for unprivileged
controller access.

## License

Released under the [MIT License](LICENSE).
