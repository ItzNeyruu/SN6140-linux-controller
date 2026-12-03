use std::env;
use std::fs;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{compiler_fence, Ordering};
use std::thread;
use std::time::Duration;

/// Wrapper that automatically zeroizes password bytes in memory on drop.
pub struct SecretPassword(String);

impl SecretPassword {
    pub fn new(raw: String) -> Self {
        Self(raw)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl Drop for SecretPassword {
    fn drop(&mut self) {
        zeroize_string(&mut self.0);
    }
}

/// Overwrites a String's UTF-8 buffer with zeros and clears it.
pub fn zeroize_string(s: &mut String) {
    // SAFETY: Replacing every byte with 0x00 keeps the buffer valid UTF-8.
    unsafe {
        s.as_bytes_mut().fill(0);
    }
    compiler_fence(Ordering::SeqCst);
    s.clear();
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleRate {
    Khz48,
    Khz96,
    Khz192,
}

impl SampleRate {
    pub const ALL: [SampleRate; 3] = [SampleRate::Khz48, SampleRate::Khz96, SampleRate::Khz192];

    pub fn hz(self) -> u32 {
        match self {
            SampleRate::Khz48 => 48_000,
            SampleRate::Khz96 => 96_000,
            SampleRate::Khz192 => 192_000,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SampleRate::Khz48 => "48 kHz",
            SampleRate::Khz96 => "96 kHz",
            SampleRate::Khz192 => "192 kHz",
        }
    }

    pub fn force_quantum(self) -> u32 {
        match self {
            SampleRate::Khz48 => 0,
            SampleRate::Khz96 | SampleRate::Khz192 => 1024,
        }
    }

    pub fn boot_min_quantum(self) -> u32 {
        match self {
            SampleRate::Khz48 => 32,
            SampleRate::Khz96 | SampleRate::Khz192 => 1024,
        }
    }

    pub fn from_hz(hz: u32) -> Option<Self> {
        match hz {
            48_000 => Some(SampleRate::Khz48),
            96_000 => Some(SampleRate::Khz96),
            192_000 => Some(SampleRate::Khz192),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BitDepth {
    Bit16,
    Bit24,
}

impl BitDepth {
    pub const ALL: [BitDepth; 2] = [BitDepth::Bit16, BitDepth::Bit24];

    pub fn label(self) -> &'static str {
        match self {
            BitDepth::Bit16 => "16-bit",
            BitDepth::Bit24 => "24-bit",
        }
    }

    pub fn spa_format(self) -> &'static str {
        match self {
            BitDepth::Bit16 => "S16LE",
            BitDepth::Bit24 => "S32LE",
        }
    }

    pub fn from_spa_format(fmt: &str) -> Option<Self> {
        match fmt.trim().to_ascii_uppercase().as_str() {
            "S16LE" | "S16_LE" => Some(BitDepth::Bit16),
            "S32LE" | "S32_LE" | "S24LE" | "S24_LE" | "S24_3LE" => Some(BitDepth::Bit24),
            _ => None,
        }
    }
}

/// Complete staged/applied SN6140 audio configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioConfig {
    pub rate: SampleRate,
    pub depth: BitDepth,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            rate: SampleRate::Khz48,
            depth: BitDepth::Bit24,
        }
    }
}

impl AudioConfig {
    pub fn reset_default() -> Self {
        Self::default()
    }
}

#[derive(Debug)]
pub enum ApplyOutcome {
    Success(String),
    AuthFailed,
    Failed(String),
}

fn config_base_dir() -> Result<PathBuf, String> {
    if let Some(xdg) = env::var_os("XDG_CONFIG_HOME") {
        if !xdg.is_empty() {
            return Ok(PathBuf::from(xdg));
        }
    }
    let home = env::var_os("HOME")
        .ok_or_else(|| "Neither XDG_CONFIG_HOME nor HOME is set".to_string())?;
    Ok(PathBuf::from(home).join(".config"))
}

pub fn wireplumber_format_conf_path() -> Result<PathBuf, String> {
    Ok(config_base_dir()?
        .join("wireplumber")
        .join("wireplumber.conf.d")
        .join("51-sn6140-format.conf"))
}

pub fn pipewire_clock_conf_path() -> Result<PathBuf, String> {
    Ok(config_base_dir()?
        .join("pipewire")
        .join("pipewire.conf.d")
        .join("10-sn6140-clock.conf"))
}

pub fn has_boot_default_conf() -> bool {
    pipewire_clock_conf_path()
        .map(|p| p.exists())
        .unwrap_or(false)
}

fn run_cmd(program: &str, args: &[&str]) -> Result<(), String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|e| format!("Failed to launch `{program}`: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() {
            stderr
        } else if !stdout.is_empty() {
            stdout
        } else {
            format!("exit status {}", output.status)
        };
        Err(format!("`{program} {}` failed: {detail}", args.join(" ")))
    }
}

