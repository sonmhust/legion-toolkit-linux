use std::path::PathBuf;

use clap::{Parser, Subcommand, ValueEnum};
use legion_core::{
    GpuWorkingMode, KeyboardBacklight, PowerMode, PresetId, RuntimeGpuMode, Toggle,
};

/// All 11 hardware toggles in canonical display order with their CLI slug and label.
pub const ALL_TOGGLES: [(Toggle, &str, &str); 11] = [
    (Toggle::Conservation, "conservation", "Conservation Mode"),
    (Toggle::RapidCharge, "rapid-charge", "Rapid Charge"),
    (Toggle::FnLock, "fn-lock", "Fn Lock"),
    (Toggle::UsbAlwaysOn, "usb-always-on", "Always-On USB"),
    (Toggle::MiniFanCurve, "mini-fan-curve", "Mini Fan Curve"),
    (Toggle::OverDrive, "overdrive", "Panel OverDrive"),
    (Toggle::FanFullSpeed, "fan-full-speed", "Fan Full Speed"),
    (Toggle::WinKeyLock, "win-key-lock", "Win Key Lock"),
    (Toggle::TouchpadLock, "touchpad-lock", "Touchpad Lock"),
    (Toggle::CameraPower, "camera-power", "Camera Power"),
    (Toggle::LidLogoLight, "lid-logo-light", "Lid Logo Light"),
];

#[derive(Debug, Parser)]
#[command(
    name = "legion-cli",
    version,
    about = "Lightweight synchronous CLI client for LegionLinuxToolkit (legion-toolkit-daemon)"
)]
pub struct Cli {
    /// Override daemon IPC socket path (Unix) or TCP host:port (Windows).
    /// Precedence: `--socket`, `LEGION_TOOLKIT_SOCKET`, `LEGION_CTL_SOCKET`, platform default.
    #[arg(long, global = true, value_name = "PATH")]
    pub socket: Option<String>,

