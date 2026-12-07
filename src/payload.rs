use std::collections::HashMap;

use anyhow::{bail, Result};
use serde_json::{json, Map, Value};

use crate::config::PayloadConfig;

/// Build a JSON MQTT payload from raw register bytes and payload configuration.
///
/// Returns a JSON object with `hex`, `converted`, and optionally `formatted` fields.
pub fn build_mqtt_payload(
    payload_cfg: &Option<PayloadConfig>,
    value_bytes: &[u8],
) -> Map<String, Value> {
    let hex_value: String = value_bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ");
    let mut mqtt_payload = Map::new();
    mqtt_payload.insert("hex".into(), Value::String(hex_value.clone()));

    let cfg = match payload_cfg {
        Some(c) => c,
        None => return mqtt_payload,
    };

    let payload_type = cfg.payload_type.as_deref().unwrap_or("byte");
    let mut converted: Option<Value> = None;

    // Try options lookup first (for enum/select entities)
    if let Some(ref options) = cfg.options {
        let compact_hex = hex_value.replace(' ', "").to_lowercase();
        if let Some(label) = options.get(&compact_hex) {
            converted = Some(Value::String(label.clone()));
        } else if let Some(label) = options.get(&compact_hex.to_uppercase()) {
            converted = Some(Value::String(label.clone()));
        }
    }

    // If options didn't match, check class-based conversions first
    if converted.is_none() {
        if let Some(ref class) = cfg.class {
            match class.as_str() {
                "version" if !value_bytes.is_empty() => {
                    // Version format: each byte is a version component, e.g. [1, 7, 1] → "1.7.1"
                    let version_str = value_bytes
                        .iter()
                        .map(|b| b.to_string())
                        .collect::<Vec<_>>()
                        .join(".");
                    converted = Some(Value::String(version_str));
                }
                "bool" => {
                    // Boolean: 0 = false, non-zero = true
                    let val = value_bytes.iter().any(|&b| b != 0);
                    converted = Some(Value::Bool(val));
                }
                "code" if value_bytes.len() >= 2 => {
                    // Error code format: byte 0 = code, bytes 1-15 = ASCII message
                    let code = value_bytes[0];
                    let text: String = value_bytes[1..]
                        .iter()
                        .map(|&b| {
                            if (0x20..=0x7E).contains(&b) {
                                b as char
                            } else {
                                ' '
                            }
                        })
                        .collect::<String>()
                        .trim()
                        .to_string();
                    let name = message_code_name(code);
                    converted = Some(Value::String(match (name, text.is_empty()) {
                        (Some(n), true) => n.to_string(),
                        (Some(n), false) => format!("{n}: {text}"),
                        (None, true) => format!("0x{code:02X}"),
                        (None, false) => format!("0x{code:02X}: {text}"),
                    }));
                    if let Some(n) = name {
                        mqtt_payload.insert("name".into(), json!(n));
                    }
                    mqtt_payload.insert("code".into(), json!(format!("0x{code:02X}")));
                    if !text.is_empty() {
                        mqtt_payload.insert("message".into(), Value::String(text));
                    }
                }
                "air_path" if !value_bytes.is_empty() => {
                    // Register 0x1a status bits (decoding from novus300_Rs485):
                    // 0x08 = heat recovery, 0x20 = bypass open, both = flap moving.
                    let word = value_bytes[0];
                    let heat_recovery = word & 0x08 != 0;
                    let bypass = word & 0x20 != 0;
                    let path = match (heat_recovery, bypass) {
                        (true, true) => "Bypass moving",
                        (false, true) => "Bypass",
                        (true, false) => "Heat recovery",
                        (false, false) => "Unknown",
                    };
                    converted = Some(Value::String(path.into()));
                    mqtt_payload.insert("heat_recovery".into(), Value::Bool(heat_recovery));
                    mqtt_payload.insert("bypass_open".into(), Value::Bool(bypass));
                    mqtt_payload.insert("raw".into(), json!(word));
                }
                "bitwise" if !value_bytes.is_empty() => {
                    // Time program: 2 bits per quarter hour, 4 quarters per byte
                    // (8 bytes = 32 quarter-hours = one 8-hour block).
                    // 00=Off, 01=Level1, 10=Level2, 11=Level3.
                    // `start_minute` (yaml payload) is the clock time the block
                    // starts at, so 08:00-16:00 blocks print 08:45, not 00:45.
                    let start_minute = cfg
                        .extra
                        .get("start_minute")
                        .and_then(|v| v.as_u64())
                        .unwrap_or(0) as usize;
                    let (schedule, summary, slots) = decode_time_program(value_bytes, start_minute);
                    // `converted` (the HA state) stays short: HA caps states at
                    // 255 characters and a busy block lists ~17 switching points.
                    converted = Some(Value::String(summary));
                    mqtt_payload.insert("formatted".into(), Value::String(schedule));

                    // Per-slot level array for programmatic access / HA attributes
                    let slot_levels: Vec<Value> = slots.iter().map(|&l| json!(l)).collect();
                    mqtt_payload.insert("slots".into(), Value::Array(slot_levels));
                }
                _ => {}
            }
        }
    }

    // If class didn't match, use type-based conversion
    if converted.is_none() {
        match payload_type {
            "char" => {
                let s: String = value_bytes
                    .iter()
                    .map(|&b| b as char)
                    .collect::<String>()
                    .trim_matches('\0')
                    .trim()
                    .to_string();
                converted = Some(Value::String(s));
            }
            "int" | "byte" | "word" => {
                // `word` = 2-byte unsigned (by convention). `int` can be signed.
                let signed = match payload_type {
                    "int" => cfg.signed.unwrap_or(false),
                    _ => false,
                };
                let raw = if signed {
                    i64::from(i32::from_le_bytes(pad_to_4(value_bytes, true)))
                } else {
                    i64::from(u32::from_le_bytes(pad_to_4(value_bytes, false)))
                };
                let decimals = cfg.decimals.unwrap_or(0);
                if decimals > 0 {
                    let div = 10_f64.powi(decimals);
                    converted = Some(json!(raw as f64 / div));
                } else {
                    converted = Some(json!(raw));
                }
            }
            "date" if value_bytes.len() >= 4 => {
                // Year byte is the offset from 2000 (00..=99). Clamp to two digits
                // so a misbehaving register can't produce e.g. "20200-MM-DD".
                let year = value_bytes[3].min(99);
                let s = format!("20{year:02}-{:02}-{:02}", value_bytes[2], value_bytes[1]);
                converted = Some(Value::String(s));
            }
            "time" if value_bytes.len() >= 3 => {
                let s = format!(
                    "{:02}:{:02}:{:02}",
                    value_bytes[2], value_bytes[1], value_bytes[0]
                );
                converted = Some(Value::String(s));
            }
            "counter" if value_bytes.len() >= 5 => {
                // [minute, hour, days_lo, days_hi, years]; the day count is
                // 16-bit (byte 3 is its high byte, decoding from novus300_Rs485).
                let years = value_bytes[4] as u64;
                let days = u64::from(u16::from_le_bytes([value_bytes[2], value_bytes[3]]));
                let hours = value_bytes[1] as u64;
                let minutes = value_bytes[0] as u64;
                let total_seconds =
                    years * 365 * 24 * 3600 + days * 24 * 3600 + hours * 3600 + minutes * 60;
                converted = Some(json!(total_seconds));
                mqtt_payload.insert(
                    "formatted".into(),
                    Value::String(format!(
                        "{years} years, {days} days, {hours} hours, {minutes} minutes"
                    )),
                );
            }
            "unknown" => {
                // Convert to all possible types for reverse engineering
                let uint_val = u32::from_le_bytes(pad_to_4(value_bytes, false));
                let int_val = i32::from_le_bytes(pad_to_4(value_bytes, true));
                mqtt_payload.insert("uint".into(), json!(uint_val));
                mqtt_payload.insert("int".into(), json!(int_val));

                // Text: replace non-printable with dots (hex viewer style)
                if value_bytes.len() > 1 {
                    let text: String = value_bytes
                        .iter()
                        .map(|&b| {
                            if (0x20..=0x7E).contains(&b) {
                                b as char
                            } else {
                                '.'
                            }
                        })
                        .collect();
                    mqtt_payload.insert("text".into(), Value::String(text));
                }

                // Char: strict ASCII (only if all bytes are printable)
                if value_bytes
                    .iter()
                    .all(|&b| b == 0 || (0x20..=0x7E).contains(&b))
                {
                    let s: String = value_bytes
                        .iter()
                        .map(|&b| b as char)
                        .collect::<String>()
                        .trim_matches('\0')
                        .trim()
                        .to_string();
                    if !s.is_empty() {
                        mqtt_payload.insert("char".into(), Value::String(s));
                    }
                }

                // Binary representation
                let bits: String = value_bytes
                    .iter()
                    .map(|b| format!("{b:08b}"))
                    .collect::<Vec<_>>()
                    .join(" ");
                mqtt_payload.insert("bits".into(), Value::String(bits));

                // Date/time attempts if length matches
                if value_bytes.len() >= 4
                    && value_bytes[3] > 0
                    && value_bytes[3] <= 99
                    && value_bytes[2] >= 1
                    && value_bytes[2] <= 12
                    && value_bytes[1] >= 1
                    && value_bytes[1] <= 31
                {
                    mqtt_payload.insert(
                        "as_date".into(),
                        Value::String(format!(
                            "20{:02}-{:02}-{:02}",
                            value_bytes[3], value_bytes[2], value_bytes[1]
                        )),
                    );
                }
                if value_bytes.len() >= 3
                    && value_bytes[2] < 24
                    && value_bytes[1] < 60
                    && value_bytes[0] < 60
                {
                    mqtt_payload.insert(
                        "as_time".into(),
                        Value::String(format!(
                            "{:02}:{:02}:{:02}",
                            value_bytes[2], value_bytes[1], value_bytes[0]
                        )),
                    );
                }

                // Decimal with 1 digit
                if value_bytes.len() <= 2 {
                    mqtt_payload.insert("decimal_1".into(), json!(int_val as f64 / 10.0));
                }

                converted = Some(json!(uint_val));
            }
            _ => {}
        }
    } // end if converted.is_none()

    if let Some(ref conv) = converted {
        mqtt_payload.insert("converted".into(), conv.clone());
    }

    // Add available options for enum/select entities
    if let Some(ref options) = cfg.options {
        let values: Vec<Value> = options.values().map(|v| Value::String(v.clone())).collect();
        mqtt_payload.insert("options".into(), Value::Array(values));
    }

    // Formatted field with unit
    if let Some(ref unit) = cfg.unit_of_measurement {
        if let Some(ref conv) = converted {
            if (conv.is_number() || conv.is_f64()) && !mqtt_payload.contains_key("formatted") {
                mqtt_payload.insert(
                    "formatted".into(),
                    Value::String(format!("{} {unit}", conv)),
                );
            }
        }
    }

    mqtt_payload
}

