use std::fs;
use std::path::PathBuf;

use anyhow::{Context, Result};

use crate::model::{AppConfig, CONFIG_SCHEMA_VERSION};

#[derive(Clone, Debug)]
pub struct Storage {
    pub config_path: PathBuf,
}

impl Storage {
    pub fn standard() -> Self {
        Self {
            config_path: standard_config_path(),
        }
    }

    pub fn load(&self) -> Result<AppConfig> {
        if !self.config_path.is_file() {
            return Ok(default_config());
        }
        let source = fs::read_to_string(&self.config_path)
            .with_context(|| format!("reading {}", self.config_path.display()))?;
        let mut config: AppConfig = toml::from_str(&source)
            .with_context(|| format!("parsing {}", self.config_path.display()))?;
        if config.schema_version == 0 {
            config.schema_version = CONFIG_SCHEMA_VERSION;
        }
        Ok(config)
    }

    pub fn save(&self, config: &AppConfig) -> Result<()> {
        if let Some(parent) = self.config_path.parent() {
            fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
        }
        let source =
            toml::to_string_pretty(config).context("serializing launcher configuration")?;
        fs::write(&self.config_path, source)
            .with_context(|| format!("writing {}", self.config_path.display()))?;
        Ok(())
    }
}

pub fn standard_config_path() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("onlinefix-linux")
        .join("config.toml")
}

pub fn default_config() -> AppConfig {
    let data_root = dirs::data_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("OnlineFix Linux Launcher");
    let steam_protons = dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".steam/steam/compatibilitytools.d");
    let protons_path = if steam_protons.is_dir() {
        steam_protons
    } else {
        data_root.join("protons")
    };
    AppConfig {
        schema_version: CONFIG_SCHEMA_VERSION,
        launcher: crate::model::LauncherConfig {
            default_proton: "GE-Proton Latest".to_owned(),
            protons_path,
            prefixes_path: data_root.join("prefixes"),
            scan_paths: Vec::new(),
            request_steam: true,
            use_wined3d: false,
            use_native_wayland: false,
            fullscreen: true,
        },
        games: Vec::new(),
    }
}

pub fn default_scan_paths() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else {
        return Vec::new();
    };
    let mut candidates = vec![
        home.join("Games"),
        home.join("games"),
        home.join(".steam/steam/steamapps/common"),
        home.join(".steam/root/steamapps/common"),
        home.join(".local/share/Steam/steamapps/common"),
        home.join(".var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/common"),
    ];
    for vdf in [
        home.join(".steam/steam/steamapps/libraryfolders.vdf"),
        home.join(".steam/root/steamapps/libraryfolders.vdf"),
        home.join(".local/share/Steam/steamapps/libraryfolders.vdf"),
    ] {
        if let Ok(source) = std::fs::read_to_string(vdf) {
            for line in source.lines() {
                let mut parts = line.split('\"');
                let Some(key) = parts.nth(1) else { continue };
                let Some(value) = parts.next().and_then(|_| parts.next()) else {
                    continue;
                };
                if key == "path" {
                    candidates
                        .push(PathBuf::from(value.replace("\\\\", "/")).join("steamapps/common"));
                }
            }
        }
    }
    candidates.sort();
    candidates.dedup();
    candidates
        .into_iter()
        .filter(|path| path.is_dir())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn saves_and_loads_versioned_configuration() {
        let directory = tempdir().unwrap();
        let storage = Storage {
            config_path: directory.path().join("onlinefix/config.toml"),
        };
        let mut config = default_config();
        config.launcher.default_proton = "GE-Proton Test".to_owned();
        storage.save(&config).unwrap();
        let loaded = storage.load().unwrap();
        assert_eq!(loaded.schema_version, 1);
        assert_eq!(loaded.launcher.default_proton, "GE-Proton Test");
    }
}
