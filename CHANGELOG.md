# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project uses Calendar Versioning (`YYYY.M.D`).

## [Unreleased] - 2026-11-14

### Added
- `MEM_DUMP_WEEKDAY`: run the scheduled memory dump once a week instead of daily.
- `deploy/systemd-hardening.conf`: systemd sandbox drop-in (serial, LAN-only
  network, read-only filesystem, no capabilities, syscall filter);
  `systemd-analyze security` 9.2 -> 1.4.
- **Home Assistant child devices** (HA 2026.11+): parts of the unit now appear as
  their own devices below "Paul Novus 300" — Fan Levels, Time Program, Sensor
  Input, Bypass, Frost Protection, Post Heating, Ground Heat Exchanger, Filter,
  Messages, Components and Control Panel. The grouping is a `child_devices:` list
  at the top of `config/registers.yaml` (topic prefixes, longest match wins;
  unmatched entities stay on the main device). Works in per-entity discovery
  (`dev.cdev`) and device-bundle discovery (`cdevs`). Optional
  `strip_name_prefix` drops words the device name already says ("Bypass Upper
  Threshold" on "Novus Bypass" → "Upper Threshold"). Unique IDs and default
  entity IDs are unchanged, so existing entity IDs, history and automations stay.
- **Per-unit temperature probe roles**: optional `temperature_sensors` in
  `device.yaml` (`t1`..`t4` -> `intake` | `supply` | `extract` | `exhaust`)
  overrides the variant table for units whose probes don't match it. Validated
  on load (all four probes, each role once). Unique IDs are unchanged; only the
  names and state topics of the affected probes change.
- `validate-config` rejects duplicate or non-slug child device ids and children
  without a name or topic prefix.

### Fixed
- Restarting the bridge no longer triggers a memory dump (and with it a ~17 s
  self-check of the unit) when the retained values are less than 25 h old. The
  last dump time is read back from the retained diagnostics. Needs
  `MQTT_CLEAR_ON_START=false`.
- A dump whose short 0x83 reply got lost is recognised by its data frames, and an
  unanswered request is retried once after 5 min instead of twice after 30 s.
- `AUTO_SYNC_TIME` waits until systemd-timesyncd has set the system clock, so a
  Raspberry Pi does not write a wrong time to the unit right after booting.
- Dependencies: serde_json 1.0.157 (RUSTSEC-2026-0649, -0650, -0659); all
  compatible crates updated; sysinfo 0.40 and blake2 0.11. humantime (unmaintained)
  replaced by the time crate, serde_yaml_ng (on unmaintained unsafe-libyaml) by
  serde_norway. cargo audit reports no vulnerabilities and no warnings.
- CI: actions/checkout v5.1.0, cache v6.1.0, upload-artifact v7.0.2 (Node 24),
  action-gh-release v3.0.4, actions-rust-cross v1.0.8, install-action v2.90.11.
- Dashboard: heat recovery is computed on the supply side and the exhaust side
  and the lower plausible value is shown. With a drifting extract probe the
  supply-side formula alone showed impossible values such as 116 %.
- Probe descriptions: the intake probe of DEF models sits after the integrated
  defroster (manual sensor diagram); the T numbers of 0x83/0x84 are marked
  unconfirmed, as the roles seen on a LEFT unit fit the manual only with T3/T4
  swapped. Topics and entity IDs are unchanged.
- Message codes 0xC4/0xC7: noted that the manual's error order suggests
  defroster / general the other way round (unconfirmed, names unchanged).
- `MQTT_CLEAR_ON_START` no longer clears the retained `diagnostics` topic: HA
  rendered the bridge sensor templates against the empty payload and logged
  "value_json is undefined" about 15 times per restart.
- **Duration counters carry seconds, not minutes**: the five `counter`
  registers (filter remaining run-time, filter run-time, filter warning
  threshold, total and fan operating hours) were labelled `min` in Home
  Assistant although the decoder publishes seconds. Their unit is now `s`.
  Home Assistant raises a statistics repair for the changed unit; the old
  statistics can be deleted.
- **State class of countdowns and settings**: discovery forced
  `total_increasing` on every counter and overrode the yaml. A `stat_cla` in
  `registers.yaml` now wins. Filter remaining run-time, filter run-time and the
  warning threshold are `measurement`; operating hours stay `total_increasing`.
- **Time programs**: the 8-hour blocks printed times from 00:00 instead of the
  block's clock time (Thursday 08:00-16:00 read `00:45-01:00`, meaning
  08:45-09:00). A `start_minute` in the payload config fixes the offset. The
  state is now a short per-level summary (`L1 1 h 15, L2 1 h, L3 2 h 30`), because
  a busy block listed ~17 switching points, over Home Assistant's
  255-character limit, and the sensor showed `unknown`. The full schedule and
  the 32 slot levels move to attributes (`schedule`, `slots`).
