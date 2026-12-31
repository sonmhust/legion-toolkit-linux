use std::fs;
use std::path::{Path, PathBuf};

use legion_core::{AppConfig, PolicyEngine, PolicyError};

pub const DEFAULT_CONFIG_PATH: &str = "/etc/legion-linux-toolkit/config.toml";
pub const LEGACY_CONFIG_PATH: &str = "/etc/legion-ctl/config.toml";

#[derive(Debug)]
pub enum ConfigError {
    Io(std::io::Error),
    TomlRead(toml::de::Error),
    TomlWrite(toml::ser::Error),
    Policy(PolicyError),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(err) => write!(f, "config I/O error: {err}"),
            Self::TomlRead(err) => write!(f, "config TOML parse error: {err}"),
            Self::TomlWrite(err) => write!(f, "config TOML serialize error: {err}"),
            Self::Policy(err) => write!(f, "config policy validation error: {err}"),
        }
    }
}

impl std::error::Error for ConfigError {}

impl From<std::io::Error> for ConfigError {
    fn from(value: std::io::Error) -> Self {
        Self::Io(value)
    }
}

impl From<toml::de::Error> for ConfigError {
    fn from(value: toml::de::Error) -> Self {
        Self::TomlRead(value)
    }
}

impl From<toml::ser::Error> for ConfigError {
    fn from(value: toml::ser::Error) -> Self {
        Self::TomlWrite(value)
    }
}

impl From<PolicyError> for ConfigError {
    fn from(value: PolicyError) -> Self {
        Self::Policy(value)
    }
}

pub fn default_config_path() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata)
                .join("legion-linux-toolkit")
                .join("config.toml");
        }
        PathBuf::from("legion-linux-toolkit-config.toml")
    }

    #[cfg(not(target_os = "windows"))]
    {
        PathBuf::from(DEFAULT_CONFIG_PATH)
    }
}

#[derive(Debug, Clone)]
pub struct ConfigStore {
    path: PathBuf,
    legacy_path: Option<PathBuf>,
}

impl ConfigStore {
    pub fn new(path: PathBuf) -> Self {
        let legacy_path = if path == Path::new(DEFAULT_CONFIG_PATH) {
            Some(PathBuf::from(LEGACY_CONFIG_PATH))
        } else {
            None
        };
        Self { path, legacy_path }
    }

    /// Constructs a `ConfigStore` with an explicit legacy fallback path (for migration/tests).
    pub fn with_legacy_path(path: PathBuf, legacy_path: PathBuf) -> Self {
        Self {
            path,
            legacy_path: Some(legacy_path),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn load_or_init(&self) -> Result<AppConfig, ConfigError> {
        if self.path.exists() {
            let raw = fs::read_to_string(&self.path)?;
            let parsed: AppConfig = toml::from_str(&raw)?;
            let validated = PolicyEngine::validate_config(&parsed)?;
            return Ok(validated);
        }

        if let Some(ref legacy) = self.legacy_path {
            if legacy.exists() {
                let raw = fs::read_to_string(legacy)?;
                let parsed: AppConfig = toml::from_str(&raw)?;
                let validated = PolicyEngine::validate_config(&parsed)?;
                let _ = self.save(&validated);
                return Ok(validated);
            }
        }

        let defaults = AppConfig::default();
        self.save(&defaults)?;
        Ok(defaults)
    }

    pub fn save(&self, config: &AppConfig) -> Result<(), ConfigError> {
        if let Some(parent) = self.path.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let body = toml::to_string_pretty(config)?;
        fs::write(&self.path, body)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{SystemTime, UNIX_EPOCH};

    use legion_core::{PresetId, PRESET_ORDER};

    use super::*;

    #[test]
    fn load_or_init_migrates_legacy_3_preset_config_to_5_without_overwriting_edits() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let path = std::env::temp_dir().join(format!(
            "legion_cfg_migrate_{}_{}.toml",
            std::process::id(),
            nanos
        ));

        let mut legacy = AppConfig::default();
        legacy.presets.retain(|p| {
            matches!(
                p.id,
                PresetId::Full300W | PresetId::Soft170W | PresetId::BatterySaver
            )
        });
        assert_eq!(legacy.presets.len(), 3);
        legacy
            .presets
            .iter_mut()
            .find(|p| p.id == PresetId::Full300W)
            .unwrap()
            .refresh_hz = 120;
        legacy
            .presets
            .iter_mut()
            .find(|p| p.id == PresetId::Soft170W)
            .unwrap()
            .soft_limits
            .as_mut()
            .unwrap()
            .cpu_pl1_w = 35;

        let store = ConfigStore::new(path.clone());
        store.save(&legacy).unwrap();

        let loaded = store.load_or_init().unwrap();
        let ids: Vec<PresetId> = loaded.presets.iter().map(|p| p.id).collect();
        assert_eq!(ids, PRESET_ORDER);
        assert_eq!(
            loaded
                .presets
                .iter()
                .find(|p| p.id == PresetId::Full300W)
                .unwrap()
                .refresh_hz,
            120
        );
        assert_eq!(
            loaded
                .presets
                .iter()
                .find(|p| p.id == PresetId::Soft170W)
                .unwrap()
                .soft_limits
                .unwrap()
                .cpu_pl1_w,
            35
        );
        assert!(loaded.presets.iter().any(|p| p.id == PresetId::C245W));
        assert!(loaded.presets.iter().any(|p| p.id == PresetId::C140W));

        let _ = fs::remove_file(&path);
    }

    #[test]
    fn load_or_init_migrates_legacy_path_into_new_path() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "legion_cfg_legacy_path_{}_{}",
            std::process::id(),
            nanos
        ));
        let legacy_path = dir.join("legion-ctl/config.toml");
        let new_path = dir.join("legion-linux-toolkit/config.toml");

        let cfg = AppConfig {
            allow_custom_on_low_wattage: true,
            power_source_debounce_ms: 4200,
            ..Default::default()
        };
        ConfigStore::new(legacy_path.clone()).save(&cfg).unwrap();

        let store = ConfigStore::with_legacy_path(new_path.clone(), legacy_path.clone());
        assert!(!new_path.exists());
        let loaded = store.load_or_init().unwrap();
        assert!(loaded.allow_custom_on_low_wattage);
        assert_eq!(loaded.power_source_debounce_ms, 4200);
        assert!(new_path.exists());

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_config_path_uses_new_toolkit_directory() {
        #[cfg(not(target_os = "windows"))]
        assert_eq!(default_config_path(), PathBuf::from(DEFAULT_CONFIG_PATH));
    }
}