/// Encode an MQTT command payload into register byte sequence.
pub fn encode_command_payload(
    payload_cfg: &Option<PayloadConfig>,
    payload_raw: &str,
) -> Result<Vec<u8>> {
    let cfg = match payload_cfg {
        Some(c) => c,
        None => bail!("No payload configuration for encoding"),
    };

    let payload_type = cfg.payload_type.as_deref().unwrap_or("byte");
    let length = cfg.length.unwrap_or(1) as usize;
    let value = payload_raw.trim();

    match payload_type {
        "char" => {
            let mut data = value.as_bytes().to_vec();
            data.truncate(length);
            data.resize(length, 0);
            return Ok(data);
        }
        "date" => {
            let parts: Vec<&str> = value.split('-').collect();
            if parts.len() != 3 {
                bail!("expected YYYY-MM-DD");
            }
            let year: i32 = parts[0].parse()?;
            let month: u8 = parts[1].parse()?;
            let day: u8 = parts[2].parse()?;
            // Compute weekday (Mon=0) using Tomohiko Sakamoto's algorithm
            let weekday = day_of_week(year, month, day);
            let mut result = vec![weekday, day, month, (year - 2000).max(0) as u8];
            result.truncate(length);
            return Ok(result);
        }
        "time" => {
            let parts: Vec<&str> = value.split(':').collect();
            if parts.len() < 2 {
                bail!("expected HH:MM or HH:MM:SS");
            }
            let hour: u8 = parts[0].parse()?;
            let minute: u8 = parts[1].parse()?;
            let second: u8 = if parts.len() >= 3 {
                parts[2].parse()?
            } else {
                0
            };
            let mut result = vec![second, minute, hour];
            result.truncate(length);
            return Ok(result);
        }
        "enum" | "byte" | "word" => {
            // Try options lookup first
            if let Some(ref options) = cfg.options {
                let lower_map: HashMap<String, String> = options
                    .iter()
                    .map(|(k, v)| (v.to_lowercase(), k.clone()))
                    .collect();
                if let Some(hex_key) = lower_map.get(&value.to_lowercase()) {
                    let clean = hex_key.to_lowercase().replace("0x", "").replace(' ', "");
                    if let Ok(bytes) = hex::decode_padded(&clean) {
                        let mut result = bytes;
                        result.truncate(length);
                        result.resize(length, 0);
                        return Ok(result);
                    }
                }
            }

            // Try hex parsing
            let clean = value.to_lowercase().replace("0x", "").replace(' ', "");
            let padded = if clean.len() % 2 == 1 {
                format!("0{clean}")
            } else {
                clean
            };
            if let Ok(bytes) = hex_decode(&padded) {
                let mut result = bytes;
                result.truncate(length);
                result.resize(length, 0);
                return Ok(result);
            }
        }
        _ => {}
    }

    // Fallback: numeric parsing
    let number: f64 = value
        .parse()
        .map_err(|_| anyhow::anyhow!("could not parse numeric payload '{value}'"))?;

    let decimals = cfg.decimals.unwrap_or(0);
    let scaled = if decimals > 0 {
        number * 10_f64.powi(decimals)
    } else {
        number
    };

    let signed = cfg
        .signed
        .unwrap_or(matches!(payload_type, "int" | "float"));
    let int_value = scaled.round() as i64;

    if length > 8 {
        bail!("payload length {length} too large for numeric encoding");
    }
    let bits = length * 8;
    let (min_val, max_val) = if signed {
        if bits >= 64 {
            (i64::MIN, i64::MAX)
        } else {
            (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1)
        }
    } else {
        if bits >= 64 {
            (0i64, i64::MAX)
        } else {
            (0i64, (1i64 << bits) - 1)
        }
    };

    if int_value < min_val || int_value > max_val {
        bail!("value {int_value} out of range [{min_val}, {max_val}]");
    }

    let bytes = if signed {
        int_value.to_le_bytes()[..length].to_vec()
    } else {
        (int_value as u64).to_le_bytes()[..length].to_vec()
    };

    Ok(bytes)
}