/// Strictly validates the user's password via `sudo -S -k -v`.
fn validate_sudo_password(password: &SecretPassword) -> Result<bool, String> {
    let mut child = Command::new("sudo")
        .args(["-S", "-k", "-v"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("Failed to launch `sudo`: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(password.as_str().as_bytes());
        let _ = stdin.write_all(b"\n");
        let _ = stdin.flush();
    }

    let status = child
        .wait()
        .map_err(|e| format!("Failed waiting for `sudo`: {e}"))?;

    Ok(status.success())
}

fn sudo_cached() -> bool {
    Command::new("sudo")
        .args(["-n", "true"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn sudo_mkdir_p(dirs: &[&str], password: &SecretPassword) -> Result<(), String> {
    let mut args = vec!["-S", "-p", "", "mkdir", "-p"];
    args.extend_from_slice(dirs);

    let mut child = Command::new("sudo")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch `sudo mkdir`: {e}"))?;

    if !sudo_cached() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(password.as_str().as_bytes());
            let _ = stdin.write_all(b"\n");
            let _ = stdin.flush();
        }
    } else {
        drop(child.stdin.take());
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed waiting for `sudo mkdir`: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!("`sudo mkdir -p` failed: {stderr}"))
    }
}

/// Persists a system-wide config file using `sudo -S tee <path>`.
fn sudo_write_file(path: &str, content: &str, password: &SecretPassword) -> Result<(), String> {
    let cached = sudo_cached();
    let args: Vec<&str> = if cached {
        vec!["-S", "-p", "", "tee", path]
    } else {
        vec!["-S", "-k", "-p", "", "tee", path]
    };

    let mut child = Command::new("sudo")
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to launch `sudo tee {path}`: {e}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        if !cached {
            stdin
                .write_all(password.as_str().as_bytes())
                .and_then(|()| stdin.write_all(b"\n"))
                .map_err(|e| format!("Failed writing password to `sudo tee`: {e}"))?;
        }
        stdin
            .write_all(content.as_bytes())
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("Failed writing content to `sudo tee {path}`: {e}"))?;
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed waiting for `sudo tee {path}`: {e}"))?;

    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(format!("`sudo -S tee {path}` failed: {stderr}"))
    }
}

fn render_clock_conf(rate: SampleRate) -> String {
    let rate_hz = rate.hz();
    let min_quantum = rate.boot_min_quantum();
    format!(
        "context.properties = {{\n    default.clock.rate          = {rate_hz}\n    default.clock.allowed-rates = [ 48000 96000 192000 ]\n    default.clock.force-rate    = {rate_hz}\n    default.clock.min-quantum   = {min_quantum}\n}}\n"
    )
}