- **1-byte register writes were never decoded**: payloads of exactly 3 bytes
  were dropped as "write pings", but they are `[address, 0x00, value]` writes.
  Boot/standby flag (`0x08`), TFT #1 status (`0x0e`), fan-controller health
  (`0x1a`) and PTC defroster health (`0x1d`) now publish. They arrive several
  times a second, so they get a 300 s heartbeat and publish on change.
- **Unknown registers were invisible**: the splitter stepped over unknown
  addresses one byte at a time, so the "UNKNOWN register" alert could never
  fire and value bytes could be misread as register addresses. An unknown
  register is now kept as its own block up to the next plausible known block,
  and the alert logs its raw bytes.

- **Register meanings from novus300_Rs485** (BenPru, see [CREDITS.md](CREDITS.md)):
  - Duration counters (`0x26`, `0x3d`–`0x3f`, `0x85`) store the day count as
    16 bits. Total operating time jumps up by 256 days on this unit; it was
    lower than the fan operating time before.
  - `0x1a` is the air path (heat recovery, bypass, bypass moving) with
    `bypass_open` / `heat_recovery` attributes, not "slave health". New
    unique_id `sys_air_path`, topic `bus/system/air_path`, now in HA.
  - `0x1d` is the run state (stopped, running, starting), not "PTC defroster
    health". New unique_id `sys_run_state`, topic `bus/system/run_state`, now
    in HA.
  - Message codes have names ("Heater communication error" instead of
    `0xC5`); the unit's own text stays after the name.
  - `0x1b` options include the summer-ventilation bit `0x80`; `0x1e`, `0x21`
    and `0x24` show "Not installed"; mode `0` is "Standby" and "Abwesend" is
    "Away".
  - `0x47` is the minimum supply air temperature (0–15 °C). `0x48`, `0x5c`
    and `0x61` are confirmed hystereses. Writable parameters use the panel's
    value ranges.
- **Clock sync only when needed:** `AUTO_SYNC_TIME` now compares the clock
  the unit broadcasts with local time and writes only when they differ by more
  than 30 s (at most hourly), instead of writing every hour. This also applies
  the DST change, which the unit does not do itself.
- **"None" labels showed as unknown in Home Assistant** (HA reads the text
  `None` as no value): message code `0x00` is now "No message", and the
  `0x7f` / `0x80` option `00` is "Not installed".
- TBC register alerts no longer log a warning on every memory dump; they stay
  on the console and log at debug level.
### Added
- **Home Assistant dashboard template** [`dashboards/novus2mqtt.yaml`](dashboards/novus2mqtt.yaml):
  Overview, Settings, Time program, Messages & system; core cards only.