/// Pad bytes to 4 bytes for integer conversion.
/// Names for the message code byte (registers 0x09, 0x0a, 0x88, 0x8b).
/// Table from novus300_Rs485 (BenPru), taken from the Paul manual.
fn message_code_name(code: u8) -> Option<&'static str> {
    Some(match code {
        0x00 => "No message",
        0x41 => "Filter change",
        0x81 => "Sensor 1 error",
        0x82 => "Sensor 2 error",
        0x83 => "Input error",
        0x84 => "Sensor 4 error",
        0x85 => "Supply air too cold",
        0x86 => "Intake air too cold",
        0x87 => "Fan 1 Hall sensor error",
        0x88 => "Fan 2 Hall sensor error",
        0x89 => "Bypass error",
        0xC0 => "Bus version incompatible",
        0xC1 => "Too many bus devices",
        0xC2 => "Fan slave missing",
        0xC3 => "Fan slave communication error",
        // 0xC4 / 0xC7 come from novus300_Rs485 (BenPru). The manual lists the
        // bus errors in the order bus version, too many devices, fan slave
        // missing, fan slave comm, defroster comm, heater comm, GHE flap comm,
        // general comm, heating, control unit (LED codes 91-99 and 26), which
        // would make 0xC4 the defroster and 0xC7 general. Unconfirmed.
        0xC4 => "Communication error",
        0xC5 => "Heater communication error",
        0xC6 => "Ground heat exchanger flap communication error",
        0xC7 => "Defroster communication error",
        0xC8 => "Heating does not switch off",
        0xC9 => "Control unit error",
        _ => return None,
    })
}

