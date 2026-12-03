# Credits

## novus300_Rs485 by BenPru

[BenPru/novus300_Rs485](https://github.com/BenPru/novus300_Rs485) is a Home
Assistant integration for the Paul Novus 300 that talks to the same RS-485 bus.
Its bus support builds on the register work of this project's earlier Python
version, and BenPru has since worked out a lot more from captures of the
control panel. novus2mqtt took over these findings on 2026-12-03 (from the
integration's 2026.11.21 release):

| Register | Finding |
| --- | --- |
| `0x26`, `0x3d`–`0x3f`, `0x85` | Duration counters store the day count as a 16-bit value (bytes 2–3), not 8-bit. Total operating time was too low by 256 days per wrap. |
| `0x1a` | Air-path status bits: `0x08` heat recovery, `0x20` bypass open, both set = flap moving. Previously read as a constant "slave alive" value. |
| `0x1d` | Run state: 0 stopped, 1 running, 3 starting. Previously read as defroster health. |
| `0x1b` | Bypass installation word: low byte always has `0x73` set, `0x04` bypass installed, `0x08` active, `0x80` summer ventilation on. |
| `0x1e`, `0x21`, `0x24` | Installation status: defroster `0x08` = not installed; reheater and ground heat exchanger flap `0` = not installed. Panel writes for `0x1e`/`0x21` carry 4 bytes with the component type in the last byte. |
| `0x27`, `0x28`, `0x29` | `0x27` = mode applied, `0x28` = mode command, `0x29` = mode requested; boost runs as an overlay. Mode 0 = standby. |
| `0x09`, `0x0a`, `0x88`, `0x8b` | Names for the message codes (from the Paul manual), e.g. `0x41` filter change, `0xC5` heater communication error. |
| `0x47` | Frost protection minimum **supply** air temperature, 0–15 °C (not intake air). |
| `0x48`, `0x5c`, `0x61` | Confirmed as hystereses (frost protection supply air, reheater, ground heat exchanger flap), 0,5–5,0 K. |
| `0x41`–`0x60` | Value ranges of the writable parameters, checked against the panel menus. |
| `0x55` | The 0-10 V control signal the unit measures, in 0,1 %; not the real fan speed. |
| `0x07` | Power frames: on = `07 00 01 90 00 00`, off = `07 00 00`; the unit accepts on only about 30 s after off. |

Also taken over, on the write side:

- **Clock synchronisation with a drift check.** novus2mqtt writes the clock
  only when the unit's broadcast differs from local time by more than 30 s.
  On 2026-12-03 this corrected a unit that was 1 h ahead (no DST rule).
- **Confirming writes by bus feedback.** novus2mqtt checks the next value the
  unit reports for a written register.
- **The power-on frame** `07 00 01 90 00 00` for `0x07`, via `write_hex`
  (not tested on a unit yet, because it switches the ventilation off and on).

Not taken over: summer-ventilation switching via bit `0x80` of `0x1b` (the
`0x1b` select can write it, but this unit has a bypass and it is untested),
and continuous fan control by temporarily overwriting the level 1 / level 3
percentages (not needed where the 0-10 V input is used, and it rewrites stored
settings).

Only protocol findings were taken over; no code was copied. novus300_Rs485 is
licensed under GPL-3.0, novus2mqtt under MIT.

Thank you, BenPru.
