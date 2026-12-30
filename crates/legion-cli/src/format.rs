use std::fmt::Write as _;

use legion_core::{
    AppConfig, AutomationTrigger, Capabilities, DeviceState, DgpuPowerState, DiagnosticsBundle,
    GpuWorkingMode, KeyboardBacklight, PolicyWarning, PowerMode, PowerSource, Preset, PresetId,
    QuickAction, SoftLimits, Telemetry, ToggleStates,
};

use crate::cli::{preset_slug, ALL_TOGGLES};

pub fn power_source_label(source: PowerSource) -> &'static str {
    match source {
        PowerSource::AcFull => "AC (Full)",
        PowerSource::AcLowWattage => "AC (Low-Wattage)",
        PowerSource::AcUnknown => "AC (Unknown)",
        PowerSource::Battery => "Battery",
    }
}

pub fn power_mode_label(mode: PowerMode) -> &'static str {
    match mode {
        PowerMode::Quiet => "Quiet",
        PowerMode::Balanced => "Balanced",
        PowerMode::Performance => "Performance",
        PowerMode::Custom => "Custom",
    }
}

pub fn kbd_light_label(level: KeyboardBacklight) -> &'static str {
    match level {
        KeyboardBacklight::Off => "Off",
        KeyboardBacklight::Low => "Low",
        KeyboardBacklight::High => "High",
    }
}

pub fn gpu_mode_label(mode: GpuWorkingMode) -> &'static str {
    match mode {
        GpuWorkingMode::Hybrid => "Hybrid",
        GpuWorkingMode::HybridIgpuOnly => "iGPU Only",
        GpuWorkingMode::DedicatedGpu => "Dedicated GPU",
    }
}

pub fn dgpu_state_label(state: DgpuPowerState) -> &'static str {
    match state {
        DgpuPowerState::NotPresent => "Not Present",
        DgpuPowerState::PoweredOff => "Powered Off",
        DgpuPowerState::Suspended => "Suspended (D3cold)",
        DgpuPowerState::Active => "Active",
    }
}

pub fn format_soft_limits(limits: Option<SoftLimits>) -> String {
    match limits {
        Some(l) => match l.gpu_w {
            Some(gpu) => format!("CPU PL1 {}W / PL2 {}W, GPU {}W", l.cpu_pl1_w, l.cpu_pl2_w, gpu),
            None => format!("CPU PL1 {}W / PL2 {}W, GPU unlimited", l.cpu_pl1_w, l.cpu_pl2_w),
        },
        None => "none".to_string(),
    }
}

pub fn format_policy_warning(warning: &PolicyWarning) -> String {
    match warning {
        PolicyWarning::PerformanceOnLowWattage => {
            "Performance mode on low-wattage AC may exceed adapter limits".to_string()
        }
        PolicyWarning::CustomOnLowWattage => {
            "Custom mode on low-wattage AC may exceed adapter limits".to_string()
        }
        PolicyWarning::Exceeds170WBudget {
            estimated_w,
            budget_limit_w,
        } => format!(
            "Estimated power (~{estimated_w}W) exceeds the 170W adapter budget ({budget_limit_w}W)"
        ),
    }
}

fn format_minutes(mins: u32) -> String {
    let h = mins / 60;
    let m = mins % 60;
    if h > 0 {
        format!("{h}h {m:02}m")
    } else {
        format!("{m}m")
    }
}

fn format_model_name(state: &DeviceState) -> String {
    if state.device_info.model_name.trim().is_empty() {
        "Unknown Legion".to_string()
    } else if let Some(ref prod) = state.device_info.product_name {
        if !prod.trim().is_empty() && !state.device_info.model_name.contains(prod.trim()) {
            format!("{} ({})", state.device_info.model_name, prod.trim())
        } else {
            state.device_info.model_name.clone()
        }
    } else {
        state.device_info.model_name.clone()
    }
}

