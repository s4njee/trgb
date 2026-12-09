# trgb — Plan

Turn the motherboard's RGB headers into a CPU temperature gauge, and give it a desktop GUI for shaping the temperature → colour curve.

- **Hardware:** MSI PRO B650-VC WIFI (MS-7D78), MSI Mystic Light USB controller `1462:7d78` (185-byte HID feature report `0x52`), AMD Ryzen 9 7950X (`k10temp`, Tctl, Tjmax 95 °C).
- **Stack:** Rust (edition 2024), GPUI (`gpui-pre`) + mkit, styled with the **Blackbird** design system. Same pins as `~/Projects/blackbird`.
- **Design reference:** [trgb – temperature curve editor mockup](https://claude.ai/artifact/L9dME1qtmHgsZyP3gcJRfe#artboard-Main) (one artboard, 1240×780, interactive: press Play). All sample data and geometry are in its `renderVals()`.
- **Design system:** [Blackbird](https://claude.ai/artifact/KVZcXekdSuWTvBH4DeMWnq): README, `tokens.json`, component docs. `~/Projects/blackbird/design/tokens.json` and `crates/blackbird-app/src/theme.rs` show how the tokens are turned into a GPUI palette.

---

## 0. How to work on this plan

1. Read §1–§5 once. Take the lowest-numbered story whose `Depends` are done.
2. Claim it by appending `— in progress` to its heading. One story per branch: `story/T2.3-socket`.
3. Meet every acceptance criterion. If one can't be met, tick it with an *italic note* saying what was done instead and why.
4. Decisions that later stories rely on go in `docs/adr/NNNN-title.md` (Status, Date, Context, Decision, Consequences). §4.4 lists the first ones.
5. When a story lands: tick its boxes, record measured numbers (CPU, RSS, latency) in an italic note, and update the milestone table (§6).

**Markers:** `[ ]` to do · `[x]` done · `[-]` dropped (with an italic reason).

### 0.1 Commands

| What | Command |
|---|---|
| Checks | `cargo fmt --all --check && cargo clippy --workspace --all-targets --locked && cargo test --workspace --locked` |
| Run the GUI | `cargo run -p trgb-app` |
| Run the daemon in the foreground | `cargo run --release -p trgbd -- -v` |
| Daemon dry run (no HID writes) | `cargo run --release -p trgbd -- -n` |
| Install (user) | `make install` → `~/.local/bin/{trgbd,trgb}`, `~/.config/systemd/user/trgbd.service`, `~/.local/share/applications/trgb.desktop` |
| Start / stop daemon | `systemctl --user enable --now trgbd` / `systemctl --user stop trgbd` |
| Regenerate theme tokens | `python3 scripts/gen_tokens.py` (T3.2) |
| Read the controller's report | `python3 -I scripts/dump_report.py` (T1.5) |

---

## 1. Scope

### In scope (v1)
- A Rust daemon, `trgbd`, that replaces the C prototype: reads Tctl, applies the curve, smoothing and overheat alarm, and writes colours to the Mystic Light controller.
- A GPUI app, `trgb`, that edits the curve and settings, shows live state, and applies changes to the running daemon.
- One TOML config file shared by both.
- A systemd user unit and desktop entry.

### Out of scope (v1)
- Boards without a verified layout in `trgb-core`. The MS-7D78 and MS-7D67 are supported via their board-specific 185-byte layouts.
- Per-LED effects on ARGB strips (Direct mode). v1 sets one colour per zone.
- Other sensors (GPU, coolant). The config leaves room for a `sensor` key; v1 always uses k10temp Tctl.
- A tray icon. Possible follow-up; Blackbird's `tray.rs` (ksni) shows how.
- Running alongside OpenRGB. Both would write to the same controller; the daemon says so in its log if OpenRGB is running.

---

## 2. Current state (2026-12-06)

- T0.1 initialized git and the Rust workspace. The original C source, Makefile and service now live under `prototype/`.
- Verified on this machine:
  - Tctl from `/sys/class/hwmon/hwmon*/temp1_input` (`name` = `k10temp`), found by name since the hwmon index can change.
  - Controller found by `HID_ID=0003:00001462:00007D78` under `/sys/class/hidraw/*/device/uevent`. Access works without root through OpenRGB's udev rule (`/usr/lib/udev/rules.d/60-openrgb.rules`, uaccess ACL).
  - 185-byte report layout: report id `0x52` at byte 0; zones at offsets `1` JRGB1, `11` JPIPE1, `21` JPIPE2, `31` JRAINBOW1 (11 bytes), `42` JRAINBOW2 (11), `53` JCORSAIR (11), `64` JCORSAIR outer, `74–164` on-board LEDs 0–9 (10 bytes each), `174` JRGB2, `184` save-to-flash flag. Zone bytes: effect, R, G, B, speed/brightness, R2, G2, B2, colour flags, padding.
  - The **save flag (byte 184) stays 0**, so frequent updates never write to the controller's flash.
  - `HIDIOCSFEATURE` with 185 bytes takes about **5 ms**.
  - Live test: an all-core load took the colour from green to red-orange within about 1 s, then it eased back to green. About 4 writes/s while the temperature moved; none while steady. On exit the original report was restored.
- **Not yet measured:** the daemon's CPU and RSS over time (that run was interrupted). Done in T2.6.
- **Not yet checked by eye:** whether each write makes the LEDs flicker. Done in T2.6.
- **MS-7D67 deployment (2026-12-08):** verified static green and red on JRGB1 and both ARGB headers by controller read-back, then verified that stopping the daemon restored the original report. The MS-7D67 layout leaves the other slots untouched.

---

## 3. Design summary

### 3.1 Colour model

- **Heat** is 0.0 (green) to 1.0 (red). LED hue = `120° × (1 − heat)`, full saturation and value. RGB: hue ≤ 60 → `(255, 255·hue/60, 0)`, else `(255·(120−hue)/60, 255, 0)`. Blue is always 0.
- The **curve** is 2 to 8 points `(tctl_c, heat)`, sorted by temperature at least 1 °C apart, linearly interpolated. Below the first point the heat equals the first point's; above the last, the last point's.
- **Presets** (heat 0 / 0.5 / 1):

  | Preset | Points (°C) |
  |---|---|
  | Quiet | 75 / 85 / 92 |
  | Balanced (default) | 70 / 79 / 88 |
  | Aggressive | 60 / 72 / 82 |
  | Custom | any edit to a preset's points |

- **Smoothing:** an asymmetric exponential moving average on Tctl. Rise τ 0.25 s, fall τ 1.0 s, `α = 1 − e^(−dt/τ)`.
- **Near-limit purple (optional):** ease from the ordinary colour at smoothed 94 °C to `#1000FC` at 95 °C. Limit the rate of change in both directions to a full blend over 800 ms.
- **CPU load boost (optional):** add `usage / 100 × cpu_usage_boost_pct / 100` to the temperature-derived heat and clamp the result to 1. Usage is the aggregate Linux CPU utilization measured across `/proc/stat` snapshots at least 500 ms apart. Zero boost (default) disables sampling, and unavailable usage falls back to temperature alone. The temperature-only curve, manual preview, and live temperature alarm keep their existing behaviour.
- **Overheat alarm (optional, off by default):** smoothed ≥ `flash_at_c` (95) for `hold_s` (10) → hardware *Flashing* effect in red until smoothed < `clear_below_c` (92). With the alarm off, the Balanced curve displays solid red from 88 °C onward.
- **Writes:** only when the desired report changes (RGB, effect, or selected headers) or when a controller reconnects.

### 3.2 Screens (from the mockup)

One window, default 1240×780, minimum 960×640.

| Region | Size | Contents | Components |
|---|---|---|---|
| Toolbar | 52 px tall, `bg-toolbar`, bottom `border-default` | Mark (12 px square, 2 px `accent` stroke, radius 2) + `trgb` (13 px/600, +0.04em) · daemon status dot + "MSI Mystic Light · hidraw3" · preset segmented control (native, centred) · **Revert** · **Apply to daemon** (the view's only primary button) | mkit `segmented-control`, `button` |
| Curve editor | fills the rest, padding 16/20 | Title "Temperature curve" (14/600) + one-line hint · "Preview at" slider (30–100, step 0.5) · plot 860×300 · points table | custom `TempCurve` element (§4.4, ADR-0002), mkit `slider`, `button` |
| Plot | 860×300, `bg-panel`, 1 px `border-default`, radius 4 | Plot area x 44–844 (30–100 °C), y 20–260 (heat 0 → 1); grid every 10 °C and at heat 0/0.5/1 (`chart-grid`); y-axis hue bar (6 px, green → yellow → red); flash zone ≥ 95 °C (`status-error-tint` fill, dashed `status-error` line, label "Flash ≥ 95 °C"); dotted line at 92 °C ("clear < 92"); curve 2 px `text-secondary`; 14 px knobs filled with their own colour, 2 px `text-primary` ring; preview marker (1 px `accent` line, 6 px dot in the live colour, amber chip with the temperature); x labels 30°–100°; 8 px output strip under the axis showing the exact LED colour per °C | |
| Points table | 860 wide | 28 px header (`bg-chrome`, 11 px/500 uppercase +0.05em): POINT · TCTL · HUE · LED COLOUR · HEX · remove; 26 px zebra rows; footer "Add point" + "Up to 8 points…" | rows are markup; mkit `button` |
| Inspector | 340 px, `bg-row-alt`, left `border-default`, padding 16, gap 12, scrolls | Live card (56 px swatch with glow, "LIVE · TCTL" caption, 22 px value, "Smoothed … · #hex") · "LAST 60 S" sparkline · **Response** panel (Poll interval ms, Rise smoothing s, Fall smoothing s) · **Overheat alarm** panel (switch "Flash red at the limit", Flash at °C, Held for s, Stop below °C) · **Headers** panel (checkboxes JRAINBOW1, JRAINBOW2, JRGB1, JRGB2, On-board LEDs) | mkit `scrubbable-number-field`, `switch`, `checkbox`; panels and sparkline as Blackbird markup |
| Status bar | 26 px, `bg-chrome`, top `border-default`, 11 px | Daemon state dot + text · writes/s · config path (mono) · right: "Saved · matches daemon" / "Unsaved changes" | |

**Type:** IBM Plex Sans (embedded) for everything, IBM Plex Mono for hex values and paths. `font-variant-numeric: tabular-nums` equivalent: Plex Sans digits are tabular by default. Right-align numbers in the table.

**Colour note:** the Blackbird design system's accent is amber `#f59e0b` (the mockup uses it). Blackbird's *desktop app* palette (`console_tokens.rs`) uses an indigo selection colour instead. trgb follows the design system: amber accent, `accent-ink` for amber text.

### 3.3 Behaviour

- **Dragging a knob** moves it in 0.5 °C and 1° hue steps, clamped between its neighbours (±1 °C) and to 30–100 °C. It sets the preset to Custom.
- **Keyboard:** Tab focuses knobs in order. Arrows nudge (←/→ 0.5 °C, ↑/↓ 1° hue; with Shift 5 °C / 10°). Delete removes the point (not below 2). `+` adds a point.
- **Add point** splits the widest gap at its midpoint. Disabled at 8 points or if no gap can fit another point with 1 °C on either side.
- **Preview slider:** moves the marker and the live card's swatch on screen only. The LEDs follow only if "Preview on LEDs" is on (T5.5, off by default).
- **Revert** goes back to the config the daemon is running. **Apply to daemon** validates, writes the config and tells the daemon to reload. Both are disabled while nothing has changed.
- **Live data** (live card, sparkline, writes/s, daemon dot) comes from the daemon's socket (§4.3). Without a daemon: dot grey "Daemon not running", live card shows "—", a **Start daemon** button in the status bar runs `systemctl --user start trgbd`.

---

## 4. Architecture

### 4.1 Repository layout

```
trgb/
  Cargo.toml              workspace; pins copied from blackbird
  rust-toolchain.toml     1.98.0, rustfmt + clippy
  crates/
    trgb-core/            config, curve, colour, smoothing, alarm, report encoding, sensor
                          and device discovery. No GUI, no async. Shared by both binaries.
    trgbd/                the daemon (replaces trgb.c)
    trgb-app/             the GPUI app (binary name `trgb`)
  scripts/
    gen_tokens.py         Blackbird tokens.json → crates/trgb-app/src/theme/tokens.rs
    dump_report.py        prints the controller's current 185-byte report
  design/tokens.json      copy of the Blackbird design system's tokens.json (dark + light)
  packaging/              trgbd.service, trgb.desktop, icon
  docs/adr/
  prototype/trgb.c        the C prototype, kept for reference until T2.6 signs off parity
```

### 4.2 Processes

```
 k10temp (sysfs) ──► trgbd ──HIDIOCSFEATURE──► Mystic Light (hidraw)
                       ▲ │
     reload / preview  │ │ status (4 Hz, only while a client is subscribed)
                       │ ▼
                 $XDG_RUNTIME_DIR/trgb.sock
                       ▲ │
                       │ ▼
                     trgb (GUI) ──write──► ~/.config/trgb/config.toml ◄──read── trgbd
```

- **trgbd is the only writer to the controller.** The GUI never opens hidraw.
- The GUI can be closed at any time; the daemon carries on.
- The **resource budget** applies to trgbd: < 0.1 % of one core at a 100 ms poll, < 3 MB RSS, no threads besides main, no async runtime. The GUI has no budget beyond "idle when the window is hidden": it repaints only when status arrives or the user interacts.

### 4.3 Config and socket protocol

`~/.config/trgb/config.toml` (respects `XDG_CONFIG_HOME`), written atomically (temp file + rename):

```toml
version = 1

[curve]
preset = "balanced"                                   # quiet | balanced | aggressive | custom
points = [[70.0, 0.0], [79.0, 0.5], [88.0, 1.0]]      # [tctl °C, heat 0–1]

[response]
poll_ms = 100        # 20–1000
rise_tau_s = 0.25    # 0–5
fall_tau_s = 1.0     # 0–10
cpu_usage_boost_pct = 0  # 0–100, extra heat percentage at full CPU usage

[alarm]
enabled = false
flash_at_c = 95.0
hold_s = 10.0
clear_below_c = 92.0  # must be < flash_at_c

[headers]
jrainbow1 = true
jrainbow2 = true
jrgb1 = true
jrgb2 = true
onboard = true
```

A missing file or omitted setting uses the defaults above. An invalid file: the daemon logs why and keeps its previous config (or the defaults at startup); the GUI shows the error and opens the defaults. Saving from the GUI rewrites the TOML, so comments and manual formatting are not preserved.

**Socket** `$XDG_RUNTIME_DIR/trgb.sock`, mode 0600. Newline-delimited JSON, one object per line.

| Direction | Message | Meaning |
|---|---|---|
| → daemon | `{"cmd":"subscribe"}` | Start status messages. The daemon first sends `history` (the last 60 s of Tctl at 1 Hz), then `status` at 4 Hz until the client disconnects. |
| → daemon | `{"cmd":"reload"}` | Re-read the config. Reply `{"ok":true}` or `{"ok":false,"error":"…"}`. SIGHUP does the same. |
| → daemon | `{"cmd":"preview","tctl":81.5}` / `{"cmd":"preview","tctl":null}` | Display the curve colour at this temperature; `null` ends it. Expires 5 s after the last preview message. The actual overheat alarm always takes priority. |
| → daemon | `{"cmd":"config"}` | Return `{"t":"config","config":{…},"path":"…","revision":0}` with the active config and its file path. |
| ← daemon | `{"t":"status","tctl":74.2,"smooth":73.8,"rgb":"#B9FF00","effect":"static","writes_per_s":4.1,"device":"hidraw3","config_ok":true}` | Live state |
| ← daemon | `{"t":"history","tctl":[66.0, …]}` | Sparkline backfill |

Status adds `config_revision`, which the GUI can compare with the revision from `config`. Temperature, colour and effect can be `null` if the sensor is unavailable. Device can be `null` if the controller is unavailable or the daemon is in dry-run mode. Preview commands acknowledge with the same reply format as reload.

The listener is nonblocking and uses the same `poll()` as the tick timer. With no subscribers there is no status timer or message serialization. The daemon still takes a 1 Hz history sample for the next subscriber.

### 4.4 Decisions to record (ADRs)

| ADR | Decision |
|---|---|
| 0001 | Pin `gpui-pre =0.3.5`, `gpui-pre-platform =0.3.5` (wayland, x11, font-kit) and mkit at the rev blackbird uses (`7d4511a`), so the two apps upgrade together. |
| 0002 | The plot is a custom `TempCurve` element (GPUI `canvas` + `PathBuilder`, as in blackbird's `detail/general.rs`), not mkit's `CurveEditor`. mkit's editor is a normalised tone-curve editor: it forces endpoints at (0,0) and (1,1), draws a diagonal reference line, and has no axis labels, threshold zones, live marker or output strip. `TempCurve` may reuse mkit's interpolation helpers where they fit. |
| 0003 | The daemon is Rust and shares `trgb-core` with the GUI, so the preview on screen and the LEDs use the same code. It replaces the C prototype once T2.6 shows parity and the resource budget is met. |
| 0004 | Daemon and GUI are separate processes joined by a config file and a Unix socket (§4.3). The daemon is the only HID writer. |
| 0005 | Writes never set the save-to-flash byte. On clean exit the daemon restores the report it read at startup. |

---

## 5. Non-functional requirements

- **Responsiveness:** a step change in Tctl reaches the LEDs within one poll interval plus about 0.5 s of smoothing (the rise τ). The GUI shows Apply's effect on the LEDs within 200 ms.
- **Resources (trgbd):** < 0.1 % of one core and < 3 MB RSS, measured over 10 minutes at idle and under load (T2.6). Zero HID writes while the colour is steady.
- **Robustness:**
  - The daemon survives suspend/resume and the controller re-enumerating: on a write error it closes the device and retries discovery every 2 s.
  - It survives the hwmon index changing across boots.
  - It never crashes on a bad config.
- **Safety:** only feature report `0x52` is written, always the full 185 bytes read back from the device, changing only the zone bytes listed in §2. Byte 184 is always 0.
- **Accessibility:** knobs, buttons and fields are focusable with visible 2 px `focus-ring` outlines; every knob has an accessible label ("Point 2: 79.0 °C, 60° hue"); colour is never the only signal (the table names each colour and gives its hex).

---

## 6. Milestones

| Milestone | Epic | Goal | Status |
|---|---|---|---|
| M0 | T0 | Workspace, toolchain, git | done |
| M1 | T1 | `trgb-core`: model, maths, report, discovery | done |
| M2 | T2 | `trgbd`: Rust daemon at parity with the C prototype, socket, packaging | in progress |
| M3 | T3 | GUI shell: window, theme, toolbar, status bar, daemon link | done |
| M4 | T4 | Curve editor: plot, knobs, table, presets, preview | done |
| M5 | T5 | Inspector, Apply/Revert, LED preview | done |
| M6 | T6 | Install, desktop entry, docs | in progress |

**Lanes:** M1 → M2 (daemon) and M1 → M3 → M4 → M5 (GUI) can run in parallel after T1.3. T3.5 needs T2.3. M6 needs M2 and M5.

---

## 7. Epics, stories and acceptance criteria

### M0 — Foundations

#### Epic T0: Workspace

##### T0.1 Git and workspace
*Area:* repo root. *Depends:* —
- [x] `git init`; move `trgb.c`, `Makefile`, `trgb.service` to `prototype/`; `.gitignore` covers `target/`.
- [x] Workspace `Cargo.toml` with the three crates, `resolver = "3"`, edition 2024, `rust-version` and toolchain set to `1.98.0` (Blackbird’s pinned toolchain), and the pins from ADR-0001.
- [x] `cargo build --workspace` and the §0.1 checks pass on empty crates.
- [x] [ADR-0001](docs/adr/0001-pin-blackbird-gui-dependencies.md) written.

*Build, format, Clippy and test checks passed with Rust 1.98.0. The crates are stubs, so CPU, RSS and hardware latency are not applicable yet.*

### M1 — Core library

#### Epic T1: `trgb-core`

##### T1.1 Config model
*Area:* `crates/trgb-core/src/config.rs`. *Depends:* T0.1
- [x] `Config`, `Curve`, `Response`, `Alarm`, `Headers` with serde, defaults as in §4.3, `version = 1`.
- [x] `Config::load(path)` / `Config::save(path)` (atomic), `Config::default_path()` honouring `XDG_CONFIG_HOME`.
- [x] `Config::validate()` returns every problem with a message the GUI can show: 2–8 points, sorted, ≥ 1 °C apart, 30–100 °C, heat 0–1, ranges in §4.3, `clear_below_c < flash_at_c`.
- [x] Round-trip and validation tests, including a hand-edited file with comments (comments may be lost on save; see §4.3 and `Config::save`).

*All §0.1 checks passed. Eight tests cover defaults, aggregate validation, atomic replacement, and config path handling. Daemon resource measurements are deferred to T2.6.*

##### T1.2 Curve and colour
*Area:* `curve.rs`, `colour.rs`. *Depends:* T1.1
- [x] `Curve::heat_at(tctl)`, presets from §3.1, `heat_to_rgb(heat) -> [u8; 3]`.
- [x] Golden tests for Balanced: ≤70 → `#00FF00`, 79 → `#FFFF00`, 85 → `#FF5500`, ≥88 → `#FF0000` (match the C prototype's output to ±1 per channel).
- [x] `Curve::insert_midpoint()`, `remove(i)`, `move_point(i, t, heat)` with the clamping rules in §3.3, so the GUI never holds an invalid curve.

*All §0.1 checks passed, including 701 temperatures compared with the C colour formula and tests for edit limits. Daemon resource measurements are deferred to T2.6.*

##### T1.3 Smoothing and alarm
*Area:* `filter.rs`, `alarm.rs`. *Depends:* T1.1
- [x] `Ema::step(sample, dt)` with separate rise and fall τ; τ = 0 passes samples through.
- [x] `Alarm::step(smoothed, now) -> bool` with hold and hysteresis.
- [x] Tests: a 66 → 90 °C step reaches 63 % in 0.25 s; the alarm fires after exactly `hold_s`, clears only below `clear_below_c`, and a brief dip below `flash_at_c` resets the hold timer.

*All §0.1 checks passed. The filter moved 63.21% of a simulated step after one time constant and the alarm switched exactly at its configured hold boundary. Daemon resource measurements are deferred to T2.6.*

##### T1.4 Tick engine
*Area:* `engine.rs`. *Depends:* T1.2, T1.3
- [x] `Engine::tick(tctl, now) -> Output { rgb, effect, changed }`: the pure core of the daemon (smoothing → alarm → curve → colour → change detection). The GUI can use `Engine::colour_at` for the same preview colours.
- [x] `Engine::set_config()` keeps the smoothing state, so a reload doesn't jump the colour.
- [x] Preview override with its 5 s timeout.

*All §0.1 checks passed. Unit tests verify exact preview colour, expiry, alarm priority, and change detection without touching hardware. Daemon resource measurements are deferred to T2.6.*

##### T1.5 Sensor and device discovery, report encoding
*Area:* `sensor.rs`, `device.rs`, `mystic185.rs`, `scripts/dump_report.py`. *Depends:* T1.1
- [x] Find k10temp `temp1_input` by hwmon `name`; read it with `pread` on a held fd.
- [x] Find the hidraw node by `HID_ID`; open it; `get_report()` / `set_report()` via `HIDIOCGFEATURE`/`HIDIOCSFEATURE` (`nix`).
- [x] `Mystic185::paint(&mut [u8; 185], headers, effect, rgb)` with a zone table for MS-7D78 (§2); forces byte 184 to 0. A board table keyed by product id, so other boards can be added later.
- [x] Unit tests on a [captured report](crates/trgb-core/tests/fixtures/ms-7d78-report.hex): painting changes only the expected bytes.
- [x] `dump_report.py` prints the report as offset-labelled hex.

*All §0.1 checks passed. The read-only live test observed 64.000 °C and a 185-byte `0x52` report at `/dev/hidraw3`. The C prototype remained the only writer. Daemon write latency, CPU and RSS are deferred to T2.6.*

### M2 — Daemon

#### Epic T2: `trgbd`

##### T2.1 Main loop
*Area:* `crates/trgbd`. *Depends:* T1.4, T1.5
- [x] One thread: `poll()` on a timerfd (poll interval) plus the socket listener and clients. No async runtime.
- [x] Flags matching the prototype: `-v`, `-n` (dry run), `-c PATH` (config), plus `--replay FILE` (read Tctl samples from a recorded trace instead of sysfs, for T2.6). Logs to stderr (journald picks it up).
- [x] Reads the original report at startup and restores it on SIGINT/SIGTERM.
- [x] Write errors close the device; rediscovery every 2 s; the log says "controller lost" / "controller back" once each.

*Dry-run testing verified one thread, offline replay and SIGTERM socket cleanup. A 160+ s `-v` soak observed physical RGB changes and exact 185-byte restoration on SIGTERM. Physical unplug/reconnect was not exercised. Client polling was verified with T2.3.*

##### T2.2 Reload
*Depends:* T2.1
- [x] SIGHUP and the `reload` command re-read and validate the config. Invalid → keep the old one, log every problem, reply with them.
- [x] Changed poll interval takes effect at the next tick.

*Unit and dry-run process tests verified SIGHUP, aggregate error logging and socket replies, retaining the previous configuration on invalid reload, and rearming the timer only on valid input. The live socket also acknowledged reload successfully.*

##### T2.3 Socket
*Area:* `trgbd/src/socket.rs`; message types in `trgb-core/src/protocol.rs` so the GUI shares them. *Depends:* T2.1
- [x] §4.3 protocol: `subscribe`, `history`, `status` at 4 Hz, `reload`, `preview` with timeout.
- [x] Socket mode 0600; a stale socket file from a crash is replaced; a second daemon refuses to start ("trgbd already running").
- [x] Up to 4 clients; a slow client is dropped, never blocks the tick.

*All §0.1 checks passed. The live socket was mode 0600 and rejected a second daemon. Preview changed all five enabled header groups in the physical read-back, with the save flag clear. Live colour returned after 5.02 s as observed in the 4 Hz feed.*

##### T2.4 OpenRGB check
*Depends:* T2.1
- [x] At startup and on rediscovery, if an `openrgb` process is running, log a warning that both will fight over the controller.

*All §0.1 checks passed. A procfs fixture and a live startup with an inert process named `OpenRGB` verified the warning without running a second HID writer.*

##### T2.5 systemd unit
*Area:* `packaging/trgbd.service`. *Depends:* T2.1
- [x] User unit, `Restart=on-failure`, `Nice=10`, `ExecReload=kill -HUP $MAINPID`, wanted by `default.target`.

*All §0.1 checks passed. `systemd-analyze --user verify` accepted the packaged unit with a temporary ExecStart pointing at the built release binary. The live gauge continues separately under the temporary `trgb-live.service`.*

##### T2.6 Parity and budget sign-off — in progress
*Depends:* T2.1–T2.3
- [x] Run the C prototype and trgbd side by side in dry-run mode against the same Tctl trace (record 2 minutes of `temp1_input` including a load step; feed it through `-n --replay FILE`). Colours match to ±1 per channel.
- [x] Measure over 10 minutes idle and 10 minutes under load: CPU (`/proc/PID/stat` utime+stime), RSS, writes/s. Record the numbers here. Meet §5.
- [ ] Check by eye that a write doesn't flicker the LEDs. If it does, note it, and try writing only when the colour changes by ≥ 2 per channel.
- [ ] ADR-0003 status → Accepted; delete `prototype/` from the default install path (keep the folder in git).

*The [1200-sample physical trace](docs/verification/ms-7d78-120s.trace) covered 74.375–87.375 °C with a four-worker CPU load step. Both programs matched exactly on all RGB channels and effects. A separate 22-sample synthetic overheat trace matched through static → flashing → static. Reproduce parity with `python3 -I scripts/verify_daemon.py compare docs/verification/ms-7d78-120s.trace` after building both binaries.*

*Resource sign-off: [idle without load workers](docs/verification/ms-7d78-idle.json) measured 0.0883% of one core, 2,456 KiB peak RSS, and 4.8433 HID writes/s. [Four-worker load](docs/verification/ms-7d78-load.json) measured 0.0883%, 2,824 KiB, and 5.2283 writes/s. Both were 600-second runs with one daemon thread and no consecutive duplicate reports. The idle run was a live desktop run, not a cooled or otherwise isolated system. Feature-report read-back verifies the enabled zones are written, but does not measure optical flicker.*

### M3 — GUI shell

#### Epic T3: App shell

##### T3.1 Window and app
*Area:* `crates/trgb-app/src/main.rs`. *Depends:* T0.1
- [x] Opens a 1240×780 window (min 960×640), title "trgb", `app_id` "trgb", following blackbird's `main.rs` (`QuitMode` and mkit `text_field` key bindings; assets and fonts in T3.3).
- [x] A second launch asks the compositor to focus the existing window (blackbird's `instance.rs` pattern, simplified).

*All §0.1 checks passed. A native Wayland smoke test verified title/app ID, both dimensions, and a second launch that requested activation without creating another window. Wayland retains final control of focus. The remote mockup requires sign-in, so this shell was checked against §3.2's dimensions. Fonts and the full layout land in subsequent stories.*

##### T3.2 Theme from Blackbird tokens
*Area:* `design/tokens.json`, `scripts/gen_tokens.py`, `src/theme.rs`. *Depends:* T3.1
- [x] Copy the Blackbird design system's `tokens.json` into `design/`. *The available local export has no light mode. The light palette adapts the same mkit Light theme used by Blackbird, with trgb’s amber accent. See `design/README.md`.*
- [x] `gen_tokens.py` writes `theme/tokens.rs` (one `const` per token used, both themes), like blackbird's `scripts/gen_tokens.py`.
- [x] `Palette` + `AppTheme` global and `AppTheme::mkit()` so mkit components pick up Blackbird colours (blackbird's `theme.rs`, `from_mkit` and `mkit()` show the mapping). Accent = amber (§3.2 note).
- [x] Dark by default. Set `TRGB_THEME=system` before launching to follow changes in system appearance, or `TRGB_THEME=light` to force light mode.

*All §0.1 checks and the generated-file freshness check passed. Theme selection, shared amber colours and focus mapping have unit coverage. The remote mockup remains unavailable without sign-in.*

##### T3.3 Fonts
*Depends:* T3.1
- [x] Embed IBM Plex Sans (400/500/600) and IBM Plex Mono (400/500) and load them at startup, as blackbird's `assets.rs` `load_fonts` does. Add their OFL notices to `THIRD_PARTY_NOTICES.md`.

*All §0.1 checks passed, asset tests validated all five embedded TrueType files, and Fontconfig confirmed the family and style names. The shell inherits Plex Sans; the theme exposes Plex Mono for measurements and paths.*

##### T3.4 Toolbar and status bar
*Area:* `src/toolbar.rs`, `src/status_bar.rs`. *Depends:* T3.2
- [x] Layout, sizes and colours as §3.2. Preset control, Revert and Apply are present but wired in M4/M5.
- [x] Status dot states: connected (green, "MSI Mystic Light · hidraw3"), controller lost (amber, "Controller not found"), no daemon (grey, "Daemon not running").

*All §0.1 checks passed. Unit tests verify the three indicator labels. The remote artboard was unavailable, so layout dimensions and colours follow §3.2.*

##### T3.5 Daemon link
*Area:* `src/daemon.rs`. *Depends:* T2.3, T3.1
- [x] Connects to the socket on a background executor (`async-net`), subscribes, and pushes `status`/`history` into a GPUI entity. Reconnects every 2 s.
- [x] While GPUI reports the window minimised or hidden, drop the socket task so neither side does subscription work.
- [x] "Start daemon" button runs `systemctl --user start trgbd` and shows any error in the status bar.

*All §0.1 checks passed. A real Wayland window subscribed to a fixture daemon, requested its active config, and reconnected after 2.00 s. On Wayland GPUI relies on the compositor's `xdg_toplevel.suspended` state to detect hidden windows. The installed systemd unit is exercised with packaging in M6.*

### M4 — Curve editor

#### Epic T4: Curve editor

##### T4.1 `TempCurve` element: drawing
*Area:* `src/curve/plot.rs`. *Depends:* T3.2, T1.2
- [x] Draws everything in the §3.2 Plot row with the given geometry, on one `canvas` with `PathBuilder` paths (grid, zones, curve, marker), plus text labels as elements.
- [x] Output strip: one quad per °C (71 quads) in the exact LED colour.
- [x] Scales with the window: the plot keeps its proportions; at the minimum window size it is no smaller than 640×240.
- [x] Repaints only when the curve, preview temperature, live temperature or size changes.
- [x] ADR-0002 written.

*Workspace checks passed. Geometry tests verify the 860×300 reference, 640×240 minimum, inverse coordinates, and all 71 contiguous output cells. The remote artboard still requires sign-in.*

##### T4.2 Knobs: mouse
*Depends:* T4.1, T1.2
- [x] Mouse down on a knob (hit radius 10 px) starts a drag; move updates via `Curve::move_point`; release ends it. Cursor grab/grabbing.
- [x] Any edit sets the preset to Custom and marks the document dirty.

*Checks passed. Tests verify the circular 10 px hit target and that one drag marks Custom and produces one undo step.*

##### T4.3 Knobs: keyboard and accessibility
*Depends:* T4.2
- [x] Each knob is focusable, in order; arrows/Shift+arrows/Delete/`+` as in §3.3; focus ring 2 px `focus-ring`.
- [x] Accessible names as in §5.

*Workspace checks passed, including normal/Shift nudge and plus-key mapping. Knobs have ordered focus handles, a 2 px focus ring and named accessibility slider nodes.*

##### T4.4 Points table
*Area:* `src/curve/table.rs`. *Depends:* T4.1
- [x] Columns, sizes and zebra as §3.2; colour name (Green, Lime, Yellow, Orange, Red) and hex in Plex Mono.
- [x] Remove button per row (disabled at 2 points), Add point (disabled at 8 or when no gap can fit another point).
- [x] TCTL and HUE cells are editable with mkit `scrubbable-number-field` on double-click, clamped as dragging is.

*Workspace checks passed. Double-click or Enter opens a numeric editor; the same shared curve rules clamp committed values. Table swatches include names and exact hex.*

##### T4.5 Presets and preview slider
*Depends:* T4.2
- [x] The segmented control switches between presets; picking a preset replaces the points; Custom is selected automatically by edits and can't be picked directly.
- [x] "Preview at" slider (mkit `slider`, 30–100, step 0.5) moves the marker and updates the live card's swatch. Defaults to the live Tctl when the daemon is connected and follows it until the user drags the slider; a small "Follow live" link resets it.

### M5 — Inspector and apply

#### Epic T5: Inspector, Apply and Revert

##### T5.1 Live card and sparkline
*Area:* `src/inspector/live.rs`. *Depends:* T3.5
- [x] Swatch in the current daemon colour with a soft glow (shadow tinted with the colour); Tctl in 22 px/600; "Smoothed … · #hex".
- [x] Sparkline of the last 60 s (history + status), 2 px `accent` line, no axes; when flashing, the swatch blinks at the controller's rate.
- [x] No daemon: "—" and an empty sparkline.

*Workspace checks passed. The swatch has a 1 Hz visual warning and a text label. The actual hardware flash period is not exposed by daemon telemetry and was not measured; the UI cadence is an approximation and respects reduced motion.*

##### T5.2 Response and alarm panels
*Area:* `src/inspector/settings.rs`. *Depends:* T3.2, T1.1
- [x] Panels with uppercase captions; rows of label + mkit `scrubbable-number-field` (64 px) + unit; ranges from §4.3.
- [x] mkit `switch` for "Flash red at the limit"; the three alarm fields are disabled while it is off.
- [x] The flash and clear thresholds move the plot's zone lines live.

*Workspace checks passed. The numeric edits update the working document and plot immediately. Cross-field validation remains visible beneath the clear threshold when it is not below flash.*

##### T5.3 Headers panel
*Depends:* T3.2
- [x] Two-column mkit `checkbox` grid. At least one must stay checked (the last one is disabled with a tooltip saying why).

*Workspace checks passed, including the last-header guard and re-enabling another output.*

##### T5.4 Dirty state, Apply, Revert
*Area:* `src/document.rs`. *Depends:* T4.5, T5.2, T5.3, T2.2
- [x] The document is the edited `Config`; dirty = differs from what the daemon last loaded. Status bar text and button enablement follow it.
- [x] **Apply to daemon:** validate → save atomically → `reload`. On error, show each problem inline (red text under the field or table row) and in the status bar; nothing is saved.
- [x] **Revert:** reload the file from disk.
- [x] Closing the window with unsaved changes asks "Apply changes before closing?" (Apply / Discard / Cancel).
- [x] Ctrl+S applies, Ctrl+Z / Ctrl+Shift+Z undo and redo curve edits (keep the last 50 states).

*Workspace checks passed. Socket tests verified saving before reload and exact rollback of the old bytes on rejection. Revert reads disk; if disk and daemon differ, the status still shows the edit as unsaved relative to the daemon. Focus checks surface external file changes without overwriting current edits.*

##### T5.5 Preview on LEDs
*Depends:* T5.4, T2.3
- [x] A "Preview on LEDs" toggle next to the slider (off by default). While on, slider moves send `preview` (rate-limited to 20/s) and the LEDs follow; turning it off, closing the window or 5 s of silence ends the preview.

*Workspace checks passed. The editor coalesces to the newest slider value and spaces requests by at least 50 ms. Toggle-off and normal window close send explicit cancellation; the daemon independently expires previews after five seconds.*

### M6 — Ship

#### Epic T6: Install and docs

##### T6.1 Install — in progress
*Area:* `Makefile`, `packaging/`. *Depends:* T2.5, T5.4
- [x] `make install` builds release binaries and installs them, the unit and `trgb.desktop` (with an icon: the 16 px mark, plus a 256 px version) into `~/.local`.
- [x] `make uninstall` removes them and stops the unit.
- [x] The udev requirement is documented: OpenRGB's rule, or a one-line `packaging/60-trgb.rules` for systems without OpenRGB.

##### T6.2 README
*Depends:* T6.1
- [x] What it does, the hardware it supports, install, the config file, the socket protocol, and how to add a board (dump the report, map zone offsets).

*Workspace checks passed. Manual preview snaps to half-degree steps and only affects the on-screen marker and swatch. Follow live is restored explicitly; LED preview lands in T5.5.*

---

## 8. Definition of done (every story)

- §0.1 checks pass; new logic has unit tests; no `unwrap()` on I/O in the daemon.
- GUI stories: screenshot compared with the mockup artboard at 1240×780; spacing, sizes and colours match §3.2 or the difference is noted.
- Daemon stories: run for 2 minutes with `-v` against the real controller and note anything unexpected.

## 9. Risks and open questions

| Risk | Mitigation |
|---|---|
| Zone offsets are only verified for MS-7D78; other MSI boards use the same report size with different layouts, or a 162-byte or 761-byte report. | Board table keyed by product id; refuse to write to unknown boards unless `--force-layout` is given. |
| HID writes may flicker some ARGB strips. | Checked by eye in T2.6; fallback is a larger change threshold. |
| JRAINBOW zones read back as rainbow-wave after OpenRGB set the board static, so OpenRGB may treat those zones differently. | T2.6 confirms the ARGB strips follow trgbd's writes; if not, inspect OpenRGB's MSI 185-byte controller for an extra step. |
| `gpui-pre` and mkit are pre-release and pinned by git rev. | Same pins as blackbird (ADR-0001); upgrade both apps together. |
| The GUI could hold an old config if the file is edited by hand while it is open. | Watch the file's mtime on focus; if it changed and the document is clean, reload; if dirty, show a banner offering to reload. |
