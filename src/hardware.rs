use std::fs;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::control::{BitDepth, SampleRate};

#[derive(Debug, Clone)]
pub struct Sn6140Device {
    pub card_index: u32,
    pub codec_name: String,
    pub node_name: String,
    pub initial_rate: Option<SampleRate>,
    pub initial_bit_depth: Option<BitDepth>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HardwareState {
    Active {
        format_raw: String,
        bit_label: String,
        rate_hz: u32,
    },
    Idle,
    Unavailable(String),
}

impl HardwareState {
    pub fn display_text(&self) -> String {
        match self {
            HardwareState::Active {
                format_raw,
                bit_label,
                rate_hz,
            } => format!("Hardware: {bit_label} ({format_raw}) @ {rate_hz} Hz"),
            HardwareState::Idle => "Hardware: Idle (Stream Closed)".to_string(),
            HardwareState::Unavailable(reason) => format!("Hardware: {reason}"),
        }
    }

    pub fn is_active(&self) -> bool {
        matches!(self, HardwareState::Active { .. })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphTelemetry {
    pub active_rate: Option<SampleRate>,
    pub force_rate_raw: Option<u32>,
    pub clock_rate_raw: Option<u32>,
    pub force_quantum: Option<u32>,
}

/// Scans `/proc/asound/card*/codec#*` to locate the SN6140 codec and resolves its PipeWire sink.
pub fn discover_sn6140() -> Result<Sn6140Device, String> {
    let (card_index, codec_name) = find_sn6140_alsa_card()?;
    let (node_name, node_rate, node_depth) = resolve_pipewire_sink(card_index)?;

    let graph = read_pipewire_graph_state().ok();
    let initial_rate = graph
        .as_ref()
        .and_then(|g| g.active_rate)
        .or(node_rate);

    Ok(Sn6140Device {
        card_index,
        codec_name,
        node_name,
        initial_rate,
        initial_bit_depth: node_depth,
    })
}

fn find_sn6140_alsa_card() -> Result<(u32, String), String> {
    let asound_dir = Path::new("/proc/asound");
    let entries = fs::read_dir(asound_dir)
        .map_err(|e| format!("Failed to read /proc/asound: {e}"))?;

    let mut card_dirs: Vec<(u32, std::path::PathBuf)> = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Some(num_str) = name_str.strip_prefix("card") {
            if let Ok(idx) = num_str.parse::<u32>() {
                card_dirs.push((idx, entry.path()));
            }
        }
    }
    card_dirs.sort_by_key(|(idx, _)| *idx);

    for (card_idx, card_path) in card_dirs {
        let Ok(card_entries) = fs::read_dir(&card_path) else {
            continue;
        };
        for file_entry in card_entries.flatten() {
            let fname = file_entry.file_name();
            let fname_str = fname.to_string_lossy();
            if !fname_str.starts_with("codec#") {
                continue;
            }
            if let Ok(content) = fs::read_to_string(file_entry.path()) {
                for line in content.lines().take(8) {
                    if let Some(codec_val) = line.strip_prefix("Codec:") {
                        let codec_trimmed = codec_val.trim();
                        if codec_trimmed.to_ascii_uppercase().contains("SN6140") {
                            return Ok((card_idx, codec_trimmed.to_string()));
                        }
                    }
                }
            }
        }
    }

    Err("SN6140 audio codec not detected in /proc/asound/card*/codec#*.".to_string())
}

fn resolve_pipewire_sink(
    card_index: u32,
) -> Result<(String, Option<SampleRate>, Option<BitDepth>), String> {
    if let Ok(resolved) = resolve_via_pw_dump(card_index) {
        return Ok(resolved);
    }

    // Fallback to `pactl list short sinks` if `pw-dump` failed or returned no matching sink.
    resolve_via_pactl()
}

fn resolve_via_pw_dump(
    card_index: u32,
) -> Result<(String, Option<SampleRate>, Option<BitDepth>), String> {
    let output = Command::new("pw-dump")
        .output()
        .map_err(|e| format!("Failed to execute pw-dump: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("pw-dump failed: {}", stderr.trim()));
    }

    let objects: Vec<Value> = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("Failed to parse pw-dump JSON: {e}"))?;

    let mut fallback_match: Option<(String, Option<SampleRate>, Option<BitDepth>)> = None;

    for obj in objects {
        if obj.get("type").and_then(Value::as_str) != Some("PipeWire:Interface:Node") {
            continue;
        }
        let Some(props) = obj.get("info").and_then(|i| i.get("props")) else {
            continue;
        };

        if props.get("media.class").and_then(Value::as_str) != Some("Audio/Sink") {
            continue;
        }

        let alsa_card = props
            .get("alsa.card")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())));

        if alsa_card != Some(u64::from(card_index)) {
            continue;
        }

        let Some(node_name) = props.get("node.name").and_then(Value::as_str) else {
            continue;
        };

        let rate = props
            .get("audio.rate")
            .and_then(|v| v.as_u64().or_else(|| v.as_str().and_then(|s| s.parse().ok())))
            .and_then(|r| SampleRate::from_hz(r as u32));

        let depth = props
            .get("audio.format")
            .and_then(Value::as_str)
            .and_then(BitDepth::from_spa_format);

