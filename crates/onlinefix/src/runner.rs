use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::model::{Game, LauncherConfig};

#[derive(Clone, Debug)]
pub struct LaunchSpec {
    pub program: PathBuf,
    pub args: Vec<OsString>,
    pub cwd: PathBuf,
    pub environment: BTreeMap<String, String>,
}

impl LaunchSpec {
    pub fn command_line(&self) -> String {
        let mut values = Vec::with_capacity(self.args.len() + 1);
        values.push(shell_quote(&self.program));
        values.extend(self.args.iter().map(shell_quote));
        values.join(" ")
    }
}

pub fn installed_protons(path: &Path) -> Vec<String> {
    let Ok(entries) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut names = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.path().join("proton").is_file())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .collect::<Vec<_>>();
    names.sort_by_key(|name| name.to_ascii_lowercase());
    names
}

pub fn resolve_proton(config: &LauncherConfig, name: &str) -> Option<PathBuf> {
    let path = if name == "GE-Proton Latest" {
        let mut choices = installed_protons(&config.protons_path);
        choices.sort_by_key(|name| {
            fs::metadata(config.protons_path.join(name).join("proton"))
                .and_then(|metadata| metadata.modified())
                .unwrap_or(SystemTime::UNIX_EPOCH)
        });
        choices.pop().map(|name| config.protons_path.join(name))?
    } else {
        config.protons_path.join(name)
    };
    path.join("proton").is_file().then_some(path)
}

pub fn find_steam_runtime() -> Option<PathBuf> {
    let home = dirs::home_dir()?;
    let roots = [
        home.join(".steam/steam/steamapps/common"),
        home.join(".steam/root/steamapps/common"),
        home.join(".local/share/Steam/steamapps/common"),
    ];
    let names = [
        "SteamLinuxRuntime_4",
        "SteamLinuxRuntime_4-arm64",
        "SteamLinuxRuntime_sniper",
        "SteamLinuxRuntime_soldier",
    ];
    roots
        .into_iter()
        .flat_map(|root| names.iter().map(move |name| root.join(name).join("run")))
        .find(|path| path.is_file())
}

pub fn utility_spec(game: &Game, launcher: &LauncherConfig, utility: &str) -> Result<LaunchSpec> {
    let proton_name = game.proton_name(launcher);
    let proton_path = resolve_proton(launcher, proton_name)
        .with_context(|| format!("Proton runner '{proton_name}' was not found"))?;
    let executable = proton_path.join("files/bin").join(utility);
    if !executable.is_file() {
        bail!(
            "Wine utility '{utility}' was not found in {}",
            proton_path.display()
        );
    }
    let prefix = game.prefix(launcher);
    fs::create_dir_all(&prefix).with_context(|| format!("creating {}", prefix.display()))?;
    let mut environment = BTreeMap::new();
    environment.insert(
        "STEAM_COMPAT_DATA_PATH".to_owned(),
        prefix.to_string_lossy().into_owned(),
    );
    environment.insert(
        "STEAM_COMPAT_CLIENT_INSTALL_PATH".to_owned(),
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join(".steam/steam")
            .to_string_lossy()
            .into_owned(),
    );
    environment.insert("WINEDEBUG".to_owned(), "-all".to_owned());
    Ok(LaunchSpec {
        program: executable,
        args: Vec::new(),
        cwd: game.root.clone(),
        environment,
    })
}

pub fn stop_game(game: &Game, launcher: &LauncherConfig) -> Result<()> {
    let proton_name = game.proton_name(launcher);
    let proton_path = resolve_proton(launcher, proton_name)
        .with_context(|| format!("Proton runner '{proton_name}' was not found"))?;
    let wineserver = proton_path.join("files/bin/wineserver");
    if !wineserver.is_file() {
        bail!("wineserver was not found in {}", proton_path.display());
    }
    let prefix = game.prefix(launcher).join("pfx");
    let status = Command::new(wineserver)
        .arg("-k")
        .env("WINEPREFIX", prefix)
        .status()
        .context("stopping game wineserver")?;
    if status.success() {
        Ok(())
    } else {
        bail!("wineserver exited with {status}")
    }
}