const TIME_PROGRAM_LEVELS: [&str; 4] = ["Off", "L1", "L2", "L3"];

fn clock(minute: usize) -> String {
    format!("{:02}:{:02}", minute / 60, minute % 60)
}

fn duration_short(minutes: usize) -> String {
    match (minutes / 60, minutes % 60) {
        (0, m) => format!("{m} min"),
        (h, 0) => format!("{h} h"),
        (h, m) => format!("{h} h {m:02}"),
    }
}

/// Decode an 8-byte time-program block.
/// Returns (full schedule with clock times, short per-level summary, slot levels).
fn decode_time_program(value_bytes: &[u8], start_minute: usize) -> (String, String, Vec<u8>) {
    let mut slots: Vec<u8> = Vec::new();
    for &byte in value_bytes {
        for bit_pair in (0..4).rev() {
            slots.push((byte >> (bit_pair * 2)) & 0x03);
        }
    }

    let mut parts: Vec<String> = Vec::new();
    let mut i = 0;
    while i < slots.len() {
        let level = slots[i];
        let mut j = i;
        while j < slots.len() && slots[j] == level {
            j += 1;
        }
        if level != 0 {
            parts.push(format!(
                "{}-{} {}",
                clock(start_minute + i * 15),
                clock(start_minute + j * 15),
                TIME_PROGRAM_LEVELS[level as usize]
            ));
        }
        i = j;
    }
    let schedule = if parts.is_empty() {
        "Off".to_string()
    } else {
        parts.join(", ")
    };

    let summary_parts: Vec<String> = (1..=3u8)
        .filter_map(|lvl| {
            let n = slots.iter().filter(|&&l| l == lvl).count();
            (n > 0).then(|| {
                format!(
                    "{} {}",
                    TIME_PROGRAM_LEVELS[lvl as usize],
                    duration_short(n * 15)
                )
            })
        })
        .collect();
    let summary = if summary_parts.is_empty() {
        "Off".to_string()
    } else {
        summary_parts.join(", ")
    };

    (schedule, summary, slots)
}

