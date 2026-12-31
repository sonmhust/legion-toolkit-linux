use std::collections::HashSet;

use crate::config::{
    AppConfig, AutomationAction, AutomationTrigger, QuickAction, ThermalGuardConfig,
};
use crate::ipc::{PolicyError, PolicyWarning};
use crate::models::{PowerMode, PowerSource, PresetId, SoftLimits, Toggle, ToggleStates};
use crate::presets::{check_170w_budget, ensure_default_presets, find_preset, preset_for_source};

pub const CPU_PL1_MIN_W: u32 = 5;
pub const CPU_PL1_MAX_W: u32 = 115;
pub const CPU_PL2_MAX_W: u32 = 115;
pub const GPU_MIN_W: u32 = 40;
pub const GPU_MAX_W: u32 = 140;
pub const DISPLAY_SCALE_MIN_PERCENT: u16 = 50;
pub const DISPLAY_SCALE_MAX_PERCENT: u16 = 300;
pub const AUTOMATION_DELAY_MAX_MS: u32 = 30_000;
pub const BATTERY_TRIGGER_MIN_PERCENT: u8 = 5;
pub const BATTERY_TRIGGER_MAX_PERCENT: u8 = 95;

pub const DEFAULT_FULL_BASELINE: SoftLimits = SoftLimits {
    cpu_pl1_w: CPU_PL1_MAX_W,
    cpu_pl2_w: CPU_PL2_MAX_W,
    gpu_w: Some(GPU_MAX_W),
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplicationOrder {
    /// Apply soft limits first, then set power mode (used when stepping power down).
    SoftLimitsFirst,
    /// Set power mode first, then apply or clear soft limits (used when stepping power up).
    PowerModeFirst,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThermalGuardTransition {
    SteppedDown { step: u8, reduction_w: u32 },
    Recovered { step: u8, reduction_w: u32 },
}

fn source_for_preset(id: PresetId) -> PowerSource {
    match id {
        PresetId::Full300W | PresetId::C245W => PowerSource::AcFull,
        PresetId::Soft170W | PresetId::C140W => PowerSource::AcLowWattage,
        PresetId::BatterySaver => PowerSource::Battery,
    }
}

pub struct PolicyEngine;

impl PolicyEngine {
    /// Validates whether `mode` is permitted on `source` under `config`.
    ///
    /// # Errors
    /// Returns [`PolicyError::BlockedOnBattery`], [`PolicyError::BlockedPerformanceOnBattery`],
    /// or [`PolicyError::BlockedOnLowWattage`] when the mode is disallowed on `source`.
    pub fn validate_power_mode(
        config: &AppConfig,
        source: PowerSource,
        mode: PowerMode,
    ) -> Result<Option<PolicyWarning>, PolicyError> {
        match (source, mode) {
            (PowerSource::AcFull, _)
            | (
                PowerSource::AcLowWattage | PowerSource::AcUnknown | PowerSource::Battery,
                PowerMode::Quiet | PowerMode::Balanced,
            ) => Ok(None),

            (PowerSource::AcLowWattage | PowerSource::AcUnknown, PowerMode::Performance) => {
                Ok(Some(PolicyWarning::PerformanceOnLowWattage))
            }

            (PowerSource::AcLowWattage | PowerSource::AcUnknown, PowerMode::Custom) => {
                if config.allow_custom_on_low_wattage {
                    Ok(Some(PolicyWarning::CustomOnLowWattage))
                } else {
                    Err(PolicyError::BlockedOnLowWattage)
                }
            }

            (PowerSource::Battery, PowerMode::Performance) => {
                if config.allow_performance_on_battery {
                    Ok(None)
                } else {
                    Err(PolicyError::BlockedPerformanceOnBattery)
                }
            }

            // Hard hardware lock on J2CN: NEVER overridable via config.
            (PowerSource::Battery, PowerMode::Custom) => Err(PolicyError::BlockedOnBattery),
        }
    }

    /// Validates and clamps CPU/GPU soft power limits into safe hardware ranges.
    ///
    /// # Errors
    /// Returns [`PolicyError::OutOfRange`] if `cpu_pl2_w < cpu_pl1_w`.
    pub fn clamp_and_validate_soft_limits(limits: SoftLimits) -> Result<SoftLimits, PolicyError> {
        if limits.cpu_pl2_w < limits.cpu_pl1_w {
            return Err(PolicyError::OutOfRange {
                field: "cpu_pl2_w".to_string(),
                min: i64::from(limits.cpu_pl1_w),
                max: i64::from(CPU_PL2_MAX_W),
                actual: i64::from(limits.cpu_pl2_w),
            });
        }

        let cpu_pl1_w = limits.cpu_pl1_w.clamp(CPU_PL1_MIN_W, CPU_PL1_MAX_W);
        let cpu_pl2_w = limits.cpu_pl2_w.clamp(cpu_pl1_w, CPU_PL2_MAX_W);
        let gpu_w = limits.gpu_w.map(|g| g.clamp(GPU_MIN_W, GPU_MAX_W));

        Ok(SoftLimits {
            cpu_pl1_w,
            cpu_pl2_w,
            gpu_w,
        })
    }

    #[must_use]
    pub fn resolve_toggle_sequence(
        current: &ToggleStates,
        toggle: Toggle,
        on: bool,
    ) -> Vec<(Toggle, bool)> {
        if !on {
            return vec![(toggle, false)];
        }

        match toggle {
            Toggle::RapidCharge if current.conservation => {
                vec![(Toggle::Conservation, false), (Toggle::RapidCharge, true)]
            }
            Toggle::Conservation if current.rapid_charge => {
                vec![(Toggle::RapidCharge, false), (Toggle::Conservation, true)]
            }
            _ => vec![(toggle, true)],
        }
    }

    /// Validates that mutually exclusive hardware toggles are not simultaneously enabled.
    ///
    /// # Errors
    /// Returns [`PolicyError::MutuallyExclusive`] if both `conservation` and `rapid_charge` are on.
    pub fn validate_toggles(states: &ToggleStates) -> Result<(), PolicyError> {
        if states.conservation && states.rapid_charge {
            return Err(PolicyError::MutuallyExclusive {
                requested: Toggle::RapidCharge,
                conflicts_with: Toggle::Conservation,
            });
        }
        Ok(())
    }

    #[must_use]
    pub fn is_power_down_transition(from: PowerSource, to: PowerSource) -> bool {
        fn tier(source: PowerSource) -> u8 {
            match source {
                PowerSource::Battery => 0,
                PowerSource::AcLowWattage | PowerSource::AcUnknown => 1,
                PowerSource::AcFull => 2,
            }
        }
        tier(to) < tier(from)
    }

    #[must_use]
    pub fn application_order(from: PowerSource, to: PowerSource) -> ApplicationOrder {
        if Self::is_power_down_transition(from, to) {
            ApplicationOrder::SoftLimitsFirst
        } else {
            ApplicationOrder::PowerModeFirst
        }
    }

    fn validate_display_resolution(width: u32, height: u32) -> Result<(), PolicyError> {
        if width == 0 {
            return Err(PolicyError::OutOfRange {
                field: "resolution_width".to_string(),
                min: 1,
                max: i64::from(u32::MAX),
                actual: 0,
            });
        }
        if height == 0 {
            return Err(PolicyError::OutOfRange {
                field: "resolution_height".to_string(),
                min: 1,
                max: i64::from(u32::MAX),
                actual: 0,
            });
        }
        Ok(())
    }

    fn validate_refresh_rate(hz: u32) -> Result<(), PolicyError> {
        if hz == 0 || hz > 500 {
            return Err(PolicyError::OutOfRange {
                field: "refresh_hz".to_string(),
                min: 1,
                max: 500,
                actual: i64::from(hz),
            });
        }
        Ok(())
    }

    fn validate_delay_ms(ms: u32) -> Result<(), PolicyError> {
        if ms > AUTOMATION_DELAY_MAX_MS {
            return Err(PolicyError::OutOfRange {
                field: "delay_ms".to_string(),
                min: 0,
                max: i64::from(AUTOMATION_DELAY_MAX_MS),
                actual: i64::from(ms),
            });
        }
        Ok(())
    }

    fn validate_non_empty(field: &str, value: &str) -> Result<(), PolicyError> {
        if value.trim().is_empty() {
            return Err(PolicyError::InvalidValue {
                field: field.to_string(),
                reason: "must not be empty".to_string(),
            });
        }
        Ok(())
    }

    fn default_rule_id(trigger: &AutomationTrigger) -> &'static str {
        match trigger {
            AutomationTrigger::AcConnected => "ac_connected",
            AutomationTrigger::BatteryDisconnected => "battery_disconnected",
            AutomationTrigger::AcFullConnected => "ac_full_connected",
            AutomationTrigger::AcLowWattageConnected => "ac_low_wattage_connected",
            AutomationTrigger::OnResume => "on_resume",
            AutomationTrigger::BatteryPercentBelow { .. } => "battery_below",
            AutomationTrigger::BatteryPercentAbove { .. } => "battery_above",
            AutomationTrigger::ExternalDisplayConnected => "external_display_connected",
            AutomationTrigger::ExternalDisplayDisconnected => "external_display_disconnected",
            AutomationTrigger::ProcessStarted { .. } => "process_started",
            AutomationTrigger::ProcessStopped { .. } => "process_stopped",
        }
    }

    fn deduplicate_id(seen: &mut HashSet<String>, base: &str, start_suffix: usize) -> String {
        let mut candidate = base.to_string();
        if !seen.insert(candidate.clone()) {
            let mut suffix = start_suffix;
            loop {
                candidate = format!("{base}_{suffix}");
                if seen.insert(candidate.clone()) {
                    break;
                }
                suffix += 1;
            }
        }
        candidate
    }

    /// Validates an automation rule trigger's parameters.
    ///
    /// # Errors
    /// Returns [`PolicyError::OutOfRange`] for out-of-bounds battery thresholds or
    /// [`PolicyError::InvalidValue`] for an empty process name.
    pub fn validate_automation_trigger(trigger: &AutomationTrigger) -> Result<(), PolicyError> {
        match trigger {
            AutomationTrigger::BatteryPercentBelow { threshold }
            | AutomationTrigger::BatteryPercentAbove { threshold } => {
                if !(BATTERY_TRIGGER_MIN_PERCENT..=BATTERY_TRIGGER_MAX_PERCENT).contains(threshold)
                {
                    return Err(PolicyError::OutOfRange {
                        field: "battery_threshold".to_string(),
                        min: i64::from(BATTERY_TRIGGER_MIN_PERCENT),
                        max: i64::from(BATTERY_TRIGGER_MAX_PERCENT),
                        actual: i64::from(*threshold),
                    });
                }
            }
            AutomationTrigger::ProcessStarted { process_name }
            | AutomationTrigger::ProcessStopped { process_name } => {
                Self::validate_non_empty("process_name", process_name)?;
            }
            AutomationTrigger::AcConnected
            | AutomationTrigger::BatteryDisconnected
            | AutomationTrigger::AcFullConnected
            | AutomationTrigger::AcLowWattageConnected
            | AutomationTrigger::OnResume
            | AutomationTrigger::ExternalDisplayConnected
            | AutomationTrigger::ExternalDisplayDisconnected => {}
        }
        Ok(())
    }

    fn validate_apply_preset_action(
        config: &AppConfig,
        source: PowerSource,
        preset_id: PresetId,
    ) -> Result<Option<PolicyWarning>, PolicyError> {
        let preset = find_preset(config, preset_id);
        let mode_warning = Self::validate_power_mode(config, source, preset.power_mode)?;
        if mode_warning.is_some() {
            return Ok(mode_warning);
        }
        if matches!(source, PowerSource::AcLowWattage | PowerSource::AcUnknown) {
            if let Some(ref limits) = preset.soft_limits {
                return Ok(check_170w_budget(limits));
            }
        }
        Ok(None)
    }

    /// Validates an automation action against `config` and the current `source`.
    ///
    /// # Errors
    /// Returns [`PolicyError`] if the action violates power-mode policy or contains
    /// out-of-range or empty parameters.
    pub fn validate_automation_action(
        config: &AppConfig,
        source: PowerSource,
        action: &AutomationAction,
    ) -> Result<Option<PolicyWarning>, PolicyError> {
        match action {
            AutomationAction::PowerMode { mode } => {
                Self::validate_power_mode(config, source, *mode)
            }
            AutomationAction::ApplyPreset { preset_id } => {
                Self::validate_apply_preset_action(config, source, *preset_id)
            }
            AutomationAction::DisplayBrightness { percent } => {
                if *percent > 100 {
                    return Err(PolicyError::OutOfRange {
                        field: "display_brightness_percent".to_string(),
                        min: 0,
                        max: 100,
                        actual: i64::from(*percent),
                    });
                }
                Ok(None)
            }
            AutomationAction::DisplayScale { percent } => {
                if !(DISPLAY_SCALE_MIN_PERCENT..=DISPLAY_SCALE_MAX_PERCENT).contains(percent) {
                    return Err(PolicyError::OutOfRange {
                        field: "display_scale_percent".to_string(),
                        min: i64::from(DISPLAY_SCALE_MIN_PERCENT),
                        max: i64::from(DISPLAY_SCALE_MAX_PERCENT),
                        actual: i64::from(*percent),
                    });
                }
                Ok(None)
            }
            AutomationAction::DisplayResolution { width, height } => {
                Self::validate_display_resolution(*width, *height)?;
                Ok(None)
            }
            AutomationAction::DisplayRefreshRate { hz } => {
                Self::validate_refresh_rate(*hz)?;
                Ok(None)
            }
            AutomationAction::Delay { ms } => {
                Self::validate_delay_ms(*ms)?;
                Ok(None)
            }
            AutomationAction::Notify { title, .. } => {
                Self::validate_non_empty("title", title)?;
                Ok(None)
            }
            AutomationAction::RunCommand { command, .. } => {
                Self::validate_non_empty("command", command)?;
                Ok(None)
            }
            AutomationAction::GpuMode { .. }
            | AutomationAction::SetRuntimeGpuMode { .. }
            | AutomationAction::ApplyPowerOptimizer
            | AutomationAction::KeyboardLight { .. }
            | AutomationAction::SetToggle { .. }
            | AutomationAction::DeactivateGpu
            | AutomationAction::TurnOffDisplay
            | AutomationAction::AudioMute { .. } => Ok(None),
        }
    }

    /// Validates a quick action and all of its steps against `config` and `source`.
    ///
    /// # Errors
    /// Returns [`PolicyError`] if the quick action's `id`/`name` is empty or any step is invalid.
    pub fn validate_quick_action(
        config: &AppConfig,
        source: PowerSource,
        quick_action: &QuickAction,
    ) -> Result<Vec<PolicyWarning>, PolicyError> {
        Self::validate_non_empty("quick_action_id", &quick_action.id)?;
        Self::validate_non_empty("quick_action_name", &quick_action.name)?;

        let mut warnings = Vec::new();
        for action in &quick_action.actions {
            if let Some(warning) = Self::validate_automation_action(config, source, action)? {
                warnings.push(warning);
            }
        }
        Ok(warnings)
    }

    fn sanitize_config_action(action: &mut AutomationAction) -> Result<(), PolicyError> {
        match action {
            AutomationAction::DisplayBrightness { percent } => {
                *percent = (*percent).min(100);
            }
            AutomationAction::DisplayScale { percent } => {
                *percent = (*percent).clamp(DISPLAY_SCALE_MIN_PERCENT, DISPLAY_SCALE_MAX_PERCENT);
            }
            AutomationAction::DisplayResolution { width, height } => {
                Self::validate_display_resolution(*width, *height)?;
            }
            AutomationAction::DisplayRefreshRate { hz } => {
                Self::validate_refresh_rate(*hz)?;
            }
            AutomationAction::Delay { ms } => {
                Self::validate_delay_ms(*ms)?;
            }
            AutomationAction::Notify { title, .. } => {
                Self::validate_non_empty("title", title)?;
            }
            AutomationAction::RunCommand { command, .. } => {
                Self::validate_non_empty("command", command)?;
            }
            // Allow PowerMode::Custom / ApplyPreset in config rules & QuickActions;
            // runtime enforces J2CN battery block + skip + warning during execution.
            AutomationAction::PowerMode { .. }
            | AutomationAction::ApplyPreset { .. }
            | AutomationAction::GpuMode { .. }
            | AutomationAction::SetRuntimeGpuMode { .. }
            | AutomationAction::ApplyPowerOptimizer
            | AutomationAction::KeyboardLight { .. }
            | AutomationAction::SetToggle { .. }
            | AutomationAction::DeactivateGpu
            | AutomationAction::TurnOffDisplay
            | AutomationAction::AudioMute { .. } => {}
        }
        Ok(())
    }

    /// Validates and normalizes a complete [`AppConfig`], ensuring default presets exist,
    /// clamping soft limits, deduplicating rule/quick-action IDs, and validating fan curves
    /// and automation parameters.
    ///
    /// # Errors
    /// Returns [`PolicyError`] if any preset, fan curve, automation rule, or quick action is invalid.
    pub fn validate_config(config: &AppConfig) -> Result<AppConfig, PolicyError> {
        let mut sanitized = config.clone();
        ensure_default_presets(&mut sanitized);
        for preset in &sanitized.presets {
            Self::validate_power_mode(
                &sanitized,
                source_for_preset(preset.id),
                preset.power_mode,
            )?;
        }
        for preset in &mut sanitized.presets {
            if let Some(limits) = preset.soft_limits {
                preset.soft_limits = Some(Self::clamp_and_validate_soft_limits(limits)?);
            }
        }
        if let Some(ref curve) = sanitized.saved_fan_curve {
            curve.validate()?;
        }

        // Clamp built-in TLP power optimizer settings to safe hardware bounds.
        sanitized.power_optimizer.ac.cpu_max_perf_pct =
            sanitized.power_optimizer.ac.cpu_max_perf_pct.clamp(10, 100);
        sanitized.power_optimizer.battery.cpu_max_perf_pct = sanitized
            .power_optimizer
            .battery
            .cpu_max_perf_pct
            .clamp(10, 100);
        sanitized.power_optimizer.build_boost_battery_pct = sanitized
            .power_optimizer
            .build_boost_battery_pct
            .clamp(20, 100);
        sanitized.power_optimizer.ac.pcore_max_freq_mhz = sanitized
            .power_optimizer
            .ac
            .pcore_max_freq_mhz
            .map(|m| m.clamp(800, 6000));
        sanitized.power_optimizer.battery.pcore_max_freq_mhz = sanitized
            .power_optimizer
            .battery
            .pcore_max_freq_mhz
            .map(|m| m.clamp(800, 6000));
        sanitized.power_optimizer.ac.dirty_writeback_centisecs = sanitized
            .power_optimizer
            .ac
            .dirty_writeback_centisecs
            .clamp(100, 6000);
        sanitized.power_optimizer.battery.dirty_writeback_centisecs = sanitized
            .power_optimizer
            .battery
            .dirty_writeback_centisecs
            .clamp(100, 6000);

        let mut seen_rule_ids = HashSet::new();
        for (idx, rule) in sanitized.automation.rules.iter_mut().enumerate() {
            Self::validate_automation_trigger(&rule.trigger)?;

            let trimmed = rule.id.trim();
            let base = if trimmed.is_empty() {
                Self::default_rule_id(&rule.trigger)
            } else {
                trimmed
            };
            rule.id = Self::deduplicate_id(&mut seen_rule_ids, base, idx);

            for action in &mut rule.actions {
                Self::sanitize_config_action(action)?;
            }
        }

        let mut seen_quick_action_ids = HashSet::new();
        for (idx, qa) in sanitized.quick_actions.iter_mut().enumerate() {
            Self::validate_non_empty("quick_action_id", &qa.id)?;
            Self::validate_non_empty("quick_action_name", &qa.name)?;

            let base = qa.id.trim().to_string();
            qa.id = Self::deduplicate_id(&mut seen_quick_action_ids, &base, idx);
            qa.name = qa.name.trim().to_string();

            for action in &mut qa.actions {
                Self::sanitize_config_action(action)?;
            }
        }

        Ok(sanitized)
    }
}

#[derive(Debug, Clone)]
pub struct PowerSourceDebouncer {
    stable_source: PowerSource,
    pending: Option<(PowerSource, u64)>,
    debounce_ms: u64,
}

impl PowerSourceDebouncer {
    #[must_use]
    pub fn new(initial_source: PowerSource, debounce_ms: u64) -> Self {
        Self {
            stable_source: initial_source,
            pending: None,
            debounce_ms,
        }
    }

    #[must_use]
    pub fn stable_source(&self) -> PowerSource {
        self.stable_source
    }

    pub fn set_debounce_ms(&mut self, debounce_ms: u64) {
        self.debounce_ms = debounce_ms;
    }

    pub fn evaluate(&mut self, source: PowerSource, now_ms: u64) -> Option<PresetId> {
        if source == self.stable_source {
            self.pending = None;
            return None;
        }

        match self.pending {
            Some((pending_source, first_seen_ms)) if pending_source == source => {
                if now_ms < first_seen_ms {
                    self.pending = Some((source, now_ms));
                    return None;
                }
                if now_ms - first_seen_ms >= self.debounce_ms {
                    self.stable_source = source;
                    self.pending = None;
                    Some(preset_for_source(source))
                } else {
                    None
                }
            }
            _ => {
                if self.debounce_ms == 0 {
                    self.stable_source = source;
                    self.pending = None;
                    Some(preset_for_source(source))
                } else {
                    self.pending = Some((source, now_ms));
                    None
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ThermalGuard {
    config: ThermalGuardConfig,
    step: u8,
    hot_since_ms: Option<u64>,
    cool_since_ms: Option<u64>,
}

impl ThermalGuard {
    #[must_use]
    pub fn new(config: ThermalGuardConfig) -> Self {
        Self {
            config,
            step: 0,
            hot_since_ms: None,
            cool_since_ms: None,
        }
    }

    #[must_use]
    pub fn step(&self) -> u8 {
        self.step
    }

    #[must_use]
    pub fn config(&self) -> &ThermalGuardConfig {
        &self.config
    }

    pub fn reset(&mut self) {
        self.step = 0;
        self.hot_since_ms = None;
        self.cool_since_ms = None;
    }

    pub fn update_config(&mut self, config: ThermalGuardConfig) {
        self.config = config;
        if !self.config.enabled {
            self.reset();
        } else if self.step > self.config.max_steps {
            self.step = self.config.max_steps;
        }
    }

    pub fn evaluate(
        &mut self,
        cpu_temp_c: f32,
        gpu_temp_c: Option<f32>,
        now_ms: u64,
    ) -> Option<ThermalGuardTransition> {
        if !self.config.enabled {
            self.hot_since_ms = None;
            self.cool_since_ms = None;
            if self.step > 0 {
                self.step = 0;
                return Some(ThermalGuardTransition::Recovered {
                    step: 0,
                    reduction_w: 0,
                });
            }
            return None;
        }

        let hot = cpu_temp_c >= self.config.cpu_trigger_c
            || gpu_temp_c.is_some_and(|g| g >= self.config.gpu_trigger_c);

        let cool = cpu_temp_c < (self.config.cpu_trigger_c - self.config.hysteresis_c)
            && gpu_temp_c
                .is_none_or(|g| g < (self.config.gpu_trigger_c - self.config.hysteresis_c));

        if hot {
            self.cool_since_ms = None;
            if self.step < self.config.max_steps {
                let start = match self.hot_since_ms {
                    Some(ts) if now_ms >= ts => ts,
                    _ => {
                        self.hot_since_ms = Some(now_ms);
                        now_ms
                    }
                };
                if now_ms - start >= self.config.trigger_duration_ms {
                    self.step += 1;
                    self.hot_since_ms = Some(now_ms);
                    return Some(ThermalGuardTransition::SteppedDown {
                        step: self.step,
                        reduction_w: u32::from(self.step).saturating_mul(self.config.step_w),
                    });
                }
            } else {
                self.hot_since_ms = None;
            }
        } else if cool {
            self.hot_since_ms = None;
            if self.step > 0 {
                let start = match self.cool_since_ms {
                    Some(ts) if now_ms >= ts => ts,
                    _ => {
                        self.cool_since_ms = Some(now_ms);
                        now_ms
                    }
                };
                if now_ms - start >= self.config.recovery_duration_ms {
                    self.step -= 1;
                    self.cool_since_ms = if self.step > 0 { Some(now_ms) } else { None };
                    return Some(ThermalGuardTransition::Recovered {
                        step: self.step,
                        reduction_w: u32::from(self.step).saturating_mul(self.config.step_w),
                    });
                }
            } else {
                self.cool_since_ms = None;
            }
        } else {
            self.hot_since_ms = None;
            self.cool_since_ms = None;
        }

        None
    }
}

/// Applies the active Thermal Guard reduction on top of `baseline`.
/// When `step == 0`, returns `baseline` unmodified (so `None` stays `None`,
/// instructing the caller to call `clear_soft_limits()`).
#[must_use]
pub fn apply_thermal_guard_reduction(
    baseline: Option<SoftLimits>,
    step: u8,
    step_w: u32,
) -> Option<SoftLimits> {
    if step == 0 {
        return baseline;
    }

    let base = baseline.unwrap_or(DEFAULT_FULL_BASELINE);
    let reduction = u32::from(step).saturating_mul(step_w);

    let cpu_pl1_w = base
        .cpu_pl1_w
        .saturating_sub(reduction)
        .clamp(CPU_PL1_MIN_W, CPU_PL1_MAX_W);
    let cpu_pl2_w = base
        .cpu_pl2_w
        .saturating_sub(reduction)
        .clamp(cpu_pl1_w, CPU_PL2_MAX_W);
    let gpu_w = base
        .gpu_w
        .map(|g| g.saturating_sub(reduction).clamp(GPU_MIN_W, GPU_MAX_W));

    Some(SoftLimits {
        cpu_pl1_w,
        cpu_pl2_w,
        gpu_w,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fan_curve::FanCurve;
    use crate::presets::check_170w_budget;

    #[test]
    fn custom_is_unconditionally_blocked_on_battery() {
        let config = AppConfig {
            allow_performance_on_battery: true,
            allow_custom_on_low_wattage: true,
            ..Default::default()
        };

        assert_eq!(
            PolicyEngine::validate_power_mode(&config, PowerSource::Battery, PowerMode::Custom),
            Err(PolicyError::BlockedOnBattery)
        );
        // Performance is allowed when config flag is enabled.
        assert_eq!(
            PolicyEngine::validate_power_mode(&config, PowerSource::Battery, PowerMode::Performance),
            Ok(None)
        );
    }

    #[test]
    fn power_mode_matrix_defaults() {
        let config = AppConfig::default();

        assert_eq!(
            PolicyEngine::validate_power_mode(&config, PowerSource::AcFull, PowerMode::Custom),
            Ok(None)
        );
        assert_eq!(
            PolicyEngine::validate_power_mode(
                &config,
                PowerSource::AcLowWattage,
                PowerMode::Performance
            ),
            Ok(Some(PolicyWarning::PerformanceOnLowWattage))
        );
        assert_eq!(
            PolicyEngine::validate_power_mode(
                &config,
                PowerSource::AcUnknown,
                PowerMode::Custom
            ),
            Err(PolicyError::BlockedOnLowWattage)
        );
        assert_eq!(
            PolicyEngine::validate_power_mode(
                &config,
                PowerSource::Battery,
                PowerMode::Performance
            ),
            Err(PolicyError::BlockedPerformanceOnBattery)
        );
    }

    #[test]
    fn preset_selection_and_debouncer_behavior() {
        assert_eq!(preset_for_source(PowerSource::AcFull), PresetId::Full300W);
        assert_eq!(
            preset_for_source(PowerSource::AcLowWattage),
            PresetId::Soft170W
        );
        assert_eq!(preset_for_source(PowerSource::AcUnknown), PresetId::Soft170W);
        assert_eq!(
            preset_for_source(PowerSource::Battery),
            PresetId::BatterySaver
        );

        assert!(PolicyEngine::is_power_down_transition(
            PowerSource::AcFull,
            PowerSource::AcLowWattage
        ));
        assert!(PolicyEngine::is_power_down_transition(
            PowerSource::AcLowWattage,
            PowerSource::Battery
        ));
        assert!(!PolicyEngine::is_power_down_transition(
            PowerSource::Battery,
            PowerSource::AcFull
        ));

        let mut debouncer = PowerSourceDebouncer::new(PowerSource::AcFull, 3000);
        // Transient flip < 3000ms is ignored.
        assert_eq!(debouncer.evaluate(PowerSource::AcLowWattage, 1000), None);
        assert_eq!(debouncer.evaluate(PowerSource::AcLowWattage, 3999), None);
        // Reverts before 3000ms.
        assert_eq!(debouncer.evaluate(PowerSource::AcFull, 4000), None);
        assert_eq!(debouncer.stable_source(), PowerSource::AcFull);

        // Sustained transition >= 3000ms succeeds.
        assert_eq!(debouncer.evaluate(PowerSource::AcLowWattage, 5000), None);
        assert_eq!(
            debouncer.evaluate(PowerSource::AcLowWattage, 8000),
            Some(PresetId::Soft170W)
        );
        assert_eq!(debouncer.stable_source(), PowerSource::AcLowWattage);

        // Next sustained transition to Battery.
        assert_eq!(debouncer.evaluate(PowerSource::Battery, 9000), None);
        assert_eq!(debouncer.evaluate(PowerSource::Battery, 11999), None);
        assert_eq!(
            debouncer.evaluate(PowerSource::Battery, 12000),
            Some(PresetId::BatterySaver)
        );
        assert_eq!(debouncer.stable_source(), PowerSource::Battery);
    }

    #[test]
    fn soft_limits_clamp_and_reject_pl2_below_pl1() {
        assert_eq!(
            PolicyEngine::clamp_and_validate_soft_limits(SoftLimits {
                cpu_pl1_w: 50,
                cpu_pl2_w: 40,
                gpu_w: Some(80),
            }),
            Err(PolicyError::OutOfRange {
                field: "cpu_pl2_w".to_string(),
                min: 50,
                max: 115,
                actual: 40,
            })
        );

        assert_eq!(
            PolicyEngine::clamp_and_validate_soft_limits(SoftLimits {
                cpu_pl1_w: 4,
                cpu_pl2_w: 200,
                gpu_w: Some(200),
            }),
            Ok(SoftLimits {
                cpu_pl1_w: 5,
                cpu_pl2_w: 115,
                gpu_w: Some(140),
            })
        );

        assert_eq!(
            PolicyEngine::clamp_and_validate_soft_limits(SoftLimits {
                cpu_pl1_w: 5,
                cpu_pl2_w: 5,
                gpu_w: None,
            }),
            Ok(SoftLimits {
                cpu_pl1_w: 5,
                cpu_pl2_w: 5,
                gpu_w: None,
            })
        );

        assert_eq!(
            PolicyEngine::clamp_and_validate_soft_limits(SoftLimits {
                cpu_pl1_w: 9,
                cpu_pl2_w: 15,
                gpu_w: Some(60),
            }),
            Ok(SoftLimits {
                cpu_pl1_w: 9,
                cpu_pl2_w: 15,
                gpu_w: Some(60),
            })
        );

        assert_eq!(
            PolicyEngine::clamp_and_validate_soft_limits(SoftLimits {
                cpu_pl1_w: 130,
                cpu_pl2_w: 140,
                gpu_w: Some(20),
            }),
            Ok(SoftLimits {
                cpu_pl1_w: 115,
                cpu_pl2_w: 115,
                gpu_w: Some(40),
            })
        );
    }

    #[test]
    fn budget_170w_warning_check() {
        // Default 170W Soft Custom: 55 + 80 + 25 = 160W <= 161.5W -> valid.
        assert_eq!(
            check_170w_budget(&SoftLimits {
                cpu_pl1_w: 40,
                cpu_pl2_w: 55,
                gpu_w: Some(80),
            }),
            None
        );

        // 56 + 80 + 25 = 161W <= 161.5W -> valid.
        assert_eq!(
            check_170w_budget(&SoftLimits {
                cpu_pl1_w: 40,
                cpu_pl2_w: 56,
                gpu_w: Some(80),
            }),
            None
        );

        // 60 + 80 + 25 = 165W > 161.5W -> warning.
        assert_eq!(
            check_170w_budget(&SoftLimits {
                cpu_pl1_w: 40,
                cpu_pl2_w: 60,
                gpu_w: Some(80),
            }),
            Some(PolicyWarning::Exceeds170WBudget {
                estimated_w: 165,
                budget_limit_w: 161,
            })
        );
    }

    #[test]
    fn rapid_charge_and_conservation_are_mutually_exclusive() {
        let mut states = ToggleStates {
            conservation: true,
            ..Default::default()
        };
        assert_eq!(
            PolicyEngine::resolve_toggle_sequence(&states, Toggle::RapidCharge, true),
            vec![(Toggle::Conservation, false), (Toggle::RapidCharge, true)]
        );

        states.conservation = false;
        states.rapid_charge = true;
        assert_eq!(
            PolicyEngine::resolve_toggle_sequence(&states, Toggle::Conservation, true),
            vec![(Toggle::RapidCharge, false), (Toggle::Conservation, true)]
        );

        states.conservation = true;
        assert!(matches!(
            PolicyEngine::validate_toggles(&states),
            Err(PolicyError::MutuallyExclusive { .. })
        ));
    }

    #[test]
    fn thermal_guard_step_down_and_recovery_and_saturating_clamp() {
        let mut guard = ThermalGuard::new(ThermalGuardConfig::default());

        // Hot < 10s -> no step.
        assert_eq!(guard.evaluate(95.0, Some(70.0), 1_000), None);
        assert_eq!(guard.evaluate(96.0, Some(70.0), 10_999), None);
        assert_eq!(guard.step(), 0);

        // Hot >= 10s -> step 1.
        assert_eq!(
            guard.evaluate(96.0, Some(70.0), 11_000),
            Some(ThermalGuardTransition::SteppedDown {
                step: 1,
                reduction_w: 10,
            })
        );

        // Step 2 after another 10s (via GPU >= 87C).
        assert_eq!(guard.evaluate(80.0, Some(87.0), 20_999), None);
        assert_eq!(
            guard.evaluate(80.0, Some(87.0), 21_000),
            Some(ThermalGuardTransition::SteppedDown {
                step: 2,
                reduction_w: 20,
            })
        );

        // Step 3 (max).
        assert_eq!(
            guard.evaluate(95.0, Some(88.0), 31_000),
            Some(ThermalGuardTransition::SteppedDown {
                step: 3,
                reduction_w: 30,
            })
        );

        // Stays capped at max_steps = 3.
        assert_eq!(guard.evaluate(99.0, Some(90.0), 60_000), None);
        assert_eq!(guard.step(), 3);

        // Saturating subtraction check on BatterySaver (PL1=20, PL2=35) at step 3 (-30W):
        // 20 - 30 saturates to 0 and clamps to 5; 35 - 30 = 5 and stays at 5.
        assert_eq!(
            apply_thermal_guard_reduction(
                Some(SoftLimits {
                    cpu_pl1_w: 20,
                    cpu_pl2_w: 35,
                    gpu_w: None,
                }),
                3,
                10
            ),
            Some(SoftLimits {
                cpu_pl1_w: 5,
                cpu_pl2_w: 5,
                gpu_w: None,
            })
        );

        // None baseline (Full300W) steps down from DEFAULT_FULL_BASELINE.
        assert_eq!(
            apply_thermal_guard_reduction(None, 2, 10),
            Some(SoftLimits {
                cpu_pl1_w: 95,
                cpu_pl2_w: 95,
                gpu_w: Some(120),
            })
        );

        // Deadband (< 95C CPU / < 87C GPU, but >= 85C CPU or >= 77C GPU) holds step.
        assert_eq!(guard.evaluate(86.0, Some(75.0), 70_000), None);
        assert_eq!(guard.evaluate(80.0, Some(78.0), 100_000), None);
        assert_eq!(guard.step(), 3);

        // Cool (< 85C CPU AND < 77C GPU) for < 30s holds step.
        assert_eq!(guard.evaluate(84.0, Some(76.0), 110_000), None);
        assert_eq!(guard.evaluate(84.0, Some(76.0), 139_999), None);
        assert_eq!(guard.step(), 3);

        // Cool >= 30s recovers step 2 -> 1 -> 0.
        assert_eq!(
            guard.evaluate(84.0, Some(76.0), 140_000),
            Some(ThermalGuardTransition::Recovered {
                step: 2,
                reduction_w: 20,
            })
        );
        assert_eq!(
            guard.evaluate(84.0, Some(76.0), 170_000),
            Some(ThermalGuardTransition::Recovered {
                step: 1,
                reduction_w: 10,
            })
        );
        assert_eq!(
            guard.evaluate(84.0, Some(76.0), 200_000),
            Some(ThermalGuardTransition::Recovered {
                step: 0,
                reduction_w: 0,
            })
        );

        // At step 0 with None baseline, returns None so daemon calls clear_soft_limits().
        assert_eq!(apply_thermal_guard_reduction(None, 0, 10), None);
    }

    #[test]
    fn validate_config_clamps_presets_and_rejects_bad_inputs() {
        let mut cfg = AppConfig::default();
        cfg.presets[1].soft_limits = Some(SoftLimits {
            cpu_pl1_w: 4,
            cpu_pl2_w: 150,
            gpu_w: Some(160),
        });
        cfg.saved_fan_curve = Some(FanCurve::default());

        let sanitized = PolicyEngine::validate_config(&cfg).expect("valid config");
        assert_eq!(
            sanitized.presets[1].soft_limits,
            Some(SoftLimits {
                cpu_pl1_w: 5,
                cpu_pl2_w: 115,
                gpu_w: Some(140),
            })
        );

        // Reject PL2 < PL1 in preset.
        let mut bad_limits = AppConfig::default();
        bad_limits.presets[1].soft_limits = Some(SoftLimits {
            cpu_pl1_w: 60,
            cpu_pl2_w: 50,
            gpu_w: Some(80),
        });
        assert!(matches!(
            PolicyEngine::validate_config(&bad_limits),
            Err(PolicyError::OutOfRange { .. })
        ));

        // Reject invalid saved_fan_curve.
        let bad_curve = AppConfig {
            saved_fan_curve: Some(FanCurve { points: vec![] }),
            ..Default::default()
        };
        assert!(matches!(
            PolicyEngine::validate_config(&bad_curve),
            Err(PolicyError::InvalidFanCurve(_))
        ));
    }

    #[test]
    fn validate_config_rejects_custom_on_battery_preset_even_with_overrides() {
        let mut cfg = AppConfig {
            allow_performance_on_battery: true,
            allow_custom_on_low_wattage: true,
            ..Default::default()
        };

        let battery_preset = cfg
            .presets
            .iter_mut()
            .find(|p| p.id == PresetId::BatterySaver)
            .expect("default config has BatterySaver preset");
        battery_preset.power_mode = PowerMode::Custom;

        assert_eq!(
            PolicyEngine::validate_config(&cfg),
            Err(PolicyError::BlockedOnBattery)
        );
    }

    #[test]
    fn validate_config_sanitizes_automation_rules_and_deduplicates_ids() {
        use crate::config::{AutomationAction, AutomationRule, AutomationTrigger};
        use crate::models::{GpuWorkingMode, KeyboardBacklight};

        let mut cfg = AppConfig::default();
        cfg.automation.enabled = true;
        cfg.automation.rules = vec![
            AutomationRule {
                id: "   ".to_string(),
                trigger: AutomationTrigger::AcConnected,
                enabled: true,
                run_on_startup: true,
                actions: vec![
                    AutomationAction::DisplayBrightness { percent: 180 },
                    AutomationAction::DisplayScale { percent: 25 },
                    AutomationAction::DisplayResolution {
                        width: 2560,
                        height: 1600,
                    },
                    AutomationAction::DisplayRefreshRate { hz: 165 },
                    AutomationAction::GpuMode {
                        mode: GpuWorkingMode::Hybrid,
                    },
                ],
            },
            AutomationRule {
                id: "ac_connected".to_string(),
                trigger: AutomationTrigger::AcConnected,
                enabled: true,
                run_on_startup: false,
                actions: vec![AutomationAction::DisplayScale { percent: 150 }],
            },
            AutomationRule {
                id: String::new(),
                trigger: AutomationTrigger::BatteryDisconnected,
                enabled: true,
                run_on_startup: true,
                actions: vec![
                    AutomationAction::PowerMode {
                        mode: PowerMode::Custom,
                    },
                    AutomationAction::KeyboardLight {
                        level: KeyboardBacklight::Off,
                    },
                ],
            },
            AutomationRule {
                id: "battery_disconnected".to_string(),
                trigger: AutomationTrigger::BatteryDisconnected,
                enabled: false,
                run_on_startup: false,
                actions: vec![],
            },
        ];

        let sanitized = PolicyEngine::validate_config(&cfg).expect("automation rules valid");
        assert_eq!(sanitized.automation.rules[0].id, "ac_connected");
        assert_eq!(sanitized.automation.rules[1].id, "ac_connected_1");
        assert_eq!(sanitized.automation.rules[2].id, "battery_disconnected");
        assert_eq!(sanitized.automation.rules[3].id, "battery_disconnected_3");

        assert_eq!(
            sanitized.automation.rules[0].actions[0],
            AutomationAction::DisplayBrightness { percent: 100 }
        );
        assert_eq!(
            sanitized.automation.rules[0].actions[1],
            AutomationAction::DisplayScale { percent: 50 }
        );
        assert_eq!(
            sanitized.automation.rules[1].actions[0],
            AutomationAction::DisplayScale { percent: 150 }
        );
        // Battery rule with PowerMode::Custom is preserved in config, while runtime J2CN block stays enforced.
        assert_eq!(
            sanitized.automation.rules[2].actions[0],
            AutomationAction::PowerMode {
                mode: PowerMode::Custom
            }
        );
        assert_eq!(
            PolicyEngine::validate_power_mode(&sanitized, PowerSource::Battery, PowerMode::Custom),
            Err(PolicyError::BlockedOnBattery)
        );
    }

    #[test]
    fn validate_config_rejects_invalid_automation_resolution_and_refresh_rate() {
        use crate::config::{AutomationAction, AutomationRule, AutomationTrigger};

        let mut bad_width = AppConfig::default();
        bad_width.automation.rules = vec![AutomationRule {
            id: "ac_connected".to_string(),
            trigger: AutomationTrigger::AcConnected,
            enabled: true,
            run_on_startup: false,
            actions: vec![AutomationAction::DisplayResolution {
                width: 0,
                height: 1600,
            }],
        }];
        assert_eq!(
            PolicyEngine::validate_config(&bad_width),
            Err(PolicyError::OutOfRange {
                field: "resolution_width".to_string(),
                min: 1,
                max: i64::from(u32::MAX),
                actual: 0,
            })
        );

        let mut bad_height = AppConfig::default();
        bad_height.automation.rules = vec![AutomationRule {
            id: "ac_connected".to_string(),
            trigger: AutomationTrigger::AcConnected,
            enabled: true,
            run_on_startup: false,
            actions: vec![AutomationAction::DisplayResolution {
                width: 2560,
                height: 0,
            }],
        }];
        assert_eq!(
            PolicyEngine::validate_config(&bad_height),
            Err(PolicyError::OutOfRange {
                field: "resolution_height".to_string(),
                min: 1,
                max: i64::from(u32::MAX),
                actual: 0,
            })
        );

        let mut zero_hz = AppConfig::default();
        zero_hz.automation.rules = vec![AutomationRule {
            id: "ac_connected".to_string(),
            trigger: AutomationTrigger::AcConnected,
            enabled: true,
            run_on_startup: false,
            actions: vec![AutomationAction::DisplayRefreshRate { hz: 0 }],
        }];
        assert_eq!(
            PolicyEngine::validate_config(&zero_hz),
            Err(PolicyError::OutOfRange {
                field: "refresh_hz".to_string(),
                min: 1,
                max: 500,
                actual: 0,
            })
        );

        let mut high_hz = AppConfig::default();
        high_hz.automation.rules = vec![AutomationRule {
            id: "ac_connected".to_string(),
            trigger: AutomationTrigger::AcConnected,
            enabled: true,
            run_on_startup: false,
            actions: vec![AutomationAction::DisplayRefreshRate { hz: 501 }],
        }];
        assert_eq!(
            PolicyEngine::validate_config(&high_hz),
            Err(PolicyError::OutOfRange {
                field: "refresh_hz".to_string(),
                min: 1,
                max: 500,
                actual: 501,
            })
        );
    }

    #[test]
    fn validate_automation_action_and_quick_action_enforce_j2cn_battery_lock() {
        let mut cfg = AppConfig {
            allow_performance_on_battery: true,
            allow_custom_on_low_wattage: true,
            ..Default::default()
        };
        // Configure Full300W preset to Custom mode (valid on ACFull, MUST be blocked on Battery).
        cfg.presets
            .iter_mut()
            .find(|p| p.id == PresetId::Full300W)
            .unwrap()
            .power_mode = PowerMode::Custom;

        // Direct PowerMode::Custom blocked on Battery.
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::Battery,
                &AutomationAction::PowerMode {
                    mode: PowerMode::Custom,
                }
            ),
            Err(PolicyError::BlockedOnBattery)
        );

        // ApplyPreset referencing a Custom-mode preset is ALSO blocked on Battery.
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::Battery,
                &AutomationAction::ApplyPreset {
                    preset_id: PresetId::Full300W,
                }
            ),
            Err(PolicyError::BlockedOnBattery)
        );

        // QuickAction containing ApplyPreset(Full300W -> Custom) is blocked on Battery, allowed on AcFull.
        let gaming_qa = cfg
            .quick_actions
            .iter()
            .find(|q| q.id == "gaming-prep")
            .expect("default gaming-prep QuickAction");
        assert_eq!(
            PolicyEngine::validate_quick_action(&cfg, PowerSource::Battery, gaming_qa),
            Err(PolicyError::BlockedOnBattery)
        );
        assert_eq!(
            PolicyEngine::validate_quick_action(&cfg, PowerSource::AcFull, gaming_qa),
            Ok(vec![])
        );

        // Silent Battery QuickAction is valid on Battery.
        let silent_qa = cfg
            .quick_actions
            .iter()
            .find(|q| q.id == "silent-battery")
            .expect("default silent-battery QuickAction");
        assert_eq!(
            PolicyEngine::validate_quick_action(&cfg, PowerSource::Battery, silent_qa),
            Ok(vec![])
        );
    }

    #[test]
    fn validate_extended_triggers_actions_and_quick_actions() {
        use crate::config::{AutomationRule, QuickAction};

        let cfg = AppConfig::default();

        // DisplayScale valid range 50..=300 (including > 255 now that it's u16).
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::DisplayScale { percent: 275 }
            ),
            Ok(None)
        );
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::DisplayScale { percent: 300 }
            ),
            Ok(None)
        );
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::DisplayScale { percent: 49 }
            ),
            Err(PolicyError::OutOfRange {
                field: "display_scale_percent".to_string(),
                min: 50,
                max: 300,
                actual: 49,
            })
        );
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::DisplayScale { percent: 301 }
            ),
            Err(PolicyError::OutOfRange {
                field: "display_scale_percent".to_string(),
                min: 50,
                max: 300,
                actual: 301,
            })
        );

        // Delay valid range 0..=30_000.
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::Delay { ms: 0 }
            ),
            Ok(None)
        );
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::Delay { ms: 30_000 }
            ),
            Ok(None)
        );
        assert_eq!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::Delay { ms: 30_001 }
            ),
            Err(PolicyError::OutOfRange {
                field: "delay_ms".to_string(),
                min: 0,
                max: 30_000,
                actual: 30_001,
            })
        );

        // Battery threshold valid range 5..=95.
        assert!(PolicyEngine::validate_automation_trigger(
            &AutomationTrigger::BatteryPercentBelow { threshold: 5 }
        )
        .is_ok());
        assert!(PolicyEngine::validate_automation_trigger(
            &AutomationTrigger::BatteryPercentAbove { threshold: 95 }
        )
        .is_ok());
        assert_eq!(
            PolicyEngine::validate_automation_trigger(&AutomationTrigger::BatteryPercentBelow {
                threshold: 4
            }),
            Err(PolicyError::OutOfRange {
                field: "battery_threshold".to_string(),
                min: 5,
                max: 95,
                actual: 4,
            })
        );
        assert_eq!(
            PolicyEngine::validate_automation_trigger(&AutomationTrigger::BatteryPercentAbove {
                threshold: 96
            }),
            Err(PolicyError::OutOfRange {
                field: "battery_threshold".to_string(),
                min: 5,
                max: 95,
                actual: 96,
            })
        );

        // Non-empty process_name, command, title.
        assert!(matches!(
            PolicyEngine::validate_automation_trigger(&AutomationTrigger::ProcessStarted {
                process_name: "   ".to_string(),
            }),
            Err(PolicyError::InvalidValue { field, .. }) if field == "process_name"
        ));
        assert!(matches!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::RunCommand {
                    command: String::new(),
                    args: vec![],
                }
            ),
            Err(PolicyError::InvalidValue { field, .. }) if field == "command"
        ));
        assert!(matches!(
            PolicyEngine::validate_automation_action(
                &cfg,
                PowerSource::AcFull,
                &AutomationAction::Notify {
                    title: "  ".to_string(),
                    body: "hello".to_string(),
                }
            ),
            Err(PolicyError::InvalidValue { field, .. }) if field == "title"
        ));

        // validate_config clamps DisplayScale > 300 to 300 and rejects bad trigger / delay / empty QuickAction.
        let mut scale_cfg = AppConfig::default();
        scale_cfg.automation.rules = vec![AutomationRule {
            id: String::new(),
            trigger: AutomationTrigger::AcFullConnected,
            enabled: true,
            run_on_startup: false,
            actions: vec![AutomationAction::DisplayScale { percent: 450 }],
        }];
        let sanitized = PolicyEngine::validate_config(&scale_cfg).expect("scale clamps to 300");
        assert_eq!(sanitized.automation.rules[0].id, "ac_full_connected");
        assert_eq!(
            sanitized.automation.rules[0].actions[0],
            AutomationAction::DisplayScale { percent: 300 }
        );

        let mut bad_qa_cfg = AppConfig::default();
        bad_qa_cfg.quick_actions.push(QuickAction {
            id: "   ".to_string(),
            name: "Bad".to_string(),
            actions: vec![],
        });
        assert!(matches!(
            PolicyEngine::validate_config(&bad_qa_cfg),
            Err(PolicyError::InvalidValue { field, .. }) if field == "quick_action_id"
        ));
    }

    #[test]
    fn new_toggles_and_hardware_backend_defaults_work() {
        use crate::backend::{BackendError, Capabilities, HardwareBackend};
        use crate::models::{DeviceInfo, GpuWorkingMode, KeyboardBacklight, Telemetry};

        struct MinimalBackend;
        impl HardwareBackend for MinimalBackend {
            fn capabilities(&self) -> Capabilities {
                Capabilities {
                    model_name: "Test Legion".to_string(),
                    ..Default::default()
                }
            }
            fn read_telemetry(&self) -> Result<Telemetry, BackendError> {
                Ok(Telemetry::default())
            }
            fn power_mode(&self) -> Result<PowerMode, BackendError> {
                Ok(PowerMode::Balanced)
            }
            fn set_power_mode(&self, _mode: PowerMode) -> Result<(), BackendError> {
                Ok(())
            }
            fn toggles(&self) -> Result<ToggleStates, BackendError> {
                Ok(ToggleStates::default())
            }
            fn set_toggle(&self, _toggle: Toggle, _on: bool) -> Result<(), BackendError> {
                Ok(())
            }
            fn fan_curve(&self) -> Result<FanCurve, BackendError> {
                Ok(FanCurve::default())
            }
            fn set_fan_curve(&self, _curve: &FanCurve) -> Result<(), BackendError> {
                Ok(())
            }
            fn set_soft_limits(&self, _limits: &SoftLimits) -> Result<(), BackendError> {
                Ok(())
            }
            fn clear_soft_limits(&self) -> Result<(), BackendError> {
                Ok(())
            }
            fn keyboard_backlight(&self) -> Result<KeyboardBacklight, BackendError> {
                Ok(KeyboardBacklight::Off)
            }
            fn set_keyboard_backlight(&self, _level: KeyboardBacklight) -> Result<(), BackendError> {
                Ok(())
            }
            fn gpu_mode(&self) -> Result<GpuWorkingMode, BackendError> {
                Ok(GpuWorkingMode::Hybrid)
            }
            fn set_gpu_mode(&self, _mode: GpuWorkingMode) -> Result<(), BackendError> {
                Ok(())
            }
        }

        let mut toggles = ToggleStates::default();
        let all_toggles = [
            Toggle::Conservation,
            Toggle::RapidCharge,
            Toggle::FnLock,
            Toggle::UsbAlwaysOn,
            Toggle::MiniFanCurve,
            Toggle::OverDrive,
            Toggle::FanFullSpeed,
            Toggle::WinKeyLock,
            Toggle::TouchpadLock,
            Toggle::CameraPower,
            Toggle::LidLogoLight,
        ];
        for toggle in all_toggles {
            assert!(!toggles.get(toggle));
            toggles.set(toggle, true);
            assert!(toggles.get(toggle));
            toggles.set(toggle, false);
            assert!(!toggles.get(toggle));
        }

        // Non-conflicting new toggles resolve as single-step sequences.
        for toggle in [
            Toggle::OverDrive,
            Toggle::FanFullSpeed,
            Toggle::WinKeyLock,
            Toggle::TouchpadLock,
            Toggle::CameraPower,
            Toggle::LidLogoLight,
        ] {
            assert_eq!(
                PolicyEngine::resolve_toggle_sequence(&toggles, toggle, true),
                vec![(toggle, true)]
            );
        }

        let caps = Capabilities {
            model_name: "Legion Y9000P IAH7H".to_string(),
            overdrive: true,
            fan_full_speed: true,
            win_key_lock: true,
            touchpad_lock: true,
            camera_power: true,
            lid_logo_light: true,
            dgpu_control: true,
            ..Default::default()
        };
        assert!(caps.supports_toggle(Toggle::OverDrive));
        assert!(caps.supports_toggle(Toggle::FanFullSpeed));
        assert!(caps.supports_toggle(Toggle::WinKeyLock));
        assert!(caps.supports_toggle(Toggle::TouchpadLock));
        assert!(caps.supports_toggle(Toggle::CameraPower));
        assert!(caps.supports_toggle(Toggle::LidLogoLight));
        assert!(!caps.supports_toggle(Toggle::Conservation));

        let backend = MinimalBackend;
        assert_eq!(
            backend.device_info(),
            DeviceInfo {
                model_name: "Test Legion".to_string(),
                ..Default::default()
            }
        );
        assert_eq!(backend.dgpu_status(), Err(BackendError::Unsupported));
        assert_eq!(backend.deactivate_dgpu(), Err(BackendError::Unsupported));
    }
}