fn render_wireplumber_format_conf(node_name: &str, depth: BitDepth, rate: SampleRate) -> String {
    let spa_fmt = depth.spa_format();
    let rate_hz = rate.hz();
    format!(
        "monitor.alsa.rules = [\n  {{\n    matches = [\n      {{\n        node.name = \"{node_name}\"\n      }}\n    ]\n    actions = {{\n      update-props = {{\n        audio.format = \"{spa_fmt}\"\n        audio.rate   = {rate_hz}\n      }}\n    }}\n  }}\n]\n"
    )
}

/// Checks if `easyeffects` is running; if so, quits it cleanly and respawns it detached.
fn refresh_easyeffects_if_running() -> bool {
    let running = Command::new("pgrep")
        .args(["-x", "easyeffects"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if !running {
        return false;
    }

    let _ = Command::new("easyeffects")
        .arg("-q")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();

    thread::sleep(Duration::from_millis(500));

    let _ = Command::new("easyeffects")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();

    true
}

/// Authenticates with `sudo -S -k -v` and applies all staged SN6140 audio settings.
pub fn authenticate_and_apply(
    node_name: &str,
    config: &AudioConfig,
    password: SecretPassword,
) -> ApplyOutcome {
    match validate_sudo_password(&password) {
        Ok(true) => {}
        Ok(false) => return ApplyOutcome::AuthFailed,
        Err(e) => return ApplyOutcome::Failed(e),
    }

    let result = apply_all_authenticated(node_name, config, &password);

    // Clear sudo credential cache and drop/zeroize password immediately.
    let _ = Command::new("sudo")
        .arg("-k")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    drop(password);

    match result {
        Ok(msg) => ApplyOutcome::Success(msg),
        Err(e) => ApplyOutcome::Failed(e),
    }
}

fn apply_all_authenticated(
    node_name: &str,
    config: &AudioConfig,
    password: &SecretPassword,
) -> Result<String, String> {
    // 1. Update PipeWire runtime metadata instantaneously.
    let rate_str = config.rate.hz().to_string();
    let quantum_str = config.rate.force_quantum().to_string();
    run_cmd(
        "pw-metadata",
        &["-n", "settings", "0", "clock.force-rate", &rate_str],
    )?;
    run_cmd(
        "pw-metadata",
        &["-n", "settings", "0", "clock.force-quantum", &quantum_str],
    )?;

    // 2. Write user configs and persist system-wide configs (/etc/... via `sudo -S tee`).
    let clock_content = render_clock_conf(config.rate);
    let wp_content = render_wireplumber_format_conf(node_name, config.depth, config.rate);

    let user_clock_path = pipewire_clock_conf_path()?;
    if let Some(parent) = user_clock_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&user_clock_path, &clock_content)
        .map_err(|e| format!("Failed to write {}: {e}", user_clock_path.display()))?;

    let user_wp_path = wireplumber_format_conf_path()?;
    if let Some(parent) = user_wp_path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create {}: {e}", parent.display()))?;
    }
    fs::write(&user_wp_path, &wp_content)
        .map_err(|e| format!("Failed to write {}: {e}", user_wp_path.display()))?;

    sudo_mkdir_p(
        &[
            "/etc/pipewire/pipewire.conf.d",
            "/etc/wireplumber/wireplumber.conf.d",
        ],
        password,
    )?;
    sudo_write_file(
        "/etc/pipewire/pipewire.conf.d/10-sn6140-clock.conf",
        &clock_content,
        password,
    )?;
    sudo_write_file(
        "/etc/wireplumber/wireplumber.conf.d/51-sn6140-format.conf",
        &wp_content,
        password,
    )?;

    // 3. Restart WirePlumber.
    run_cmd("systemctl", &["--user", "restart", "wireplumber"])?;

    // 4. Refresh EasyEffects if running so it syncs to the new sample rate.
    let ee_restarted = refresh_easyeffects_if_running();
    let ee_note = if ee_restarted {
        " • EasyEffects refreshed"
    } else {
        ""
    };

    Ok(format!(
        "Applied {} / {} ({}){ee_note}",
        config.rate.label(),
        config.depth.label(),
        config.depth.spa_format()
    ))
}