fn pad_to_4(bytes: &[u8], signed: bool) -> [u8; 4] {
    let mut result = if signed && !bytes.is_empty() && bytes[bytes.len() - 1] & 0x80 != 0 {
        [0xFF; 4]
    } else {
        [0; 4]
    };
    let len = bytes.len().min(4);
    result[..len].copy_from_slice(&bytes[..len]);
    result
}

/// Simple hex decode.
fn hex_decode(s: &str) -> Result<Vec<u8>> {
    let mut bytes = Vec::with_capacity(s.len() / 2);
    let chars: Vec<char> = s.chars().collect();
    if !chars.len().is_multiple_of(2) {
        bail!("odd-length hex string");
    }
    for chunk in chars.chunks(2) {
        let hi = hex_char(chunk[0])?;
        let lo = hex_char(chunk[1])?;
        bytes.push((hi << 4) | lo);
    }
    Ok(bytes)
}

fn hex_char(c: char) -> Result<u8> {
    match c {
        '0'..='9' => Ok(c as u8 - b'0'),
        'a'..='f' => Ok(c as u8 - b'a' + 10),
        'A'..='F' => Ok(c as u8 - b'A' + 10),
        _ => bail!("invalid hex character: {c}"),
    }
}

/// Helper module for hex decoding used in options lookup.
mod hex {
    pub fn decode_padded(s: &str) -> Result<Vec<u8>, String> {
        let padded = if s.len() % 2 == 1 {
            format!("0{s}")
        } else {
            s.to_string()
        };
        super::hex_decode(&padded).map_err(|e| e.to_string())
    }
}