    #[command(subcommand)]
    pub command: Command,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum Command {
    /// Show current laptop status (power mode, temps, fans, battery, dGPU, toggles, limits)
    Status {
        /// Output raw `DeviceState` JSON
        #[arg(long)]
        json: bool,
    },
    /// Get, set, or cycle the power mode
    PowerMode {
        #[command(subcommand)]
        action: PowerModeAction,
    },
    /// List or apply power presets
    Preset {
        #[command(subcommand)]
        action: PresetAction,
    },
    /// List, inspect, or modify hardware toggles
    Toggle {
        #[command(subcommand)]
        action: ToggleAction,
    },
    /// Get, set, or cycle keyboard backlight brightness
    KbdLight {
        #[command(subcommand)]
        action: KbdLightAction,
    },
    /// Inspect GPU status, switch GPU mode, or deactivate the dGPU
    Gpu {
        #[command(subcommand)]
        action: GpuAction,
    },
    /// List or execute configured quick actions
    QuickAction {
        #[command(subcommand)]
        action: QuickActionCommand,
    },
    /// List or manually run configured automation rules
    Rule {
        #[command(subcommand)]
        action: RuleCommand,
    },
    /// Collect and display system, driver, and conflicting service diagnostics
    Diagnostics {
        /// Output raw `DiagnosticsBundle` JSON
        #[arg(long)]
        json: bool,
    },
    /// Export or import daemon configuration (TOML)
    Config {
        #[command(subcommand)]
        action: ConfigCommand,
    },
    /// Inspect or apply built-in AC/battery power optimizer tuning
    PowerOptimizer {
        #[command(subcommand)]
        action: PowerOptimizerAction,
    },
    /// Temporarily lift battery CPU perf ceiling while running a build command at idle priority
    Boost {
        /// Optional maximum boost duration in seconds
        #[arg(long, value_name = "N")]
        duration_secs: Option<u64>,
        /// Command and arguments to execute under `nice -n 19 ionice -c 3`
        #[arg(last = true, required = true, value_name = "COMMAND")]
        command: Vec<String>,
    },
    /// Display or re-run hardware/BIOS capability probe
    HardwareProbe {
        /// Trigger a fresh live hardware probe instead of reading the cached profile
        #[arg(long)]
        reprobe: bool,
        /// Output raw `HardwareProfile` JSON
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PowerModeAction {
    /// Print the current power mode
    Get,
    /// Set the active power mode
    Set {
        #[arg(ignore_case = true)]
        mode: PowerModeArg,
    },
    /// Cycle quiet -> balanced -> performance -> quiet (safe on battery)
    Cycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum PowerModeArg {
    Quiet,
    Balanced,
    Performance,
    Custom,
}

impl From<PowerModeArg> for PowerMode {
    fn from(value: PowerModeArg) -> Self {
        match value {
            PowerModeArg::Quiet => PowerMode::Quiet,
            PowerModeArg::Balanced => PowerMode::Balanced,
            PowerModeArg::Performance => PowerMode::Performance,
            PowerModeArg::Custom => PowerMode::Custom,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PresetAction {
    /// List available presets
    List,
    /// Apply a preset (300w/c300, 245w/c245, 170w/c170, 140w/c140, battery/batterysaver)
    Apply {
        #[arg(value_name = "PRESET", value_parser = parse_preset_id)]
        preset: PresetId,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ToggleAction {
    /// List all hardware toggles and their current states
    List,
    /// Get the current state of a toggle
    Get {
        #[arg(value_name = "NAME", value_parser = parse_toggle)]
        name: Toggle,
    },
    /// Turn a toggle on, off, or flip its current state
    Set {
        #[arg(value_name = "NAME", value_parser = parse_toggle)]
        name: Toggle,
        #[arg(ignore_case = true)]
        value: ToggleValue,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ToggleValue {
    On,
    Off,
    Toggle,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum KbdLightAction {
    /// Print the current keyboard backlight level
    Get,
    /// Set the keyboard backlight level
    Set {
        #[arg(ignore_case = true)]
        level: KbdLightArg,
    },
    /// Cycle off -> low -> high -> off
    Cycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum KbdLightArg {
    Off,
    Low,
    High,
}

impl From<KbdLightArg> for KeyboardBacklight {
    fn from(value: KbdLightArg) -> Self {
        match value {
            KbdLightArg::Off => KeyboardBacklight::Off,
            KbdLightArg::Low => KeyboardBacklight::Low,
            KbdLightArg::High => KeyboardBacklight::High,
        }
    }
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GpuAction {
    /// Show GPU working mode and dGPU runtime power/process status
    Status,
    /// Switch GPU working mode (takes effect after reboot)
    Mode {
        #[arg(value_name = "MODE", value_parser = parse_gpu_mode)]
        mode: GpuWorkingMode,
    },
    /// Switch zero-restart runtime GPU mode (integrated, hybrid, dedicated)
    RuntimeMode {
        #[arg(value_name = "MODE", value_parser = parse_runtime_gpu_mode)]
        mode: RuntimeGpuMode,
    },
    /// Manage per-application GPU offload profiles
    Apps {
        #[command(subcommand)]
        action: GpuAppsAction,
    },
    /// Terminate active dGPU processes so the dGPU can return to D3cold sleep
    Deactivate,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum GpuAppsAction {
    /// List configured per-app GPU offload profiles
    List,
    /// Enable GPU offload for an application ID
    Enable {
        #[arg(value_name = "APP_ID")]
        app_id: String,
        /// Optional display name for the application profile
        #[arg(long)]
        name: Option<String>,
        /// Optional executable path or command preview
        #[arg(long)]
        exec: Option<String>,
    },
    /// Disable GPU offload for an application ID
    Disable {
        #[arg(value_name = "APP_ID")]
        app_id: String,
    },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum PowerOptimizerAction {
    /// Show current power optimizer settings and active role
    Status,
    /// Apply power optimizer tuning for the active power source
    Apply,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum QuickActionCommand {
    /// List configured quick actions
    List,
    /// Run a quick action by ID
    Run { id: String },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum RuleCommand {
    /// List configured automation rules
    List,
    /// Manually run an automation rule by ID
    Run { id: String },
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
pub enum ConfigCommand {
    /// Export the active daemon configuration as TOML to stdout
    Export,
    /// Import a TOML configuration file (pass '-' to read from stdin)
    Import { file: PathBuf },
}

pub fn parse_preset_id(raw: &str) -> Result<PresetId, String> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "300w" | "c300" | "c300w" | "full300w" | "full-300w" | "full_300w" => {
            Ok(PresetId::Full300W)
        }
        "245w" | "c245" | "c245w" | "full245w" | "soft245w" | "soft-245w" | "soft_245w" => {
            Ok(PresetId::C245W)
        }
        "170w" | "c170" | "c170w" | "soft170w" | "soft-170w" | "soft_170w" => {
            Ok(PresetId::Soft170W)
        }
        "140w" | "c140" | "c140w" | "usbc140w" | "usb-c-140w" | "soft140w" | "soft-140w"
        | "soft_140w" => Ok(PresetId::C140W),
        "battery" | "batterysaver" | "battery-saver" | "battery_saver" => {
            Ok(PresetId::BatterySaver)
        }
        other => Err(format!(
            "unknown preset '{other}' (expected one of: 300w/c300, 245w/c245, 170w/c170, 140w/c140, battery/batterysaver)"
        )),
    }
}

pub fn preset_slug(id: PresetId) -> &'static str {
    match id {
        PresetId::Full300W => "300w",
        PresetId::C245W => "245w",
        PresetId::Soft170W => "170w",
        PresetId::C140W => "140w",
        PresetId::BatterySaver => "battery",
    }
}

pub fn parse_toggle(raw: &str) -> Result<Toggle, String> {
    let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
    match normalized.as_str() {
        "conservation" => Ok(Toggle::Conservation),
        "rapid-charge" | "rapidcharge" => Ok(Toggle::RapidCharge),
        "fn-lock" | "fnlock" => Ok(Toggle::FnLock),
        "usb-always-on" | "usbalwayson" => Ok(Toggle::UsbAlwaysOn),
        "mini-fan-curve" | "minifancurve" => Ok(Toggle::MiniFanCurve),
        "overdrive" | "over-drive" => Ok(Toggle::OverDrive),
        "fan-full-speed" | "fanfullspeed" => Ok(Toggle::FanFullSpeed),
        "win-key-lock" | "winkeylock" | "winkey" => Ok(Toggle::WinKeyLock),
        "touchpad-lock" | "touchpadlock" | "touchpad" => Ok(Toggle::TouchpadLock),
        "camera-power" | "camerapower" | "camera" => Ok(Toggle::CameraPower),
        "lid-logo-light" | "lidlogolight" | "lid-logo" | "ylogo" => Ok(Toggle::LidLogoLight),
        other => Err(format!(
            "unknown toggle '{other}' (expected one of: conservation, rapid-charge, fn-lock, usb-always-on, mini-fan-curve, overdrive, fan-full-speed, win-key-lock, touchpad-lock, camera-power, lid-logo-light)"
        )),
    }
}

pub fn toggle_slug(toggle: Toggle) -> &'static str {
    match toggle {
        Toggle::Conservation => "conservation",
        Toggle::RapidCharge => "rapid-charge",
        Toggle::FnLock => "fn-lock",
        Toggle::UsbAlwaysOn => "usb-always-on",
        Toggle::MiniFanCurve => "mini-fan-curve",
        Toggle::OverDrive => "overdrive",
        Toggle::FanFullSpeed => "fan-full-speed",
        Toggle::WinKeyLock => "win-key-lock",
        Toggle::TouchpadLock => "touchpad-lock",
        Toggle::CameraPower => "camera-power",
        Toggle::LidLogoLight => "lid-logo-light",
    }
}

pub fn parse_gpu_mode(raw: &str) -> Result<GpuWorkingMode, String> {
    let normalized = raw.trim().to_ascii_lowercase().replace('_', "-");
    match normalized.as_str() {
        "hybrid" => Ok(GpuWorkingMode::Hybrid),
        "igpu" | "igpu-only" | "hybrid-igpu-only" | "hybridigpuonly" => {
            Ok(GpuWorkingMode::HybridIgpuOnly)
        }
        "dgpu" | "dedicated" | "dedicated-gpu" | "dedicatedgpu" => {
            Ok(GpuWorkingMode::DedicatedGpu)
        }
        other => Err(format!(
            "unknown GPU mode '{other}' (expected one of: hybrid, igpu, dgpu)"
        )),
    }
}

pub fn gpu_mode_slug(mode: GpuWorkingMode) -> &'static str {
    match mode {
        GpuWorkingMode::Hybrid => "hybrid",
        GpuWorkingMode::HybridIgpuOnly => "igpu",
        GpuWorkingMode::DedicatedGpu => "dgpu",
    }
}

pub fn parse_runtime_gpu_mode(raw: &str) -> Result<RuntimeGpuMode, String> {
    RuntimeGpuMode::from_slug(raw).ok_or_else(|| {
        format!("unknown runtime GPU mode '{raw}' (expected one of: integrated, hybrid, dedicated)")
    })
}

pub fn power_mode_slug(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Quiet => "quiet",
        PowerMode::Balanced => "balanced",
        PowerMode::Performance => "performance",
        PowerMode::Custom => "custom",
    }
}

pub fn kbd_light_slug(level: KeyboardBacklight) -> &'static str {
    match level {
        KeyboardBacklight::Off => "off",
        KeyboardBacklight::Low => "low",
        KeyboardBacklight::High => "high",
    }
}

pub fn next_cycle_power_mode(current: PowerMode) -> PowerMode {
    match current {
        PowerMode::Quiet => PowerMode::Balanced,
        PowerMode::Balanced => PowerMode::Performance,
        PowerMode::Performance | PowerMode::Custom => PowerMode::Quiet,
    }
}

pub fn next_cycle_kbd_light(current: KeyboardBacklight) -> KeyboardBacklight {
    match current {
        KeyboardBacklight::Off => KeyboardBacklight::Low,
        KeyboardBacklight::Low => KeyboardBacklight::High,
        KeyboardBacklight::High => KeyboardBacklight::Off,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_all_top_level_subcommands() {
        let cli = Cli::try_parse_from(["legion-cli", "status", "--json"]).unwrap();
        assert_eq!(cli.socket, None);
        assert_eq!(cli.command, Command::Status { json: true });

        let cli = Cli::try_parse_from([
            "legion-cli",
            "--socket",
            "/tmp/test.sock",
            "power-mode",
            "set",
            "performance",
        ])
        .unwrap();
        assert_eq!(cli.socket.as_deref(), Some("/tmp/test.sock"));
        assert_eq!(
            cli.command,
            Command::PowerMode {
                action: PowerModeAction::Set {
                    mode: PowerModeArg::Performance,
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "power-mode", "cycle"]).unwrap();
        assert_eq!(
            cli.command,
            Command::PowerMode {
                action: PowerModeAction::Cycle,
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "preset", "apply", "soft170w"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Preset {
                action: PresetAction::Apply {
                    preset: PresetId::Soft170W,
                },
            }
        );

        let cli = Cli::try_parse_from([
            "legion-cli",
            "toggle",
            "set",
            "lid-logo-light",
            "toggle",
            "--socket",
            "/tmp/after.sock",
        ])
        .unwrap();
        assert_eq!(cli.socket.as_deref(), Some("/tmp/after.sock"));
        assert_eq!(
            cli.command,
            Command::Toggle {
                action: ToggleAction::Set {
                    name: Toggle::LidLogoLight,
                    value: ToggleValue::Toggle,
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "kbd-light", "set", "high"]).unwrap();
        assert_eq!(
            cli.command,
            Command::KbdLight {
                action: KbdLightAction::Set {
                    level: KbdLightArg::High,
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "gpu", "mode", "igpu"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Gpu {
                action: GpuAction::Mode {
                    mode: GpuWorkingMode::HybridIgpuOnly,
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "gpu", "deactivate"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Gpu {
                action: GpuAction::Deactivate,
            }
        );

        let cli =
            Cli::try_parse_from(["legion-cli", "quick-action", "run", "silent-battery"]).unwrap();
        assert_eq!(
            cli.command,
            Command::QuickAction {
                action: QuickActionCommand::Run {
                    id: "silent-battery".to_string(),
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "rule", "run", "ac_connected"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Rule {
                action: RuleCommand::Run {
                    id: "ac_connected".to_string(),
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "diagnostics", "--json"]).unwrap();
        assert_eq!(cli.command, Command::Diagnostics { json: true });

        let cli = Cli::try_parse_from(["legion-cli", "config", "export"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Config {
                action: ConfigCommand::Export,
            }
        );

        let cli =
            Cli::try_parse_from(["legion-cli", "config", "import", "/etc/legion.toml"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Config {
                action: ConfigCommand::Import {
                    file: PathBuf::from("/etc/legion.toml"),
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "gpu", "runtime-mode", "integrated"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Gpu {
                action: GpuAction::RuntimeMode {
                    mode: RuntimeGpuMode::IntegratedOnly,
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "gpu", "apps", "list"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Gpu {
                action: GpuAction::Apps {
                    action: GpuAppsAction::List,
                },
            }
        );

        let cli = Cli::try_parse_from([
            "legion-cli",
            "gpu",
            "apps",
            "enable",
            "blender",
            "--name",
            "Blender",
            "--exec",
            "/usr/bin/blender",
        ])
        .unwrap();
        assert_eq!(
            cli.command,
            Command::Gpu {
                action: GpuAction::Apps {
                    action: GpuAppsAction::Enable {
                        app_id: "blender".to_string(),
                        name: Some("Blender".to_string()),
                        exec: Some("/usr/bin/blender".to_string()),
                    },
                },
            }
        );

        let cli =
            Cli::try_parse_from(["legion-cli", "gpu", "apps", "disable", "blender"]).unwrap();
        assert_eq!(
            cli.command,
            Command::Gpu {
                action: GpuAction::Apps {
                    action: GpuAppsAction::Disable {
                        app_id: "blender".to_string(),
                    },
                },
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "power-optimizer", "status"]).unwrap();
        assert_eq!(
            cli.command,
            Command::PowerOptimizer {
                action: PowerOptimizerAction::Status,
            }
        );

        let cli = Cli::try_parse_from(["legion-cli", "power-optimizer", "apply"]).unwrap();
        assert_eq!(
            cli.command,
            Command::PowerOptimizer {
                action: PowerOptimizerAction::Apply,
            }
        );

        let cli = Cli::try_parse_from([
            "legion-cli",
            "boost",
            "--duration-secs",
            "300",
            "--",
            "cargo",
            "build",
            "--release",
        ])
        .unwrap();
        assert_eq!(
            cli.command,
            Command::Boost {
                duration_secs: Some(300),
                command: vec![
                    "cargo".to_string(),
                    "build".to_string(),
                    "--release".to_string(),
                ],
            }
        );

        let cli =
            Cli::try_parse_from(["legion-cli", "hardware-probe", "--reprobe", "--json"]).unwrap();
        assert_eq!(
            cli.command,
            Command::HardwareProbe {
                reprobe: true,
                json: true,
            }
        );
    }

    #[test]
    fn parse_runtime_gpu_mode_aliases_and_reject_invalid() {
        assert_eq!(
            parse_runtime_gpu_mode("integrated"),
            Ok(RuntimeGpuMode::IntegratedOnly)
        );
        assert_eq!(
            parse_runtime_gpu_mode("hybrid"),
            Ok(RuntimeGpuMode::Hybrid)
        );
        assert_eq!(
            parse_runtime_gpu_mode("dedicated"),
            Ok(RuntimeGpuMode::DedicatedOffload)
        );
        assert!(parse_runtime_gpu_mode("invalid-mode").is_err());
    }

    #[test]
    fn parse_all_11_toggle_names_and_reject_invalid() {
        for (expected, slug, _label) in ALL_TOGGLES {
            assert_eq!(parse_toggle(slug), Ok(expected));
            assert_eq!(parse_toggle(&slug.to_uppercase()), Ok(expected));
            assert_eq!(parse_toggle(&slug.replace('-', "_")), Ok(expected));
            assert_eq!(toggle_slug(expected), slug);
        }
        assert!(parse_toggle("nonexistent-toggle").is_err());
    }

    #[test]
    fn parse_preset_aliases_and_reject_invalid() {
        assert_eq!(parse_preset_id("300w"), Ok(PresetId::Full300W));
        assert_eq!(parse_preset_id("c300"), Ok(PresetId::Full300W));
        assert_eq!(parse_preset_id("full300w"), Ok(PresetId::Full300W));
        assert_eq!(parse_preset_id("FULL-300W"), Ok(PresetId::Full300W));

        assert_eq!(parse_preset_id("245w"), Ok(PresetId::C245W));
        assert_eq!(parse_preset_id("c245"), Ok(PresetId::C245W));
        assert_eq!(parse_preset_id("C245W"), Ok(PresetId::C245W));

        assert_eq!(parse_preset_id("170w"), Ok(PresetId::Soft170W));
        assert_eq!(parse_preset_id("c170"), Ok(PresetId::Soft170W));
        assert_eq!(parse_preset_id("soft170w"), Ok(PresetId::Soft170W));
        assert_eq!(parse_preset_id("soft-170w"), Ok(PresetId::Soft170W));

        assert_eq!(parse_preset_id("140w"), Ok(PresetId::C140W));
        assert_eq!(parse_preset_id("c140"), Ok(PresetId::C140W));
        assert_eq!(parse_preset_id("C140W"), Ok(PresetId::C140W));
        assert_eq!(parse_preset_id("usb-c-140w"), Ok(PresetId::C140W));

        assert_eq!(parse_preset_id("battery"), Ok(PresetId::BatterySaver));
        assert_eq!(parse_preset_id("batterysaver"), Ok(PresetId::BatterySaver));
        assert_eq!(parse_preset_id("Battery-Saver"), Ok(PresetId::BatterySaver));

        assert_eq!(preset_slug(PresetId::Full300W), "300w");
        assert_eq!(preset_slug(PresetId::C245W), "245w");
        assert_eq!(preset_slug(PresetId::Soft170W), "170w");
        assert_eq!(preset_slug(PresetId::C140W), "140w");
        assert_eq!(preset_slug(PresetId::BatterySaver), "battery");

        assert!(parse_preset_id("999w").is_err());
    }

    #[test]
    fn parse_gpu_mode_aliases_and_cycles() {
        assert_eq!(parse_gpu_mode("hybrid"), Ok(GpuWorkingMode::Hybrid));
        assert_eq!(parse_gpu_mode("igpu"), Ok(GpuWorkingMode::HybridIgpuOnly));
        assert_eq!(
            parse_gpu_mode("hybrid-igpu-only"),
            Ok(GpuWorkingMode::HybridIgpuOnly)
        );
        assert_eq!(parse_gpu_mode("dgpu"), Ok(GpuWorkingMode::DedicatedGpu));
        assert!(parse_gpu_mode("egpu").is_err());

        assert_eq!(next_cycle_power_mode(PowerMode::Quiet), PowerMode::Balanced);
        assert_eq!(
            next_cycle_power_mode(PowerMode::Balanced),
            PowerMode::Performance
        );
        assert_eq!(
            next_cycle_power_mode(PowerMode::Performance),
            PowerMode::Quiet
        );
        assert_eq!(next_cycle_power_mode(PowerMode::Custom), PowerMode::Quiet);

        assert_eq!(
            next_cycle_kbd_light(KeyboardBacklight::Off),
            KeyboardBacklight::Low
        );
        assert_eq!(
            next_cycle_kbd_light(KeyboardBacklight::Low),
            KeyboardBacklight::High
        );
        assert_eq!(
            next_cycle_kbd_light(KeyboardBacklight::High),
            KeyboardBacklight::Off
        );
    }
}