fn format_battery_summary(t: &Telemetry) -> String {
    let rate_str = if t.battery_rate_w > 0.05 {
        format!("+{:.1}W charging", t.battery_rate_w)
    } else if t.battery_rate_w < -0.05 {
        format!("{:.1}W discharging", t.battery_rate_w)
    } else {
        "0.0W idle".to_string()
    };
    let mut bat_parts = vec![format!("{}%", t.battery_percent), rate_str];
    if let Some(health) = t.battery_health_percent {
        bat_parts.push(format!("health {health:.1}%"));
    }
    if let (Some(now), Some(full)) = (t.battery_energy_now_wh, t.battery_energy_full_wh) {
        bat_parts.push(format!("{now:.1}/{full:.1} Wh"));
    }
    if let Some(cycles) = t.battery_cycle_count {
        bat_parts.push(format!("{cycles} cycles"));
    }
    if let Some(mins) = t.battery_time_remaining_mins {
        bat_parts.push(format!("~{} left", format_minutes(mins)));
    }
    bat_parts.join(" | ")
}

fn format_dgpu_inline(state: &DeviceState) -> String {
    let mut gpu_str = format!(
        "{} ({})",
        gpu_mode_label(state.gpu_mode),
        dgpu_state_label(state.dgpu_status.state)
    );
    if let Some(ref pstate) = state.dgpu_status.pstate {
        let _ = write!(gpu_str, ", {pstate}");
    }
    if !state.dgpu_status.active_processes.is_empty() {
        let names: Vec<&str> = state
            .dgpu_status
            .active_processes
            .iter()
            .map(|p| p.name.as_str())
            .collect();
        let _ = write!(gpu_str, " [procs: {}]", names.join(", "));
    }
    gpu_str
}

pub fn format_status(state: &DeviceState) -> String {
    let mut out = String::new();
    let t = &state.telemetry;

    let _ = writeln!(out, "Model:          {}", format_model_name(state));

    let mut source_str = power_source_label(t.power_source).to_string();
    if t.charger_low_wattage == Some(true) && t.power_source != PowerSource::AcLowWattage {
        source_str.push_str(" [low-wattage charger]");
    }
    let _ = writeln!(out, "Power Source:   {source_str}");

    let mut mode_str = power_mode_label(t.power_mode).to_string();
    if let Some(preset_id) = state.active_preset {
        let _ = write!(mode_str, " (preset: {})", preset_slug(preset_id));
    }
    if state.manual_override {
        mode_str.push_str(" [manual]");
    }
    if state.thermal_guard_step > 0 {
        let _ = write!(mode_str, " [thermal guard step {}]", state.thermal_guard_step);
    }
    let _ = writeln!(out, "Power Mode:     {mode_str}");

    let mut temps = vec![format!("CPU {:.1}°C", t.cpu_temp_c)];
    if let Some(gpu_c) = t.gpu_temp_c {
        temps.push(format!("GPU {gpu_c:.1}°C"));
    }
    if let Some(ic_c) = t.ic_temp_c {
        temps.push(format!("IC {ic_c:.1}°C"));
    }
    if let Some(nvme_c) = t.nvme_temp_c {
        temps.push(format!("NVMe {nvme_c:.1}°C"));
    }
    let _ = writeln!(out, "Temperatures:   {}", temps.join(", "));

    let _ = writeln!(
        out,
        "Fans:           Fan 1 {} RPM, Fan 2 {} RPM",
        t.fan1_rpm, t.fan2_rpm
    );

    let mut power_parts = Vec::new();
    if let Some(cpu_w) = t.cpu_package_w {
        power_parts.push(format!("CPU {cpu_w:.1}W"));
    }
    if let Some(gpu_w) = t.gpu_w {
        power_parts.push(format!("GPU {gpu_w:.1}W"));
    }
    if !power_parts.is_empty() {
        let _ = writeln!(out, "Power Draw:     {}", power_parts.join(", "));
    }

    let _ = writeln!(out, "Battery:        {}", format_battery_summary(t));
    let _ = writeln!(out, "dGPU Status:    {}", format_dgpu_inline(state));
    let _ = writeln!(
        out,
        "Kbd Light:      {}",
        kbd_light_label(state.keyboard_backlight)
    );

    let active_toggles: Vec<&str> = ALL_TOGGLES
        .iter()
        .filter_map(|&(toggle, slug, _)| {
            if state.toggles.get(toggle) {
                Some(slug)
            } else {
                None
            }
        })
        .collect();
    let toggles_str = if active_toggles.is_empty() {
        "none".to_string()
    } else {
        active_toggles.join(", ")
    };
    let _ = writeln!(out, "Active Toggles: {toggles_str}");
    let _ = writeln!(
        out,
        "Soft Limits:    {}",
        format_soft_limits(state.soft_limits)
    );

    out
}

