use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

pub const CONFIG_SCHEMA_VERSION: u32 = 1;

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
pub struct AppConfig {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub launcher: LauncherConfig,
    #[serde(default)]
    pub games: Vec<Game>,
}

fn default_schema_version() -> u32 {
    CONFIG_SCHEMA_VERSION
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct LauncherConfig {
    #[serde(default = "default_default_proton")]
    pub default_proton: String,
    #[serde(default)]
    pub protons_path: PathBuf,
    #[serde(default)]
    pub prefixes_path: PathBuf,
    #[serde(default)]
    pub scan_paths: Vec<PathBuf>,
    #[serde(default = "default_true")]
    pub request_steam: bool,
    #[serde(default)]
    pub use_wined3d: bool,
    #[serde(default)]
    pub use_native_wayland: bool,
    #[serde(default = "default_true")]
    pub fullscreen: bool,
}

impl Default for LauncherConfig {
    fn default() -> Self {
        Self {
            default_proton: default_default_proton(),
            protons_path: PathBuf::new(),
            prefixes_path: PathBuf::new(),
            scan_paths: Vec::new(),
            request_steam: true,
            use_wined3d: false,
            use_native_wayland: false,
            fullscreen: true,
        }
    }
}

fn default_default_proton() -> String {
    "GE-Proton Latest".to_owned()
}

fn default_true() -> bool {
    true
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct Game {
    pub id: String,
    pub name: String,
    pub executable: PathBuf,
    pub root: PathBuf,
    #[serde(default)]
    pub banner: Option<PathBuf>,
    #[serde(default)]
    pub icon: Option<PathBuf>,
    #[serde(default)]
    pub proton: Option<String>,
    #[serde(default)]
    pub prefix_path: Option<PathBuf>,
    #[serde(default)]
    pub overrides: String,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    #[serde(default)]
    pub args_before: String,
    #[serde(default)]
    pub args_after: String,
    #[serde(default)]
    pub steam_overlay: bool,
    #[serde(default)]
    pub steam_runtime: bool,
    #[serde(default)]
    pub use_wined3d: Option<bool>,
    #[serde(default)]
    pub native_wayland: Option<bool>,
    #[serde(default)]
    pub fake_steam_id: Option<u64>,
    #[serde(default)]
    pub steam_app_id: Option<u64>,
    #[serde(default)]
    pub time_spent_seconds: u64,
    #[serde(default)]
    pub launch_count: u64,
    #[serde(default)]
    pub last_played_unix: Option<u64>,
}

impl Game {
    pub fn new(name: impl Into<String>, executable: PathBuf, root: PathBuf) -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            name: name.into(),
            executable,
            root,
            banner: None,
            icon: None,
            proton: None,
            prefix_path: None,
            overrides: String::new(),
            environment: BTreeMap::new(),
            args_before: String::new(),
            args_after: String::new(),
            steam_overlay: false,
            steam_runtime: false,
            use_wined3d: None,
            native_wayland: None,
            fake_steam_id: None,
            steam_app_id: None,
            time_spent_seconds: 0,
            launch_count: 0,
            last_played_unix: None,
        }
    }

    pub fn proton_name<'a>(&'a self, launcher: &'a LauncherConfig) -> &'a str {
        self.proton
            .as_deref()
            .filter(|value| !value.is_empty())
            .unwrap_or(&launcher.default_proton)
    }

    pub fn prefix(&self, launcher: &LauncherConfig) -> PathBuf {
        self.prefix_path
            .clone()
            .unwrap_or_else(|| launcher.prefixes_path.join(safe_file_name(&self.name)))
    }

    pub fn uses_wined3d(&self, launcher: &LauncherConfig) -> bool {
        self.use_wined3d.unwrap_or(launcher.use_wined3d)
    }

    pub fn uses_native_wayland(&self, launcher: &LauncherConfig) -> bool {
        self.native_wayland.unwrap_or(launcher.use_native_wayland)
    }
}

pub fn safe_file_name(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for character in value.chars() {
        if character.is_ascii_alphanumeric() || matches!(character, '-' | '_' | '.') {
            result.push(character);
        } else if !result.ends_with('_') {
            result.push('_');
        }
    }
    if result.is_empty() {
        "game".to_owned()
    } else {
        result
    }
}
