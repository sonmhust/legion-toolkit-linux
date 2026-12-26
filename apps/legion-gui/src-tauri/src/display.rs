use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

pub const DISPLAY_SCALE_MIN_PERCENT: u16 = 50;
pub const DISPLAY_SCALE_MAX_PERCENT: u16 = 300;
const SYS_BACKLIGHT_ROOT: &str = "/sys/class/backlight";
const PREFERRED_BACKLIGHTS: &[&str] = &["intel_backlight", "nvidia_wmi_ec_backlight"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DisplaySettings {
    pub brightness_percent: u8,
    pub width: u32,
    pub height: u32,
    pub scale_percent: u16,
    pub refresh_hz: u32,
}

impl Default for DisplaySettings {
    fn default() -> Self {
        Self {
            brightness_percent: 80,
            width: 2560,
            height: 1600,
            scale_percent: 150,
            refresh_hz: 165,
        }
    }
}

pub trait DisplayBackend: Send + Sync {
    fn current_refresh_hz(&self) -> Result<u32, String>;
    fn set_refresh_hz(&self, hz: u32) -> Result<(), String>;
    fn current_display_settings(&self) -> Result<DisplaySettings, String>;
    fn set_brightness(&self, percent: u8) -> Result<(), String>;
    fn set_resolution(&self, width: u32, height: u32) -> Result<(), String>;
    fn set_scale(&self, percent: u16) -> Result<(), String>;
    fn turn_off_display(&self) -> Result<(), String>;
    fn set_audio_mute(&self, muted: bool) -> Result<(), String>;
}

#[derive(Debug, Clone)]
struct MockDisplayState {
    settings: DisplaySettings,
    audio_muted: bool,
    display_off_count: u32,
}

pub struct MockDisplay {
    state: Mutex<MockDisplayState>,
}

impl Default for MockDisplay {
    fn default() -> Self {
        Self::new()
    }
}

impl MockDisplay {
    pub fn new() -> Self {
        Self {
            state: Mutex::new(MockDisplayState {
                settings: DisplaySettings::default(),
                audio_muted: false,
                display_off_count: 0,
            }),
        }
    }

    #[cfg(test)]
    pub fn is_audio_muted(&self) -> bool {
        self.state
            .lock()
            .expect("mock display lock poisoned")
            .audio_muted
    }

    #[cfg(test)]
    pub fn display_off_count(&self) -> u32 {
        self.state
            .lock()
            .expect("mock display lock poisoned")
            .display_off_count
    }
}

impl DisplayBackend for MockDisplay {
    fn current_refresh_hz(&self) -> Result<u32, String> {
        let guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        Ok(guard.settings.refresh_hz)
    }

    fn set_refresh_hz(&self, hz: u32) -> Result<(), String> {
        if hz == 0 {
            return Err("refresh rate must be greater than 0 Hz".to_string());
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        let prev = guard.settings.refresh_hz;
        guard.settings.refresh_hz = hz;
        eprintln!("[MockDisplay] refresh rate: {prev} Hz -> {hz} Hz");
        Ok(())
    }

    fn current_display_settings(&self) -> Result<DisplaySettings, String> {
        let guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        Ok(guard.settings.clone())
    }

    fn set_brightness(&self, percent: u8) -> Result<(), String> {
        if percent > 100 {
            return Err(format!(
                "brightness must be between 0 and 100%, got {percent}%"
            ));
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        let prev = guard.settings.brightness_percent;
        guard.settings.brightness_percent = percent;
        eprintln!("[MockDisplay] brightness: {prev}% -> {percent}%");
        Ok(())
    }

    fn set_resolution(&self, width: u32, height: u32) -> Result<(), String> {
        if width == 0 || height == 0 {
            return Err(format!(
                "resolution dimensions must be greater than 0, got {width}x{height}"
            ));
        }
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        let prev_w = guard.settings.width;
        let prev_h = guard.settings.height;
        guard.settings.width = width;
        guard.settings.height = height;
        eprintln!("[MockDisplay] resolution: {prev_w}x{prev_h} -> {width}x{height}");
        Ok(())
    }

    fn set_scale(&self, percent: u16) -> Result<(), String> {
        validate_scale_percent(percent)?;
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        let prev = guard.settings.scale_percent;
        guard.settings.scale_percent = percent;
        eprintln!("[MockDisplay] scale: {prev}% -> {percent}%");
        Ok(())
    }

    fn turn_off_display(&self) -> Result<(), String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        guard.display_off_count = guard.display_off_count.saturating_add(1);
        eprintln!("[MockDisplay] turn off display (DPMS off)");
        Ok(())
    }

    fn set_audio_mute(&self, muted: bool) -> Result<(), String> {
        let mut guard = self
            .state
            .lock()
            .map_err(|_| "mock display lock poisoned".to_string())?;
        let prev = guard.audio_muted;
        guard.audio_muted = muted;
        eprintln!("[MockDisplay] audio mute: {prev} -> {muted}");
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct XrandrMode {
    pub width: u32,
    pub height: u32,
    pub rates: Vec<f32>,
    pub active_rate: Option<f32>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct XrandrOutput {
    pub name: String,
    pub connected: bool,
    pub primary: bool,
    pub modes: Vec<XrandrMode>,
}

pub(crate) fn parse_xrandr_query(output: &str) -> Vec<XrandrOutput> {
    let mut outputs: Vec<XrandrOutput> = Vec::new();

    for line in output.lines() {
        if line.trim().is_empty() || line.starts_with("Screen ") {
            continue;
        }

        let is_indented = line.starts_with(char::is_whitespace);
        if !is_indented {
            let mut parts = line.split_whitespace();
            let Some(name) = parts.next() else {
                continue;
            };
            let Some(status) = parts.next() else {
                continue;
            };
            if status != "connected" && status != "disconnected" {
                continue;
            }
            let connected = status == "connected";
            let primary = parts.any(|tok| tok == "primary");
            outputs.push(XrandrOutput {
                name: name.to_string(),
                connected,
                primary,
                modes: Vec::new(),
            });
            continue;
        }

        let Some(current) = outputs.last_mut() else {
            continue;
        };

        let mut parts = line.split_whitespace();
        let Some(res_token) = parts.next() else {
            continue;
        };
        let Some((width, height)) = parse_resolution_token(res_token) else {
            continue;
        };

        let mut parsed_rates = Vec::new();
        let mut active_rate = None;

        for token in parts {
            let is_active = token.contains('*');
            let cleaned = token.trim_end_matches(['*', '+']);
            if cleaned.is_empty() {
                continue;
            }
            if let Ok(rate) = cleaned.parse::<f32>() {
                if rate.is_finite() && rate > 0.0 {
                    parsed_rates.push(rate);
                    if is_active {
                        active_rate = Some(rate);
                    }
                }
            }
        }

        if parsed_rates.is_empty() {
            continue;
        }

        if let Some(existing) = current
            .modes
            .iter_mut()
            .find(|mode| mode.width == width && mode.height == height)
        {
            existing.rates.extend(parsed_rates);
            if active_rate.is_some() {
                existing.active_rate = active_rate;
            }
        } else {
            current.modes.push(XrandrMode {
                width,
                height,
                rates: parsed_rates,
                active_rate,
            });
        }
    }

    outputs
}

fn parse_resolution_token(token: &str) -> Option<(u32, u32)> {
    let (w_str, h_str) = token.split_once('x')?;
    let width = w_str.parse::<u32>().ok()?;
    let height = h_str.parse::<u32>().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    Some((width, height))
}

pub(crate) fn select_internal_panel(outputs: &[XrandrOutput]) -> Option<&XrandrOutput> {
    outputs
        .iter()
        .find(|o| o.connected && o.primary && is_edp_output(&o.name))
        .or_else(|| outputs.iter().find(|o| o.connected && is_edp_output(&o.name)))
        .or_else(|| outputs.iter().find(|o| o.connected && o.primary))
        .or_else(|| outputs.iter().find(|o| o.connected))
}

fn is_edp_output(name: &str) -> bool {
    name.starts_with("eDP-") || name.starts_with("eDP")
}

pub(crate) fn active_mode(output: &XrandrOutput) -> Option<(&XrandrMode, f32)> {
    output
        .modes
        .iter()
        .find_map(|mode| mode.active_rate.map(|rate| (mode, rate)))
}

pub(crate) fn find_matching_rate(mode: &XrandrMode, requested_hz: u32) -> Option<f32> {
    let target = requested_hz as f32;
    mode.rates
        .iter()
        .copied()
        .filter(|rate| (rate - target).abs() <= 1.5)
        .min_by(|a, b| {
            (a - target)
                .abs()
                .partial_cmp(&(b - target).abs())
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

pub(crate) fn select_backlight_device(root: &Path) -> Option<PathBuf> {
    for preferred in PREFERRED_BACKLIGHTS {
        let candidate = root.join(preferred);
        if candidate.join("brightness").is_file() && candidate.join("max_brightness").is_file() {
            return Some(candidate);
        }
    }

    let entries = std::fs::read_dir(root).ok()?;
    let mut candidates: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| path.join("brightness").is_file() && path.join("max_brightness").is_file())
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

pub(crate) fn brightness_raw_to_percent(raw: u64, max: u64) -> Result<u8, String> {
    if max == 0 {
        return Err("backlight max_brightness is 0".to_string());
    }
    let clamped = raw.min(max);
    let pct = ((clamped as f64 * 100.0) / (max as f64)).round();
    Ok(pct.clamp(0.0, 100.0) as u8)
}

pub(crate) fn brightness_percent_to_raw(percent: u8, max: u64) -> Result<u64, String> {
    if percent > 100 {
        return Err(format!(
            "brightness must be between 0 and 100%, got {percent}%"
        ));
    }
    if max == 0 {
        return Err("backlight max_brightness is 0".to_string());
    }
    let raw = ((f64::from(percent) / 100.0) * (max as f64)).round() as u64;
    let clamped = raw.min(max);
    if percent > 0 && clamped == 0 {
        Ok(1)
    } else {
        Ok(clamped)
    }
}

pub(crate) fn read_brightness_from_dir(root: &Path) -> Result<u8, String> {
    let dev = select_backlight_device(root)
        .ok_or_else(|| format!("no backlight device found under {}", root.display()))?;
    let raw_str = std::fs::read_to_string(dev.join("brightness"))
        .map_err(|err| format!("failed to read {}: {err}", dev.join("brightness").display()))?;
    let max_str = std::fs::read_to_string(dev.join("max_brightness")).map_err(|err| {
        format!(
            "failed to read {}: {err}",
            dev.join("max_brightness").display()
        )
    })?;
    let raw = raw_str
        .trim()
        .parse::<u64>()
        .map_err(|err| format!("invalid backlight brightness value '{raw_str}': {err}"))?;
    let max = max_str
        .trim()
        .parse::<u64>()
        .map_err(|err| format!("invalid max_brightness value '{max_str}': {err}"))?;
    brightness_raw_to_percent(raw, max)
}

pub(crate) fn write_brightness_to_dir(root: &Path, percent: u8) -> Result<(), String> {
    if percent > 100 {
        return Err(format!(
            "brightness must be between 0 and 100%, got {percent}%"
        ));
    }
    let dev = select_backlight_device(root)
        .ok_or_else(|| format!("no backlight device found under {}", root.display()))?;
    let max_str = std::fs::read_to_string(dev.join("max_brightness")).map_err(|err| {
        format!(
            "failed to read {}: {err}",
            dev.join("max_brightness").display()
        )
    })?;
    let max = max_str
        .trim()
        .parse::<u64>()
        .map_err(|err| format!("invalid max_brightness value '{max_str}': {err}"))?;
    let raw = brightness_percent_to_raw(percent, max)?;
    let path = dev.join("brightness");
    std::fs::write(&path, raw.to_string())
        .map_err(|err| format!("failed to write {} ({raw}/{max}): {err}", path.display()))
}

pub(crate) fn validate_scale_percent(percent: u16) -> Result<(), String> {
    if !(DISPLAY_SCALE_MIN_PERCENT..=DISPLAY_SCALE_MAX_PERCENT).contains(&percent) {
        return Err(format!(
            "scale must be between {DISPLAY_SCALE_MIN_PERCENT}% and {DISPLAY_SCALE_MAX_PERCENT}%, got {percent}%"
        ));
    }
    Ok(())
}

pub(crate) fn parse_cinnamon_scaling_factor(stdout: &str) -> Option<u16> {
    let trimmed = stdout.trim();
    let numeric = trimmed
        .strip_prefix("uint32")
        .map(str::trim)
        .unwrap_or(trimmed);
    let factor = numeric.parse::<u16>().ok()?;
    if factor == 0 {
        None
    } else {
        Some(factor.saturating_mul(100))
    }
}

/// Converts a UI display scale percentage (`50..=300`) into an `xrandr --scale` factor.
///
/// In xrandr, `--scale 0.5x0.5` renders a smaller virtual framebuffer stretched onto the
/// physical panel (200% UI scale), while `--scale 1.0x1.0` is native 100%.
pub(crate) fn scale_percent_to_xrandr_factor(percent: u16) -> Result<f64, String> {
    validate_scale_percent(percent)?;
    Ok(100.0 / f64::from(percent))
}

pub(crate) fn cinnamon_scaling_factor_for_percent(percent: u16) -> u8 {
    match percent {
        // 0 resets Cinnamon to its default automatic/1x scaling.
        100 => 0,
        200 => 2,
        // Keep Cinnamon integer scaling at 1x while applying fractional xrandr scale.
        _ => 1,
    }
}

pub(crate) fn build_refresh_xrandr_args(
    panel: &XrandrOutput,
    hz: u32,
) -> Result<Vec<String>, String> {
    if hz == 0 {
        return Err("refresh rate must be greater than 0 Hz".to_string());
    }
    let (cur_mode, _) = active_mode(panel).ok_or_else(|| {
        format!(
            "cannot set refresh rate: no active mode found on output '{}'",
            panel.name
        )
    })?;
    let matched = find_matching_rate(cur_mode, hz).ok_or_else(|| {
        let available: Vec<String> = cur_mode
            .rates
            .iter()
            .map(|r| format!("{r:.2} Hz"))
            .collect();
        format!(
            "refresh rate {hz} Hz is not available for {}x{} on '{}' (available: {})",
            cur_mode.width,
            cur_mode.height,
            panel.name,
            available.join(", ")
        )
    })?;

    Ok(vec![
        "--output".to_string(),
        panel.name.clone(),
        "--mode".to_string(),
        format!("{}x{}", cur_mode.width, cur_mode.height),
        "--rate".to_string(),
        format!("{matched:.2}"),
    ])
}

pub(crate) fn build_resolution_xrandr_args(
    panel: &XrandrOutput,
    width: u32,
    height: u32,
) -> Result<Vec<String>, String> {
    if width == 0 || height == 0 {
        return Err(format!(
            "resolution dimensions must be greater than 0, got {width}x{height}"
        ));
    }
    let target_mode = panel
        .modes
        .iter()
        .find(|mode| mode.width == width && mode.height == height)
        .ok_or_else(|| {
            format!(
                "resolution {width}x{height} is not advertised by output '{}'",
                panel.name
            )
        })?;

    let mut args = vec![
        "--output".to_string(),
        panel.name.clone(),
        "--mode".to_string(),
        format!("{width}x{height}"),
    ];

    if let Some((_, cur_rate)) = active_mode(panel) {
        let cur_hz = cur_rate.round().max(0.0) as u32;
        if cur_hz > 0 {
            if let Some(matched) = find_matching_rate(target_mode, cur_hz) {
                args.push("--rate".to_string());
                args.push(format!("{matched:.2}"));
            }
        }
    }

    Ok(args)
}

pub(crate) fn build_scale_xrandr_args(
    output_name: &str,
    percent: u16,
) -> Result<Vec<String>, String> {
    validate_scale_percent(percent)?;
    let scale_arg = if percent == 100 {
        "1x1".to_string()
    } else {
        let factor = scale_percent_to_xrandr_factor(percent)?;
        format!("{factor:.4}x{factor:.4}")
    };
    Ok(vec![
        "--output".to_string(),
        output_name.to_string(),
        "--scale".to_string(),
        scale_arg,
    ])
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
pub struct XrandrDisplay {
    backlight_root: PathBuf,
    cached_scale_percent: Mutex<Option<u16>>,
}

#[cfg_attr(target_os = "windows", allow(dead_code))]
impl XrandrDisplay {
    pub fn new() -> Result<Self, String> {
        let display = Self {
            backlight_root: PathBuf::from(SYS_BACKLIGHT_ROOT),
            cached_scale_percent: Mutex::new(None),
        };
        let outputs = display.query_outputs()?;
        if select_internal_panel(&outputs).is_none() {
            return Err("xrandr --query returned no connected outputs".to_string());
        }
        Ok(display)
    }

    fn query_outputs(&self) -> Result<Vec<XrandrOutput>, String> {
        let output = Command::new("xrandr")
            .arg("--query")
            .output()
            .map_err(|err| format!("failed to execute xrandr --query: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("xrandr --query failed: {stderr}"));
        }
        let stdout = String::from_utf8_lossy(&output.stdout);
        Ok(parse_xrandr_query(&stdout))
    }

    fn detect_panel(&self) -> Result<XrandrOutput, String> {
        let outputs = self.query_outputs()?;
        select_internal_panel(&outputs)
            .cloned()
            .ok_or_else(|| "no connected display output detected via xrandr".to_string())
    }

    fn run_xrandr(&self, args: &[String]) -> Result<(), String> {
        let output = Command::new("xrandr")
            .args(args)
            .output()
            .map_err(|err| format!("failed to execute xrandr {}: {err}", args.join(" ")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("xrandr {} failed: {stderr}", args.join(" ")));
        }
        Ok(())
    }

    fn read_scale_percent(&self) -> u16 {
        if let Ok(guard) = self.cached_scale_percent.lock() {
            if let Some(scale) = *guard {
                return scale;
            }
        }
        if let Ok(output) = Command::new("gsettings")
            .args(["get", "org.cinnamon.desktop.interface", "scaling-factor"])
            .output()
        {
            if output.status.success() {
                let stdout = String::from_utf8_lossy(&output.stdout);
                if let Some(scale) = parse_cinnamon_scaling_factor(&stdout) {
                    return scale;
                }
            }
        }
        100
    }

    fn try_set_cinnamon_scaling_factor(&self, factor: u8) -> bool {
        Command::new("gsettings")
            .args([
                "set",
                "org.cinnamon.desktop.interface",
                "scaling-factor",
                &factor.to_string(),
            ])
            .output()
            .map(|out| out.status.success())
            .unwrap_or(false)
    }
}

impl DisplayBackend for XrandrDisplay {
    fn current_refresh_hz(&self) -> Result<u32, String> {
        let panel = self.detect_panel()?;
        let (_, rate) = active_mode(&panel).ok_or_else(|| {
            format!(
                "no active display mode found on output '{}'",
                panel.name
            )
        })?;
        let hz = rate.round() as u32;
        if hz == 0 {
            return Err(format!(
                "invalid active refresh rate {rate} on output '{}'",
                panel.name
            ));
        }
        Ok(hz)
    }

    fn set_refresh_hz(&self, hz: u32) -> Result<(), String> {
        let panel = self.detect_panel()?;
        let args = build_refresh_xrandr_args(&panel, hz)?;
        self.run_xrandr(&args)
    }

    fn current_display_settings(&self) -> Result<DisplaySettings, String> {
        let panel = self.detect_panel()?;
        let (mode, rate) = active_mode(&panel).ok_or_else(|| {
            format!(
                "no active display mode found on output '{}'",
                panel.name
            )
        })?;
        let brightness_percent = read_brightness_from_dir(&self.backlight_root).unwrap_or(100);
        let scale_percent = self.read_scale_percent();
        Ok(DisplaySettings {
            brightness_percent,
            width: mode.width,
            height: mode.height,
            scale_percent,
            refresh_hz: rate.round().max(1.0) as u32,
        })
    }

    fn set_brightness(&self, percent: u8) -> Result<(), String> {
        if percent > 100 {
            return Err(format!(
                "brightness must be between 0 and 100%, got {percent}%"
            ));
        }

        match write_brightness_to_dir(&self.backlight_root, percent) {
            Ok(()) => Ok(()),
            Err(sysfs_err) => {
                let pct_arg = format!("{percent}%");
                match Command::new("brightnessctl")
                    .args(["set", &pct_arg])
                    .output()
                {
                    Ok(output) if output.status.success() => Ok(()),
                    Ok(output) => {
                        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
                        Err(format!(
                            "failed to set brightness via sysfs ({sysfs_err}) and brightnessctl fallback failed ({stderr})"
                        ))
                    }
                    Err(cmd_err) => Err(format!(
                        "failed to set brightness via sysfs ({sysfs_err}); install udev backlight rule or brightnessctl ({cmd_err})"
                    )),
                }
            }
        }
    }

    fn set_resolution(&self, width: u32, height: u32) -> Result<(), String> {
        let panel = self.detect_panel()?;
        let args = build_resolution_xrandr_args(&panel, width, height)?;
        self.run_xrandr(&args)
    }

    fn set_scale(&self, percent: u16) -> Result<(), String> {
        validate_scale_percent(percent)?;
        let panel = self.detect_panel()?;

        if percent == 100 || percent == 200 {
            let integer_factor = cinnamon_scaling_factor_for_percent(percent);
            if self.try_set_cinnamon_scaling_factor(integer_factor) {
                let reset_args = build_scale_xrandr_args(&panel.name, 100)?;
                let _ = self.run_xrandr(&reset_args);
                if let Ok(mut guard) = self.cached_scale_percent.lock() {
                    *guard = Some(percent);
                }
                return Ok(());
            }
        } else {
            // Reset integer Cinnamon scaling to 1x when applying fractional xrandr scale.
            let _ =
                self.try_set_cinnamon_scaling_factor(cinnamon_scaling_factor_for_percent(percent));
        }

        let args = build_scale_xrandr_args(&panel.name, percent)?;
        self.run_xrandr(&args)?;
        if let Ok(mut guard) = self.cached_scale_percent.lock() {
            *guard = Some(percent);
        }
        Ok(())
    }

    fn turn_off_display(&self) -> Result<(), String> {
        let output = Command::new("xset")
            .args(["dpms", "force", "off"])
            .output()
            .map_err(|err| format!("failed to execute xset dpms force off: {err}"))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return Err(format!("xset dpms force off failed: {stderr}"));
        }
        Ok(())
    }

    fn set_audio_mute(&self, muted: bool) -> Result<(), String> {
        let value = if muted { "1" } else { "0" };
        match Command::new("wpctl")
            .args(["set-mute", "@DEFAULT_AUDIO_SINK@", value])
            .output()
        {
            Ok(output) if output.status.success() => Ok(()),
            Ok(output) => {
                let wpctl_err = String::from_utf8_lossy(&output.stderr).trim().to_string();
                match Command::new("pactl")
                    .args(["set-sink-mute", "@DEFAULT_SINK@", value])
                    .output()
                {
                    Ok(pactl_out) if pactl_out.status.success() => Ok(()),
                    Ok(pactl_out) => {
                        let pactl_err = String::from_utf8_lossy(&pactl_out.stderr)
                            .trim()
                            .to_string();
                        Err(format!(
                            "failed to set audio mute via wpctl ({wpctl_err}) and pactl ({pactl_err})"
                        ))
                    }
                    Err(pactl_cmd_err) => Err(format!(
                        "failed to set audio mute via wpctl ({wpctl_err}) and pactl ({pactl_cmd_err})"
                    )),
                }
            }
            Err(wpctl_cmd_err) => match Command::new("pactl")
                .args(["set-sink-mute", "@DEFAULT_SINK@", value])
                .output()
            {
                Ok(pactl_out) if pactl_out.status.success() => Ok(()),
                Ok(pactl_out) => {
                    let pactl_err = String::from_utf8_lossy(&pactl_out.stderr)
                        .trim()
                        .to_string();
                    Err(format!(
                        "wpctl unavailable ({wpctl_cmd_err}) and pactl failed ({pactl_err})"
                    ))
                }
                Err(pactl_cmd_err) => Err(format!(
                    "neither wpctl ({wpctl_cmd_err}) nor pactl ({pactl_cmd_err}) is available"
                )),
            },
        }
    }
}

pub(crate) fn env_flag_truthy(val: Option<&str>) -> bool {
    matches!(
        val.map(str::trim).map(str::to_ascii_lowercase).as_deref(),
        Some("1" | "true" | "yes" | "on")
    )
}

pub fn default_display_backend(force_mock: bool) -> Arc<dyn DisplayBackend> {
    #[cfg(target_os = "windows")]
    {
        let _ = force_mock;
        Arc::new(MockDisplay::new())
    }
    #[cfg(not(target_os = "windows"))]
    {
        let env_mock = env_flag_truthy(std::env::var("LEGION_MOCK_DISPLAY").ok().as_deref());
        if force_mock || env_mock {
            eprintln!("[Display] Using MockDisplay (--mock-display / LEGION_MOCK_DISPLAY enabled)");
            return Arc::new(MockDisplay::new());
        }

        let has_display = std::env::var("DISPLAY")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false);
        if !has_display {
            eprintln!("[Display] DISPLAY is unset; falling back to MockDisplay");
            return Arc::new(MockDisplay::new());
        }

        match XrandrDisplay::new() {
            Ok(display) => Arc::new(display),
            Err(err) => {
                eprintln!("[Display] XrandrDisplay unavailable ({err}); falling back to MockDisplay");
                Arc::new(MockDisplay::new())
            }
        }
    }
}

#[allow(dead_code)]
pub fn create_display_backend() -> Arc<dyn DisplayBackend> {
    default_display_backend(false)
}

#[cfg(test)]
mod tests {
    use super::{
        active_mode, brightness_percent_to_raw, brightness_raw_to_percent,
        build_refresh_xrandr_args, build_resolution_xrandr_args, build_scale_xrandr_args,
        cinnamon_scaling_factor_for_percent, default_display_backend, env_flag_truthy,
        find_matching_rate, parse_cinnamon_scaling_factor, parse_xrandr_query,
        read_brightness_from_dir, scale_percent_to_xrandr_factor, select_backlight_device,
        select_internal_panel, validate_scale_percent, write_brightness_to_dir, DisplayBackend,
        DisplaySettings, MockDisplay,
    };
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    const SAMPLE_16IAH7H_MULTIMONITOR: &str = "\
Screen 0: minimum 320 x 200, current 4480 x 1600, maximum 16384 x 16384
eDP-1 connected primary 2560x1600+0+0 (normal left inverted right x axis y axis) 345mm x 215mm
   2560x1600    165.00*+  60.00 +
   1920x1200    165.00   60.00
   1920x1080    165.00   60.00
DP-1 connected 1920x1080+2560+0 (normal left inverted right x axis y axis) 527mm x 296mm
   1920x1080     60.00*+  50.00
   1600x900      60.00
DP-2 disconnected (normal left inverted right x axis y axis)
";

    fn unique_temp_dir(prefix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .expect("system clock")
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("{prefix}_{}_{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn mock_display_updates_settings_and_validates_bounds() {
        let display = MockDisplay::new();
        assert_eq!(
            display.current_display_settings().unwrap(),
            DisplaySettings {
                brightness_percent: 80,
                width: 2560,
                height: 1600,
                scale_percent: 150,
                refresh_hz: 165,
            }
        );

        display.set_refresh_hz(60).unwrap();
        assert_eq!(display.current_refresh_hz().unwrap(), 60);
        assert!(display.set_refresh_hz(0).is_err());

        display.set_brightness(45).unwrap();
        assert!(display.set_brightness(101).is_err());

        display.set_resolution(1920, 1200).unwrap();
        assert!(display.set_resolution(0, 1200).is_err());
        assert!(display.set_resolution(1920, 0).is_err());

        display.set_scale(275).unwrap();
        assert!(display.set_scale(49).is_err());
        assert!(display.set_scale(301).is_err());

        display.turn_off_display().unwrap();
        assert_eq!(display.display_off_count(), 1);

        display.set_audio_mute(true).unwrap();
        assert!(display.is_audio_muted());
        display.set_audio_mute(false).unwrap();
        assert!(!display.is_audio_muted());

        assert_eq!(
            display.current_display_settings().unwrap(),
            DisplaySettings {
                brightness_percent: 45,
                width: 1920,
                height: 1200,
                scale_percent: 275,
                refresh_hz: 60,
            }
        );
    }

    #[test]
    fn xrandr_parser_handles_16iah7h_and_multimonitor() {
        let outputs = parse_xrandr_query(SAMPLE_16IAH7H_MULTIMONITOR);
        assert_eq!(outputs.len(), 3);
        assert_eq!(outputs[0].name, "eDP-1");
        assert!(outputs[0].connected);
        assert!(outputs[0].primary);
        assert_eq!(outputs[0].modes.len(), 3);
        assert_eq!(outputs[1].name, "DP-1");
        assert!(outputs[1].connected);
        assert!(!outputs[1].primary);
        assert_eq!(outputs[2].name, "DP-2");
        assert!(!outputs[2].connected);

        let panel = select_internal_panel(&outputs).expect("should select eDP-1");
        assert_eq!(panel.name, "eDP-1");

        let (mode, rate) = active_mode(panel).expect("active mode on eDP-1");
        assert_eq!((mode.width, mode.height), (2560, 1600));
        assert!((rate - 165.0).abs() < 0.01);
        assert_eq!(mode.rates.len(), 2);
        assert_eq!(find_matching_rate(mode, 165), Some(165.0));
        assert_eq!(find_matching_rate(mode, 60), Some(60.0));
        assert_eq!(find_matching_rate(mode, 144), None);
    }

    #[test]
    fn panel_selection_prefers_edp_even_when_external_is_primary() {
        let sample = "\
Screen 0: minimum 320 x 200, current 4480 x 1600, maximum 16384 x 16384
DP-1 connected primary 1920x1080+0+0
   1920x1080     60.00*+
eDP-1-1 connected 2560x1600+1920+0
   2560x1600    165.00*+  59.98
";
        let outputs = parse_xrandr_query(sample);
        let panel = select_internal_panel(&outputs).expect("should prefer eDP");
        assert_eq!(panel.name, "eDP-1-1");
        let (mode, _) = active_mode(panel).unwrap();
        assert_eq!(find_matching_rate(mode, 60), Some(59.98));
    }

    #[test]
    fn panel_selection_falls_back_to_primary_then_first_connected() {
        let sample_primary = "\
HDMI-1 connected 1920x1080+0+0
   1920x1080     60.00*+
DP-1 connected primary 2560x1440+1920+0
   2560x1440    144.00*+
";
        let outputs = parse_xrandr_query(sample_primary);
        assert_eq!(select_internal_panel(&outputs).unwrap().name, "DP-1");

        let sample_first = "\
DP-2 disconnected
HDMI-1 connected 1920x1080+0+0
   1920x1080     60.00*+
";
        let outputs2 = parse_xrandr_query(sample_first);
        assert_eq!(select_internal_panel(&outputs2).unwrap().name, "HDMI-1");
    }

    #[test]
    fn brightness_math_and_sysfs_preference() {
        assert_eq!(brightness_raw_to_percent(496, 496).unwrap(), 100);
        assert_eq!(brightness_raw_to_percent(248, 496).unwrap(), 50);
        assert_eq!(brightness_raw_to_percent(0, 496).unwrap(), 0);
        assert_eq!(brightness_raw_to_percent(600, 496).unwrap(), 100);
        assert!(brightness_raw_to_percent(10, 0).is_err());

        assert_eq!(brightness_percent_to_raw(100, 496).unwrap(), 496);
        assert_eq!(brightness_percent_to_raw(50, 496).unwrap(), 248);
        assert_eq!(brightness_percent_to_raw(0, 496).unwrap(), 0);
        assert_eq!(brightness_percent_to_raw(1, 50).unwrap(), 1);
        assert!(brightness_percent_to_raw(101, 496).is_err());

        let root = unique_temp_dir("legion_backlight_test");
        let nvidia = root.join("nvidia_wmi_ec_backlight");
        let intel = root.join("intel_backlight");
        std::fs::create_dir_all(&nvidia).unwrap();
        std::fs::create_dir_all(&intel).unwrap();
        std::fs::write(nvidia.join("max_brightness"), "100\n").unwrap();
        std::fs::write(nvidia.join("brightness"), "30\n").unwrap();
        std::fs::write(intel.join("max_brightness"), "496\n").unwrap();
        std::fs::write(intel.join("brightness"), "397\n").unwrap();

        let selected = select_backlight_device(&root).unwrap();
        assert_eq!(selected.file_name().unwrap(), "intel_backlight");
        assert_eq!(read_brightness_from_dir(&root).unwrap(), 80);

        write_brightness_to_dir(&root, 25).unwrap();
        assert_eq!(read_brightness_from_dir(&root).unwrap(), 25);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn scale_calculations_and_cinnamon_gsettings_parsing() {
        assert_eq!(parse_cinnamon_scaling_factor("uint32 0\n"), None);
        assert_eq!(parse_cinnamon_scaling_factor("uint32 1\n"), Some(100));
        assert_eq!(parse_cinnamon_scaling_factor("uint32 2\n"), Some(200));
        assert_eq!(parse_cinnamon_scaling_factor("2"), Some(200));
        assert_eq!(parse_cinnamon_scaling_factor("invalid"), None);

        assert!(validate_scale_percent(50).is_ok());
        assert!(validate_scale_percent(300).is_ok());
        assert!(validate_scale_percent(49).is_err());
        assert!(validate_scale_percent(301).is_err());

        assert!((scale_percent_to_xrandr_factor(100).unwrap() - 1.0).abs() < 1e-6);
        assert!((scale_percent_to_xrandr_factor(200).unwrap() - 0.5).abs() < 1e-6);
        assert!((scale_percent_to_xrandr_factor(125).unwrap() - 0.8).abs() < 1e-6);
        assert!((scale_percent_to_xrandr_factor(50).unwrap() - 2.0).abs() < 1e-6);
    }

    #[test]
    fn xrandr_arg_builders_preserve_or_omit_refresh_and_reset_scale() {
        let sample = "\
Screen 0: minimum 320 x 200, current 2560 x 1600, maximum 16384 x 16384
eDP-1 connected primary 2560x1600+0+0
   2560x1600    165.00*+  60.00 +  60.00
   1920x1200    165.00   60.00
   1680x1050     60.00
";
        let outputs = parse_xrandr_query(sample);
        let panel = select_internal_panel(&outputs).expect("should select eDP-1");
        assert!(panel.modes.iter().any(|m| m.width == 1680 && m.height == 1050));

        // Target mode supports current 165 Hz -> preserve --rate 165.00.
        assert_eq!(
            build_resolution_xrandr_args(panel, 1920, 1200).unwrap(),
            vec!["--output", "eDP-1", "--mode", "1920x1200", "--rate", "165.00"]
        );
        // Target 1680x1050 only supports 60.00 Hz -> omit --rate so xrandr picks mode rate.
        assert_eq!(
            build_resolution_xrandr_args(panel, 1680, 1050).unwrap(),
            vec!["--output", "eDP-1", "--mode", "1680x1050"]
        );
        assert!(build_resolution_xrandr_args(panel, 1234, 567).is_err());
        assert!(build_resolution_xrandr_args(panel, 0, 1050).is_err());

        // Refresh rate keeps current resolution explicitly.
        assert_eq!(
            build_refresh_xrandr_args(panel, 60).unwrap(),
            vec!["--output", "eDP-1", "--mode", "2560x1600", "--rate", "60.00"]
        );
        assert!(build_refresh_xrandr_args(panel, 0).is_err());
        assert!(build_refresh_xrandr_args(panel, 144).is_err());

        // When active mode is 1680x1050@60, requesting 165 Hz yields a clear error.
        let sample_1680 = "\
Screen 0: minimum 320 x 200, current 1680 x 1050, maximum 16384 x 16384
eDP-1 connected primary 1680x1050+0+0
   2560x1600    165.00 +  60.00 +
   1680x1050     60.00*
";
        let panel_1680 = select_internal_panel(&parse_xrandr_query(sample_1680)).unwrap().clone();
        let err = build_refresh_xrandr_args(&panel_1680, 165).unwrap_err();
        assert!(err.contains("165 Hz") && err.contains("1680x1050"));

        // Closest rate match (e.g. 60 Hz -> 59.98 Hz).
        let sample_5998 = "\
eDP-1 connected primary 1680x1050+0+0
   1680x1050     59.98*+
";
        let panel_5998 = select_internal_panel(&parse_xrandr_query(sample_5998)).unwrap().clone();
        assert_eq!(
            build_refresh_xrandr_args(&panel_5998, 60).unwrap(),
            vec!["--output", "eDP-1", "--mode", "1680x1050", "--rate", "59.98"]
        );

        // Scale reset uses 1x1 and Cinnamon scaling-factor 0 for 100%, 2 for 200%, 1 otherwise.
        assert_eq!(cinnamon_scaling_factor_for_percent(100), 0);
        assert_eq!(cinnamon_scaling_factor_for_percent(200), 2);
        assert_eq!(cinnamon_scaling_factor_for_percent(125), 1);
        assert_eq!(
            build_scale_xrandr_args("eDP-1", 100).unwrap(),
            vec!["--output", "eDP-1", "--scale", "1x1"]
        );
        assert_eq!(
            build_scale_xrandr_args("eDP-1", 125).unwrap(),
            vec!["--output", "eDP-1", "--scale", "0.8000x0.8000"]
        );
        assert!(build_scale_xrandr_args("eDP-1", 40).is_err());
    }

    #[test]
    fn default_display_backend_honors_force_mock_without_panicking() {
        assert!(env_flag_truthy(Some("1")));
        assert!(env_flag_truthy(Some("true")));
        assert!(env_flag_truthy(Some("YES")));
        assert!(!env_flag_truthy(Some("0")));
        assert!(!env_flag_truthy(None));

        let backend = default_display_backend(true);
        assert_eq!(backend.current_refresh_hz().unwrap(), 165);
    }
}