        if node_name.contains("analog-stereo") {
            return Ok((node_name.to_string(), rate, depth));
        }

        if fallback_match.is_none() {
            fallback_match = Some((node_name.to_string(), rate, depth));
        }
    }

    fallback_match.ok_or_else(|| {
        format!("No PipeWire Audio/Sink found for SN6140 (ALSA card {card_index}).")
    })
}

fn resolve_via_pactl() -> Result<(String, Option<SampleRate>, Option<BitDepth>), String> {
    let output = Command::new("pactl")
        .args(["list", "short", "sinks"])
        .output()
        .map_err(|e| format!("Failed to execute pactl: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("pactl failed: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 2 {
            let name = cols[1];
            if name.starts_with("alsa_output.") && name.contains("analog-stereo") {
                let mut depth = None;
                let mut rate = None;
                for token in &cols[2..] {
                    if token.eq_ignore_ascii_case("s32le") {
                        depth = Some(BitDepth::Bit24);
                    } else if token.eq_ignore_ascii_case("s16le") {
                        depth = Some(BitDepth::Bit16);
                    } else if let Some(hz_str) = token.strip_suffix("Hz") {
                        if let Ok(hz) = hz_str.parse::<u32>() {
                            rate = SampleRate::from_hz(hz);
                        }
                    }
                }
                return Ok((name.to_string(), rate, depth));
            }
        }
    }

    Err("Could not resolve SN6140 analog stereo sink via pw-dump or pactl.".to_string())
}

/// Polls `/proc/asound/card<N>/pcm*p/sub0/hw_params` for the real ALSA hardware negotiation state.
pub fn poll_hw_params(card_index: u32) -> HardwareState {
    let card_dir = format!("/proc/asound/card{card_index}");
    let entries = match fs::read_dir(&card_dir) {
        Ok(e) => e,
        Err(err) => return HardwareState::Unavailable(format!("Cannot read {card_dir}: {err}")),
    };

    let mut pcm_dirs: Vec<std::path::PathBuf> = entries
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let s = name.to_string_lossy();
            if s.starts_with("pcm") && s.ends_with('p') {
                Some(e.path())
            } else {
                None
            }
        })
        .collect();
    pcm_dirs.sort();

    if pcm_dirs.is_empty() {
        return HardwareState::Unavailable("No playback PCM found".to_string());
    }

    for pcm_dir in pcm_dirs {
        let hw_params_path = pcm_dir.join("sub0/hw_params");
        let Ok(content) = fs::read_to_string(&hw_params_path) else {
            continue;
        };

        let trimmed = content.trim();
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("closed") {
            continue;
        }

        let mut format_raw: Option<String> = None;
        let mut rate_hz: Option<u32> = None;

        for line in trimmed.lines() {
            if let Some(val) = line.strip_prefix("format:") {
                format_raw = Some(val.trim().to_string());
            } else if let Some(val) = line.strip_prefix("rate:") {
                // Example: "192000 (192000/1)"
                if let Some(first_token) = val.split_whitespace().next() {
                    if let Ok(hz) = first_token.parse::<u32>() {
                        rate_hz = Some(hz);
                    }
                }
            }
        }

        if let (Some(fmt), Some(hz)) = (format_raw, rate_hz) {
            let bit_label = match fmt.as_str() {
                "S32_LE" | "S32_BE" => "24-bit",
                "S24_LE" | "S24_3LE" | "S24_BE" => "24-bit",
                "S16_LE" | "S16_BE" => "16-bit",
                other => other,
            }
            .to_string();

            return HardwareState::Active {
                format_raw: fmt,
                bit_label,
                rate_hz: hz,
            };
        }
    }

    HardwareState::Idle
}

/// Reads current PipeWire clock metadata via `pw-metadata -n settings`.
pub fn read_pipewire_graph_state() -> Result<GraphTelemetry, String> {
    let output = Command::new("pw-metadata")
        .args(["-n", "settings"])
        .output()
        .map_err(|e| format!("Failed to run pw-metadata: {e}"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!("pw-metadata failed: {}", stderr.trim()));
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut force_rate_raw: Option<u32> = None;
    let mut clock_rate_raw: Option<u32> = None;
    let mut force_quantum: Option<u32> = None;

    for line in stdout.lines() {
        let Some(key) = extract_quoted_field(line, "key:'") else {
            continue;
        };
        let Some(value) = extract_quoted_field(line, "value:'") else {
            continue;
        };

        match key {
            "clock.force-rate" => force_rate_raw = value.parse::<u32>().ok(),
            "clock.rate" => clock_rate_raw = value.parse::<u32>().ok(),
            "clock.force-quantum" => force_quantum = value.parse::<u32>().ok(),
            _ => {}
        }
    }

    let effective_hz = match force_rate_raw {
        Some(r) if r > 0 => Some(r),
        _ => clock_rate_raw,
    };

    Ok(GraphTelemetry {
        active_rate: effective_hz.and_then(SampleRate::from_hz),
        force_rate_raw,
        clock_rate_raw,
        force_quantum,
    })
}

fn extract_quoted_field<'a>(line: &'a str, prefix: &str) -> Option<&'a str> {
    let start = line.find(prefix)? + prefix.len();
    let rest = &line[start..];
    let end = rest.find('\'')?;
    Some(&rest[..end])
}