/// Compute day of week (Monday=0, Sunday=6) for a given date.
/// Uses Tomohiko Sakamoto's algorithm. Returns 0 (Monday) for invalid `month`
/// values so callers don't panic on bad input from the MQTT side.
fn day_of_week(year: i32, month: u8, day: u8) -> u8 {
    if !(1..=12).contains(&month) {
        return 0;
    }
    let t = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let mut y = year;
    if month < 3 {
        y -= 1;
    }
    let dow = (y + y / 4 - y / 100 + y / 400 + t[(month - 1) as usize] + day as i32) % 7;
    // Sakamoto returns 0=Sunday, we need 0=Monday
    ((dow + 6) % 7) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cfg_class(class: &str, len: u32) -> Option<PayloadConfig> {
        let yaml = format!("length: {len}\ntype: byte\nclass: {class}\n");
        Some(serde_yaml_ng::from_str(&yaml).unwrap())
    }

    #[test]
    fn test_counter_days_are_16_bit() {
        let cfg: Option<PayloadConfig> =
            Some(serde_yaml_ng::from_str("length: 5\ntype: counter\n").unwrap());
        // 4 years, 315 days (0x013b), 17:30
        let payload = build_mqtt_payload(&cfg, &[0x1e, 0x11, 0x3b, 0x01, 0x04]);
        let expected = ((4 * 365 + 315) * 24 + 17) * 3600 + 30 * 60;
        assert_eq!(payload.get("converted").unwrap(), &json!(expected));
    }

    #[test]
    fn test_message_code_names() {
        let mut bytes = vec![0xC5];
        bytes.extend_from_slice(&[0x20; 15]);
        let p = build_mqtt_payload(&cfg_class("code", 16), &bytes);
        assert_eq!(p.get("converted").unwrap(), "Heater communication error");
        assert_eq!(p.get("code").unwrap(), "0xC5");
        let mut unknown = vec![0x80];
        unknown.extend_from_slice(b"Sensor DEFR    ");
        let p = build_mqtt_payload(&cfg_class("code", 16), &unknown);
        assert_eq!(p.get("converted").unwrap(), "0x80: Sensor DEFR");
        let mut none = vec![0x00];
        none.extend_from_slice(&[0x20; 15]);
        let p = build_mqtt_payload(&cfg_class("code", 16), &none);
        assert_eq!(p.get("converted").unwrap(), "No message");
    }

    #[test]
    fn test_air_path_bits() {
        let cases = [
            (0x0d, "Heat recovery", false),
            (0x25, "Bypass", true),
            (0x2d, "Bypass moving", true),
            (0x01, "Unknown", false),
        ];
        for (raw, path, bypass) in cases {
            let p = build_mqtt_payload(&cfg_class("air_path", 1), &[raw]);
            assert_eq!(p.get("converted").unwrap(), path, "raw 0x{raw:02x}");
            assert_eq!(p.get("bypass_open").unwrap(), &Value::Bool(bypass));
        }
    }

    #[test]
    fn test_time_program_clock_times_and_summary() {
        // 0x40 = 01 00 00 00 -> first quarter L1; 0xff = four quarters L3
        let bytes = [0x40, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xff];
        let (schedule, summary, slots) = decode_time_program(&bytes, 480);
        assert_eq!(schedule, "08:00-08:15 L1, 15:00-16:00 L3");
        assert_eq!(summary, "L1 15 min, L3 1 h");
        assert_eq!(slots.len(), 32);
        let (off, off_summary, _) = decode_time_program(&[0u8; 8], 960);
        assert_eq!(off, "Off");
        assert_eq!(off_summary, "Off");
        let (full, full_summary, _) = decode_time_program(&[0xffu8; 8], 960);
        assert_eq!(full, "16:00-24:00 L3");
        assert_eq!(full_summary, "L3 8 h");
    }

    #[test]
    fn test_build_mqtt_payload_byte() {
        let cfg = PayloadConfig {
            length: Some(1),
            payload_type: Some("byte".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        let payload = build_mqtt_payload(&Some(cfg), &[0x42]);
        assert_eq!(payload.get("hex").unwrap(), "42");
        assert_eq!(payload.get("converted").unwrap(), 0x42);
    }

    #[test]
    fn test_build_mqtt_payload_char() {
        let cfg = PayloadConfig {
            length: Some(5),
            payload_type: Some("char".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        let payload = build_mqtt_payload(&Some(cfg), b"hello");
        assert_eq!(
            payload.get("converted").unwrap(),
            &Value::String("hello".into())
        );
    }

    #[test]
    fn test_encode_command_byte() {
        let cfg = PayloadConfig {
            length: Some(1),
            payload_type: Some("byte".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        // "66" is valid hex, so for byte type it's decoded as 0x66
        let result = encode_command_payload(&Some(cfg), "66").unwrap();
        assert_eq!(result, vec![0x66]);
    }

    #[test]
    fn test_encode_decode_roundtrip_date() {
        let cfg = PayloadConfig {
            length: Some(4),
            payload_type: Some("date".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        let encoded = encode_command_payload(&Some(cfg.clone()), "2025-03-15").unwrap();
        let payload = build_mqtt_payload(&Some(cfg), &encoded);
        assert_eq!(
            payload.get("converted").unwrap(),
            &Value::String("2025-03-15".into())
        );
    }

    #[test]
    fn test_version_class() {
        let cfg = PayloadConfig {
            length: Some(3),
            payload_type: Some("byte".into()),
            class: Some("version".into()),
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        let payload = build_mqtt_payload(&Some(cfg), &[1, 7, 1]);
        assert_eq!(
            payload.get("converted").unwrap(),
            &Value::String("1.7.1".into())
        );
    }

    #[test]
    fn test_bool_class() {
        let cfg = PayloadConfig {
            length: Some(1),
            payload_type: Some("byte".into()),
            class: Some("bool".into()),
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        let on = build_mqtt_payload(&Some(cfg.clone()), &[1]);
        assert_eq!(on.get("converted").unwrap(), &Value::Bool(true));

        let off = build_mqtt_payload(&Some(cfg), &[0]);
        assert_eq!(off.get("converted").unwrap(), &Value::Bool(false));
    }

    #[test]
    fn test_build_mqtt_payload_signed_int() {
        let cfg = PayloadConfig {
            length: Some(2),
            payload_type: Some("int".into()),
            class: None,
            decimals: Some(1),
            signed: Some(true),
            unit_of_measurement: Some("°C".into()),
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        // -10.0°C = -100 as i16 = 0xFF9C in little-endian: [0x9C, 0xFF]
        let payload = build_mqtt_payload(&Some(cfg), &[0x9C, 0xFF]);
        let converted = payload.get("converted").unwrap().as_f64().unwrap();
        assert!((converted - (-10.0)).abs() < 0.01);
        assert!(payload
            .get("formatted")
            .unwrap()
            .as_str()
            .unwrap()
            .contains("°C"));
    }

    #[test]
    fn test_build_mqtt_payload_enum_options() {
        let mut options = HashMap::new();
        options.insert("06".into(), "Auto".into());
        options.insert("07".into(), "Level 1".into());
        let cfg = PayloadConfig {
            length: Some(1),
            payload_type: Some("byte".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: Some(options),
            command: None,
            extra: Default::default(),
        };
        let payload = build_mqtt_payload(&Some(cfg), &[0x06]);
        assert_eq!(payload.get("converted").unwrap(), "Auto");
        // Should include available options
        assert!(payload.get("options").is_some());
        let opts = payload.get("options").unwrap().as_array().unwrap();
        assert_eq!(opts.len(), 2);
    }

    #[test]
    fn test_build_mqtt_payload_code_class() {
        let cfg = PayloadConfig {
            length: Some(16),
            payload_type: Some("byte".into()),
            class: Some("code".into()),
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        // 0xC7 + "Touch TFT 1    "
        let mut data = vec![0xC7];
        data.extend_from_slice(b"Touch TFT 1    ");
        let payload = build_mqtt_payload(&Some(cfg), &data);
        let converted = payload.get("converted").unwrap().as_str().unwrap();
        assert_eq!(converted, "Defroster communication error: Touch TFT 1");
        assert_eq!(payload.get("code").unwrap(), "0xC7");
    }

    #[test]
    fn test_build_mqtt_payload_time() {
        let cfg = PayloadConfig {
            length: Some(3),
            payload_type: Some("time".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        // [second=45, minute=30, hour=21]
        let payload = build_mqtt_payload(&Some(cfg), &[0x2D, 0x1E, 0x15]);
        assert_eq!(payload.get("converted").unwrap(), "21:30:45");
    }

    #[test]
    fn test_build_mqtt_payload_empty_bytes() {
        // No config = just hex
        let payload = build_mqtt_payload(&None, &[0xAB, 0xCD]);
        assert_eq!(payload.get("hex").unwrap(), "ab cd");
        assert!(payload.get("converted").is_none());
    }

    #[test]
    fn test_encode_command_enum_reverse_lookup() {
        let mut options = HashMap::new();
        options.insert("06".into(), "Auto".into());
        let cfg = PayloadConfig {
            length: Some(1),
            payload_type: Some("byte".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: Some(options),
            command: None,
            extra: Default::default(),
        };
        let result = encode_command_payload(&Some(cfg), "Auto").unwrap();
        assert_eq!(result, vec![0x06]);
    }

    #[test]
    fn test_encode_command_signed_negative() {
        let cfg = PayloadConfig {
            length: Some(2),
            payload_type: Some("int".into()),
            class: None,
            decimals: Some(1),
            signed: Some(true),
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        let result = encode_command_payload(&Some(cfg), "-2.0").unwrap();
        // -2.0 * 10 = -20 = 0xFFEC in LE: [0xEC, 0xFF]
        assert_eq!(result, vec![0xEC, 0xFF]);
    }

    #[test]
    fn test_encode_command_range_validation() {
        let cfg = PayloadConfig {
            length: Some(1),
            payload_type: Some("int".into()),
            class: None,
            decimals: None,
            signed: None,
            unit_of_measurement: None,
            min: None,
            max: None,
            step: None,
            options: None,
            command: None,
            extra: Default::default(),
        };
        // 256 doesn't fit in 1 byte (signed range: -128 to 127)
        assert!(encode_command_payload(&Some(cfg.clone()), "256").is_err());
        // -200 doesn't fit in 1 signed byte
        assert!(encode_command_payload(&Some(cfg), "-200").is_err());
    }

    #[test]
    fn test_pad_to_4_signed_extension() {
        // Negative 1-byte value should sign-extend
        let result = pad_to_4(&[0xF6], true); // -10 as i8
        assert_eq!(result, [0xF6, 0xFF, 0xFF, 0xFF]);
        let val = i32::from_le_bytes(result);
        assert_eq!(val, -10);
    }

    #[test]
    fn test_pad_to_4_unsigned() {
        let result = pad_to_4(&[0xF6], false);
        assert_eq!(result, [0xF6, 0x00, 0x00, 0x00]);
        let val = u32::from_le_bytes(result);
        assert_eq!(val, 246);
    }

    #[test]
    fn test_day_of_week() {
        // 2026-04-15 is a Wednesday = 2 (Monday=0)
        assert_eq!(day_of_week(2026, 4, 15), 2);
        // 2025-01-01 is a Wednesday = 2
        assert_eq!(day_of_week(2025, 1, 1), 2);
    }
}