- **Absent components show "Not installed":** registers with
  `payload.absent_state` (LED panel, TFT #2/#3, other device slots) get that
  state when a memory dump does not contain them, instead of staying unknown.
- Bridge entities have fixed default entity IDs (`sensor.novus2mqtt_<name>`,
  `button.novus2mqtt_request_dump`) for new installs, so dashboards work
  without editing. Existing installs keep their IDs.
- **Memory-dump scheduler:** `REQ_MEM_ON_STARTUP` dumps 15 s after start and
  retries up to 3 times until the unit answers (the first request after a
  restart is often ignored). `MEM_DUMP_DAILY_AT` adds a daily dump.
- **Dump status in Home Assistant:** *Last Memory Dump*, *Last Memory Dump
  Trigger* (user, bridge_start, periodic, unit) and a *Request Memory Dump*
  button on the bridge device; `last_dump` / `last_dump_trigger` in
  `diagnostics`.
- **Write confirmation:** the next value the unit reports for a written
  register confirms the write or logs a warning.
- **`write_hex`** payload option; `0x07` on sends `01 90 00 00`.
- [CREDITS.md](CREDITS.md): findings taken over from other projects.
- `scripts/rev_eng/analyze_dump.py`: summarises `BUS_DUMP_FILE` captures
  (unknown and TBC registers, registers never seen, value changes).
- `json_attr_tpl` in a register's `home_assistant.config` adds attributes to
  the entity; `json_attr_t` defaults to the state topic.

### Removed
- Unused `fd-lock` dependency (flagged by Rust 1.100's unused-dependency lint).

## [2026.11.4] - 2026-11-04

### Added
- **systemd watchdog** (`Type=notify`, `WatchdogSec=`): readiness is signalled
  after initialisation, and the main loop feeds the watchdog only while the MQTT
  event loop shows activity (or a broker outage is within the 6m30s grace
  period). A frozen event loop, a stuck main loop or a broker that never
  answers now ends in a restart instead of a silent stall. No-op outside systemd.

### Fixed
- **Serial read can no longer park the main loop**: reads are bounded to 1 s, so
  MQTT commands, diagnostics and the watchdog keep running while the bus is silent.
- **MQTT event loop never blocks on the command channel**: incoming messages use
  `try_send`; if the queue is full the message is dropped with a warning instead
  of stopping `poll()` (and with it keep-alives, which let the broker drop us).

### Security
- `rumqttc` 0.25 without default features (TLS was never implemented), removing
  rustls/rustls-webpki advisories; `cargo update` for crossbeam-epoch, anyhow,
  tokio and spin advisories.

## [Unreleased] - 2026-04-16

### Added
- **MQTT publish throttling** per register: `throttle:` block with `min_change`,
  `min_change_pct`, `max_interval` (heartbeat), and `min_interval` (rate-limit ceiling).
  Global defaults via `THROTTLE_MAX_INTERVAL` / `THROTTLE_MIN_CHANGE_PCT`.
  Outcome tags `[published: new|changed|stale]`, `[skipped: delta|held|rate]`,
  `[omitted]` on every activity-log line.
  See [README § MQTT publish throttling](README.md#mqtt-publish-throttling).
- **Activity log** (`ACTIVITY_LOG=true`): per-register live console output as
  `<addr> <name> <- value  [outcome]` for RECV and `-> value` for SEND. Gated by
  both the env flag and `suppress_activity: true` in registers.yaml.
- **Unknown / TBC register highlighter** (`HIGHLIGHT_UNKNOWN_REGS=true`): bold
  magenta alert for unmapped registers and bold cyan for registers flagged
  `tbc: true`, once per session, to support reverse-engineering sessions.
- **Markers and bookmarks/flags**: press `m` for planned markers (`M1, M2…`) and
  `f` for unplanned bookmarks (`B1, B2…`). Counters reset at startup. Emitted
  both to stdout (colored — yellow/red) and the bus dump file.
- **Activity-stream control**: `p` pauses (buffered, replays on `r`), `b`
  blacks out (dropped), `r` resumes. All three continue MQTT/bus processing
  in the background; they only affect console display.
- **Highlight register**: `h` opens an alt-screen prompt to type a register
  address; matching activity lines render in bold bright white. `H` clears.
- **Keyboard `c` / `C`** clears the console screen. Uppercase variants of other
  keys (`D`, `T`, `S`, `M`, `F`, `P`, `B`, `R`) clear-then-act.
- **Per-log elapsed fields**: `[t+HH:MM:SS Δ--:--:--]` suffix on every tracing
  line — uptime + time since last marker (resets on `m`/`f` press).
- **Reverse-engineering scripts** in [`scripts/rev_eng/`](scripts/rev_eng/) that
  instruct the user through menu walks with marker cues.
- Consolidated bus protocol reference into [BACKGROUND.md](BACKGROUND.md)
  including the hourly 0x88 time-sync quirk and the 0x80/0x81 bus re-enumeration
  observed on TFT standby toggle.

### Changed
- **Config split**: `device.yaml` now contains only the per-unit identity
  (~20 lines); register definitions moved to a new `config/registers.yaml`.
  Auto-discovered next to `device.yaml`, overridable via `NOVUS_REGISTERS`.
- **Env var renamed**: `publish` yaml field → `mqtt_publish` (old name accepted
  via serde alias for back-compat).
- **Startup 0x83 dump is now opt-in** via `REQ_MEM_ON_STARTUP=true` (default off).
  Previously it ran unconditionally and briefly disturbed the TFT.
- Removed the dead `bus:` block from `device.yaml` — it was doc-only, the
  consume/skip logic is hardcoded in `app.rs`. Command-code reference moved to
  BACKGROUND.md.

### Removed
- **Hourly periodic 0x83 memory-dump** — redundant since the VMC rebroadcasts
  every register within ~30 s, and the dump briefly disturbed the TFT.

### Fixed
- **`word` payload type never decoded** (`config.rs` type dispatcher only
  handled `byte`, `int`, `char`, `date`, `time`, `counter`, `unknown`). Register
  `0x5b Fan Speed Nominal (mirror)` now publishes its value instead of empty.
- `0x63 Automatic Mode` activity line showed empty value — wire value `e0 01`
  wasn't in the enum options; added as "Automatic Timing" while keeping `e000`
  as an alias.
- `0x7f Defroster Type` missing `01: Electro Defroster` option.
- Decoding typos and precision fixes derived from a full startup snapshot: six
  registers (`0x45`, `0x48`, `0x5c`, `0x5d`, `0x61`, `0x7c`) gained `decimals: 1`
  so tenths-of-°C values render correctly. `0x7d`/`0x7e` now decode their
  1-byte "pointer-to-sensor-register" value as the `T1..T4` sensor name.
- Register name typos: `Non-Cccupation` → `Non-Occupation`; `Parametern_min`/
  `_max` → `Parameter n_min/n_max`.
- `0x62` renamed from the incorrect "Bypass Check" to "Active Fan-Speed Menu
  Index" (observed values 11/12/13 track FS1/FS2/FS3 edits, not bypass).

## [2025.4.14] - 2026-04-14

### Changed
- **Complete rewrite from Python to Rust** for improved performance and reliability
- Async runtime via `tokio` for non-blocking serial and MQTT I/O
- Serial communication via `tokio-serial` with native Mark parity support (termios CMSPAR)
- MQTT client via `rumqttc`
- Structured logging via `tracing`
- Configuration loading from `config/device.yaml` via `serde_yaml`
- CLI argument parsing via `clap` with `validate-config` and `health-check` subcommands
- Environment variables auto-loaded from `.env` via `dotenvy`
- CalVer versioning (`YYYY.M.D`) with `build.rs` generating `BUILD_VERSION`

### Added
- 149 fully mapped registers with Home Assistant MQTT auto-discovery
- Dynamic temperature sensor naming based on construction variant (left/right)
- Payload classes: `version`, `bool`, `code`, `bitwise`, `enum` with typed JSON output
- Enum entities include available options in MQTT payload
- Multi-register splitting for packed bus messages
- Bus dump recording to file (`BUS_DUMP_FILE` env var)
- Time sync support (`AUTO_SYNC_TIME` env var) — syncs system clock to Novus every hour
- Interactive keyboard commands (`d`=dump, `t`=time, `s`=stats, `q`=quit)
- `validate-config` subcommand for pre-flight configuration checks
- `health-check` subcommand for MQTT and serial connectivity verification
- Proper HA entity categorization (control / config / diagnostic)
- Write queue that waits for bus gaps (0x84/0x87) before sending
- Periodic memory dump refresh (hourly)
- Single-instance enforcement via file lock
- Release binary optimized with LTO, stripped symbols, `panic=abort`

### Removed
- Python codebase and all Python dependencies
- Docker support (Dockerfile, docker-compose.yml, healthcheck.sh)
- JSON config files (replaced by device.yaml)

## [2022.2.1] - Original Python Release

### Features
- RS485 serial communication with Paul Novus 300 ventilation units
- MQTT publishing of register values
- Basic Home Assistant integration
- Docker containerization
- Configuration via JSON files
