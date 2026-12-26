use std::collections::HashSet;

use serde::{Deserialize, Serialize};

pub use crate::models::{Preset, PresetId};

use crate::config::AppConfig;
use crate::ipc::PolicyWarning;
use crate::models::{PowerSource, SoftLimits};

pub const SYSTEM_OVERHEAD_W: u32 = 25;
pub const BUDGET_FACTOR: f32 = 0.95;
pub const BUDGET_170W_FACTOR: f32 = BUDGET_FACTOR;
pub const BUDGET_170W_LIMIT_W: u32 = 161; // floor(170 * 0.95) = 161.5

pub const PRESET_ORDER: [PresetId; 5] = [
    PresetId::Full300W,
    PresetId::C245W,
    PresetId::Soft170W,
    PresetId::C140W,
    PresetId::BatterySaver,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "ts", derive(ts_rs::TS))]
#[cfg_attr(feature = "ts", ts(export))]
pub struct BudgetCheck {
    pub adapter_w: u32,
    pub estimated_w: u32,
    pub budget_limit_w: u32,
    pub exceeded: bool,
}

pub fn preset_order_index(id: PresetId) -> usize {
    match id {
        PresetId::Full300W => 0,
        PresetId::C245W => 1,
        PresetId::Soft170W => 2,
        PresetId::C140W => 3,
        PresetId::BatterySaver => 4,
    }
}

pub fn charger_wattage(id: PresetId) -> Option<u32> {
    match id {
        PresetId::Full300W => Some(300),
        PresetId::C245W => Some(245),
        PresetId::Soft170W => Some(170),
        PresetId::C140W => Some(140),
        PresetId::BatterySaver => None,
    }
}

pub fn charger_budget_limit_w(adapter_w: u32) -> u32 {
    ((adapter_w as f32) * BUDGET_FACTOR).floor() as u32
}

pub fn preset_for_source(source: PowerSource) -> PresetId {
    match source {
        PowerSource::AcFull => PresetId::Full300W,
        PowerSource::AcLowWattage | PowerSource::AcUnknown => PresetId::Soft170W,
        PowerSource::Battery => PresetId::BatterySaver,
    }
}

pub fn find_preset(config: &AppConfig, id: PresetId) -> Preset {
    config
        .presets
        .iter()
        .find(|p| p.id == id)
        .cloned()
        .unwrap_or_else(|| {
            Preset::defaults()
                .into_iter()
                .find(|p| p.id == id)
                .expect("default presets cover all PresetId variants")
        })
}

/// Ensures `config.presets` contains all 5 default presets (`Full300W`, `C245W`,
/// `Soft170W`, `C140W`, `BatterySaver`) in canonical order without overwriting any
/// existing user-edited preset values. Returns `true` if `config.presets` changed.
pub fn ensure_default_presets(config: &mut AppConfig) -> bool {
    let original = config.presets.clone();
    let mut seen = HashSet::new();
    let mut merged: Vec<Preset> = Vec::with_capacity(PRESET_ORDER.len());

    for preset in original.iter() {
        if seen.insert(preset.id) {
            merged.push(preset.clone());
        }
    }
    for default in Preset::defaults() {
        if seen.insert(default.id) {
            merged.push(default);
        }
    }
    merged.sort_by_key(|p| preset_order_index(p.id));

    let changed = merged != original;
    config.presets = merged;
    changed
}

pub fn check_charger_budget(preset_id: PresetId, limits: &SoftLimits) -> Option<BudgetCheck> {
    let adapter_w = charger_wattage(preset_id)?;
    let estimated_w = limits
        .cpu_pl2_w
        .saturating_add(limits.gpu_w.unwrap_or(0))
        .saturating_add(SYSTEM_OVERHEAD_W);
    let budget_limit_w = charger_budget_limit_w(adapter_w);
    Some(BudgetCheck {
        adapter_w,
        estimated_w,
        budget_limit_w,
        exceeded: (estimated_w as f32) > (adapter_w as f32) * BUDGET_FACTOR,
    })
}