pub fn format_presets(presets: &[Preset], active: Option<PresetId>) -> String {
    let mut out = String::new();
    for preset in presets {
        let marker = if active == Some(preset.id) { "*" } else { " " };
        let _ = writeln!(
            out,
            "{marker} {:<8} {:<20} mode={:<11} refresh={}Hz  limits={}",
            preset_slug(preset.id),
            preset.name,
            power_mode_label(preset.power_mode),
            preset.refresh_hz,
            format_soft_limits(preset.soft_limits)
        );
    }
    out
}

pub fn format_toggles(toggles: &ToggleStates, caps: &Capabilities) -> String {
    let mut out = String::new();
    for (toggle, slug, label) in ALL_TOGGLES {
        let status = if !caps.supports_toggle(toggle) {
            "unsupported"
        } else if toggles.get(toggle) {
            "on"
        } else {
            "off"
        };
        let _ = writeln!(out, "{slug:<16} {status:<12} ({label})");
    }
    out
}

pub fn format_gpu_status(state: &DeviceState, caps: &Capabilities) -> String {
    let mut out = String::new();
    let _ = writeln!(
        out,
        "GPU Mode:      {}{}",
        gpu_mode_label(state.gpu_mode),
        if caps.gpu_mode {
            ""
        } else {
            " (mode switching unsupported)"
        }
    );
    let _ = writeln!(
        out,
        "dGPU State:    {}",
        dgpu_state_label(state.dgpu_status.state)
    );
    if let Some(ref pstate) = state.dgpu_status.pstate {
        let _ = writeln!(out, "dGPU P-State:  {pstate}");
    }
    if state.dgpu_status.active_processes.is_empty() {
        out.push_str("Active Procs:  none\n");
    } else {
        out.push_str("Active Procs:\n");
        for proc in &state.dgpu_status.active_processes {
            match proc.memory_mb {
                Some(mb) => {
                    let _ = writeln!(out, "  - PID {} ({}, {} MiB)", proc.pid, proc.name, mb);
                }
                None => {
                    let _ = writeln!(out, "  - PID {} ({})", proc.pid, proc.name);
                }
            }
        }
    }
    out
}

pub fn format_quick_actions(actions: &[QuickAction]) -> String {
    if actions.is_empty() {
        return "No quick actions configured.\n".to_string();
    }
    let mut out = String::new();
    for qa in actions {
        let _ = writeln!(
            out,
            "{:<20} {:<24} ({} step(s))",
            qa.id,
            qa.name,
            qa.actions.len()
        );
    }
    out
}

fn format_trigger(trigger: &AutomationTrigger) -> String {
    match trigger {
        AutomationTrigger::AcConnected => "ac-connected".to_string(),
        AutomationTrigger::BatteryDisconnected => "battery-disconnected".to_string(),
        AutomationTrigger::AcFullConnected => "ac-full-connected".to_string(),
        AutomationTrigger::AcLowWattageConnected => "ac-low-wattage-connected".to_string(),
        AutomationTrigger::OnResume => "on-resume".to_string(),
        AutomationTrigger::BatteryPercentBelow { threshold } => {
            format!("battery-below({threshold}%)")
        }
        AutomationTrigger::BatteryPercentAbove { threshold } => {
            format!("battery-above({threshold}%)")
        }
        AutomationTrigger::ExternalDisplayConnected => "external-display-connected".to_string(),
        AutomationTrigger::ExternalDisplayDisconnected => {
            "external-display-disconnected".to_string()
        }
        AutomationTrigger::ProcessStarted { process_name } => {
            format!("process-started({process_name})")
        }
        AutomationTrigger::ProcessStopped { process_name } => {
            format!("process-stopped({process_name})")
        }
    }
}