pub fn build_launch_spec(game: &Game, launcher: &LauncherConfig) -> Result<LaunchSpec> {
    let proton_name = game.proton_name(launcher);
    let proton_path = resolve_proton(launcher, proton_name)
        .with_context(|| format!("Proton runner '{proton_name}' was not found"))?;
    let prefix = game.prefix(launcher);
    fs::create_dir_all(&prefix).with_context(|| format!("creating {}", prefix.display()))?;

    let mut environment = BTreeMap::from([
        (
            "STEAM_COMPAT_DATA_PATH".to_owned(),
            prefix.to_string_lossy().into_owned(),
        ),
        (
            "STEAM_COMPAT_CLIENT_INSTALL_PATH".to_owned(),
            dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".steam/steam")
                .to_string_lossy()
                .into_owned(),
        ),
        ("WINEDEBUG".to_owned(), "-all".to_owned()),
        (
            "PROTON_ENABLE_WAYLAND".to_owned(),
            bool_value(game.uses_native_wayland(launcher)),
        ),
    ]);
    if game.uses_wined3d(launcher) {
        environment.insert("PROTON_USE_WINED3D".to_owned(), "1".to_owned());
    } else {
        environment.insert(
            "WINEDLLOVERRIDES".to_owned(),
            format!(
                "d3d11=n;d3d10=n;d3d10core=n;dxgi=n;openvr_api_dxvk=n;d3d12=n;d3d12core=n;d3d9=n;d3d8=n;{}",
                game.overrides
            ),
        );
    }
    for (key, value) in &game.environment {
        environment.insert(key.clone(), value.clone());
    }

    if game.steam_overlay {
        let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("."));
        let overlay_32 = home.join(".steam/steam/ubuntu12_32/gameoverlayrenderer.so");
        let overlay_64 = home.join(".steam/steam/ubuntu12_64/gameoverlayrenderer.so");
        environment.insert(
            "LD_PRELOAD".to_owned(),
            format!(":{}:{}", overlay_32.display(), overlay_64.display()),
        );
        environment.insert(
            "ENABLE_VK_LAYER_VALVE_steam_overlay_1".to_owned(),
            "1".to_owned(),
        );
        environment.insert(
            "SteamOverlayGameId".to_owned(),
            game.fake_steam_id.unwrap_or(480).to_string(),
        );
    }

    let mut args = split_args(&game.args_before);
    args.extend([
        OsString::from("run"),
        game.executable.clone().into_os_string(),
    ]);
    args.extend(split_args(&game.args_after));
    if game.steam_runtime {
        let runtime =
            find_steam_runtime().context("Steam Runtime was enabled but no runtime was found")?;
        args.splice(0..0, [OsString::from(runtime), OsString::from("--")]);
    }
    Ok(LaunchSpec {
        program: proton_path.join("proton"),
        args,
        cwd: game
            .executable
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_path_buf(),
        environment,
    })
}

pub fn start(spec: &LaunchSpec) -> Result<Child> {
    let mut command = Command::new(&spec.program);
    command
        .args(&spec.args)
        .current_dir(&spec.cwd)
        .envs(&spec.environment)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    command
        .spawn()
        .with_context(|| format!("starting {}", spec.command_line()))
}

pub fn start_steam() -> Result<()> {
    if which::which("steam").is_err() {
        bail!("Steam was not found in PATH")
    }
    Command::new("steam")
        .arg("-silent")
        .spawn()
        .context("starting Steam")?;
    Ok(())
}

fn bool_value(value: bool) -> String {
    if value { "1" } else { "0" }.to_owned()
}

fn split_args(value: &str) -> Vec<OsString> {
    value
        .split_whitespace()
        .filter(|value| !value.is_empty())
        .map(OsString::from)
        .collect()
}

fn shell_quote(value: impl AsRef<std::ffi::OsStr>) -> String {
    let value = value.as_ref().to_string_lossy();
    if value
        .chars()
        .all(|character| character.is_ascii_alphanumeric() || "/._-".contains(character))
    {
        value.into_owned()
    } else {
        format!("'{}'", value.replace('\'', "'\\''"))
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn finds_latest_runner_and_builds_environment() {
        let dir = tempdir().unwrap();
        let old = dir.path().join("GE-Proton-9");
        let new = dir.path().join("GE-Proton-10");
        fs::create_dir_all(&old).unwrap();
        fs::create_dir_all(&new).unwrap();
        fs::write(old.join("proton"), b"old").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        fs::write(new.join("proton"), b"new").unwrap();
        let config = LauncherConfig {
            protons_path: dir.path().to_path_buf(),
            prefixes_path: dir.path().join("prefixes"),
            ..Default::default()
        };
        let game = Game::new(
            "Test",
            PathBuf::from("/tmp/game.exe"),
            PathBuf::from("/tmp"),
        );
        let spec = build_launch_spec(&game, &config).unwrap();
        assert_eq!(spec.program, new.join("proton"));
        assert!(spec.environment.contains_key("WINEDLLOVERRIDES"));
    }
}