pub fn check_170w_budget(limits: &SoftLimits) -> Option<PolicyWarning> {
    let check = check_charger_budget(PresetId::Soft170W, limits)?;
    if check.exceeded {
        Some(PolicyWarning::Exceeds170WBudget {
            estimated_w: check.estimated_w,
            budget_limit_w: check.budget_limit_w,
        })
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::PowerMode;

    #[test]
    fn default_presets_cover_all_five_and_fit_charger_budgets() {
        let defaults = Preset::defaults();
        let ids: Vec<PresetId> = defaults.iter().map(|p| p.id).collect();
        assert_eq!(ids, PRESET_ORDER);

        assert_eq!(charger_wattage(PresetId::Full300W), Some(300));
        assert_eq!(charger_wattage(PresetId::C245W), Some(245));
        assert_eq!(charger_wattage(PresetId::Soft170W), Some(170));
        assert_eq!(charger_wattage(PresetId::C140W), Some(140));
        assert_eq!(charger_wattage(PresetId::BatterySaver), None);

        for preset in &defaults {
            if let Some(limits) = preset.soft_limits {
                if let Some(check) = check_charger_budget(preset.id, &limits) {
                    assert!(
                        !check.exceeded,
                        "default preset {:?} ({}W) exceeds {}W budget",
                        preset.id, check.estimated_w, check.budget_limit_w
                    );
                }
            }
        }

        // Exact edge checks: C245 limit = 232W, C170 limit = 161W, C140 limit = 133W
        assert_eq!(charger_budget_limit_w(300), 285);
        assert_eq!(charger_budget_limit_w(245), 232);
        assert_eq!(charger_budget_limit_w(170), 161);
        assert_eq!(charger_budget_limit_w(140), 133);

        let over_245 = check_charger_budget(
            PresetId::C245W,
            &SoftLimits {
                cpu_pl1_w: 70,
                cpu_pl2_w: 98,
                gpu_w: Some(110),
            },
        )
        .unwrap();
        assert_eq!(over_245.estimated_w, 233);
        assert!(over_245.exceeded);

        let over_140 = check_charger_budget(
            PresetId::C140W,
            &SoftLimits {
                cpu_pl1_w: 35,
                cpu_pl2_w: 49,
                gpu_w: Some(60),
            },
        )
        .unwrap();
        assert_eq!(over_140.estimated_w, 134);
        assert!(over_140.exceeded);

        assert_eq!(
            check_charger_budget(
                PresetId::BatterySaver,
                &SoftLimits {
                    cpu_pl1_w: 9,
                    cpu_pl2_w: 15,
                    gpu_w: None,
                },
            ),
            None
        );
    }

    #[test]
    fn ensure_default_presets_migrates_legacy_config_preserving_user_edits() {
        let mut cfg = AppConfig {
            presets: vec![
                Preset {
                    id: PresetId::Soft170W,
                    name: "My Custom 170W".to_string(),
                    power_mode: PowerMode::Balanced,
                    soft_limits: Some(SoftLimits {
                        cpu_pl1_w: 35,
                        cpu_pl2_w: 50,
                        gpu_w: Some(75),
                    }),
                    refresh_hz: 120,
                },
                Preset {
                    id: PresetId::Full300W,
                    name: "300W Full".to_string(),
                    power_mode: PowerMode::Performance,
                    soft_limits: None,
                    refresh_hz: 165,
                },
                Preset {
                    id: PresetId::BatterySaver,
                    name: "Battery Saver".to_string(),
                    power_mode: PowerMode::Quiet,
                    soft_limits: Some(SoftLimits {
                        cpu_pl1_w: 12,
                        cpu_pl2_w: 20,
                        gpu_w: None,
                    }),
                    refresh_hz: 60,
                },
            ],
            ..Default::default()
        };

        assert!(ensure_default_presets(&mut cfg));
        let ids: Vec<PresetId> = cfg.presets.iter().map(|p| p.id).collect();
        assert_eq!(ids, PRESET_ORDER);
        assert_eq!(cfg.presets[2].name, "My Custom 170W");
        assert_eq!(cfg.presets[2].refresh_hz, 120);
        assert_eq!(cfg.presets[4].soft_limits.unwrap().cpu_pl1_w, 12);
        // Second pass is a no-op.
        assert!(!ensure_default_presets(&mut cfg));
    }
}