pub fn format_rules(config: &AppConfig) -> String {
    let mut out = format!(
        "Automation: {}\n",
        if config.automation.enabled {
            "enabled"
        } else {
            "disabled"
        }
    );
    if config.automation.rules.is_empty() {
        out.push_str("No automation rules configured.\n");
        return out;
    }
    for rule in &config.automation.rules {
        let state = if rule.enabled { "enabled" } else { "disabled" };
        let startup = if rule.run_on_startup { ", startup" } else { "" };
        let _ = writeln!(
            out,
            "{:<22} {:<8} trigger={:<30} ({} step(s){startup})",
            rule.id,
            state,
            format_trigger(&rule.trigger),
            rule.actions.len()
        );
    }
    out
}

pub fn format_diagnostics(bundle: &DiagnosticsBundle) -> String {
    let mut out = String::new();
    let info = &bundle.device_info;

    let model = if !info.model_name.trim().is_empty() {
        info.model_name.as_str()
    } else if !bundle.capabilities.model_name.trim().is_empty() {
        bundle.capabilities.model_name.as_str()
    } else {
        "Unknown"
    };

    let _ = writeln!(out, "Model:         {model}");
    if let Some(ref product) = info.product_name {
        let _ = writeln!(out, "Product:       {product}");
    }
    let _ = writeln!(
        out,
        "BIOS:          {}",
        info.bios_version.as_deref().unwrap_or("unknown")
    );
    let _ = writeln!(
        out,
        "Kernel:        {}",
        info.kernel_version.as_deref().unwrap_or("unknown")
    );
    let _ = writeln!(
        out,
        "Daemon:        backend={}, protocol=v{}",
        bundle.backend, bundle.protocol_version
    );

    let drivers = if info.drivers_detected.is_empty() {
        "none".to_string()
    } else {
        info.drivers_detected.join(", ")
    };
    let _ = writeln!(out, "Drivers:       {drivers}");

    if info.conflicting_services.is_empty() {
        out.push_str("Conflicts:     none detected\n");
    } else {
        out.push_str("Conflicts:\n");
        for svc in &info.conflicting_services {
            match &svc.version {
                Some(ver) => {
                    let _ = writeln!(out, "  - {} ({ver}): {}", svc.name, svc.reason);
                }
                None => {
                    let _ = writeln!(out, "  - {}: {}", svc.name, svc.reason);
                }
            }
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use legion_core::{
        ConflictingService, DeviceInfo, DgpuProcess, DgpuStatus, FanCurve, Telemetry,
    };

    fn sample_state() -> DeviceState {
        DeviceState {
            telemetry: Telemetry {
                cpu_temp_c: 54.5,
                gpu_temp_c: Some(43.0),
                ic_temp_c: Some(39.0),
                fan1_rpm: 1800,
                fan2_rpm: 1800,
                cpu_package_w: Some(25.0),
                gpu_w: Some(10.0),
                battery_percent: 80,
                battery_rate_w: -12.5,
                power_source: PowerSource::Battery,
                power_mode: PowerMode::Balanced,
                battery_health_percent: Some(90.1),
                battery_energy_now_wh: Some(57.6),
                battery_energy_full_wh: Some(72.1),
                battery_cycle_count: Some(225),
                battery_time_remaining_mins: Some(210),
                nvme_temp_c: Some(41.0),
                ..Telemetry::default()
            },
            toggles: ToggleStates {
                conservation: true,
                fn_lock: true,
                ..ToggleStates::default()
            },
            keyboard_backlight: KeyboardBacklight::Low,
            active_preset: Some(PresetId::Soft170W),
            soft_limits: Some(SoftLimits {
                cpu_pl1_w: 40,
                cpu_pl2_w: 55,
                gpu_w: Some(80),
            }),
            manual_override: false,
            thermal_guard_step: 0,
            target_refresh_hz: 165,
            fan_curve: FanCurve::default(),
            gpu_mode: GpuWorkingMode::Hybrid,
            dgpu_status: DgpuStatus {
                state: DgpuPowerState::Suspended,
                pstate: Some("P8".to_string()),
                active_processes: vec![],
            },
            device_info: DeviceInfo {
                model_name: "Legion Y9000P IAH7H".to_string(),
                product_name: Some("82RF".to_string()),
                bios_version: Some("J2CN61WW".to_string()),
                kernel_version: Some("7.0.0-48-generic".to_string()),
                drivers_detected: vec![
                    "ideapad_laptop".to_string(),
                    "lenovo_wmi_gamezone".to_string(),
                ],
                conflicting_services: vec![ConflictingService {
                    name: "thermald".to_string(),
                    version: Some("2.5.11".to_string()),
                    reason: "May contend on RAPL power limits".to_string(),
                }],
            },
        }
    }

    #[test]
    fn format_status_includes_key_sections() {
        let state = sample_state();
        let text = format_status(&state);
        assert!(text.contains("Legion Y9000P IAH7H (82RF)"));
        assert!(text.contains("Battery"));
        assert!(text.contains("Balanced (preset: 170w)"));
        assert!(text.contains("CPU 54.5°C"));
        assert!(text.contains("Fan 1 1800 RPM"));
        assert!(text.contains("health 90.1%"));
        assert!(text.contains("Hybrid (Suspended (D3cold)), P8"));
        assert!(text.contains("conservation, fn-lock"));
        assert!(text.contains("CPU PL1 40W / PL2 55W, GPU 80W"));
    }

    #[test]
    fn format_toggles_marks_unsupported_capabilities() {
        let caps = Capabilities {
            conservation: true,
            fn_lock: true,
            ..Capabilities::default()
        };

        let toggles = ToggleStates {
            conservation: true,
            fn_lock: false,
            ..ToggleStates::default()
        };

        let text = format_toggles(&toggles, &caps);
        assert!(text.contains("conservation     on"));
        assert!(text.contains("fn-lock          off"));
        assert!(text.contains("overdrive        unsupported"));
        assert!(text.contains("lid-logo-light   unsupported"));
    }

    #[test]
    fn format_diagnostics_lists_drivers_and_conflicts() {
        let state = sample_state();
        let bundle = DiagnosticsBundle {
            protocol_version: 1,
            backend: "linux".to_string(),
            device_info: state.device_info.clone(),
            capabilities: Capabilities::default(),
            state,
            config: AppConfig::default(),
            collected_at_ms: 12345,
        };
        let text = format_diagnostics(&bundle);
        assert!(text.contains("Legion Y9000P IAH7H"));
        assert!(text.contains("J2CN61WW"));
        assert!(text.contains("7.0.0-48-generic"));
        assert!(text.contains("ideapad_laptop, lenovo_wmi_gamezone"));
        assert!(text.contains("thermald (2.5.11): May contend on RAPL power limits"));
    }

    #[test]
    fn format_gpu_status_lists_active_processes() {
        let mut state = sample_state();
        state.dgpu_status = DgpuStatus {
            state: DgpuPowerState::Active,
            pstate: Some("P0".to_string()),
            active_processes: vec![DgpuProcess {
                pid: 4242,
                name: "blender".to_string(),
                memory_mb: Some(512),
            }],
        };
        let text = format_gpu_status(&state, &Capabilities::default());
        assert!(text.contains("PID 4242 (blender, 512 MiB)"));
    }
}
