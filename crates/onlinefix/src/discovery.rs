use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::Result;
use walkdir::WalkDir;

use crate::fix::{FixDetection, detect_and_prepare};
use crate::model::Game;

#[derive(Clone, Debug)]
pub struct GameCandidate {
    pub name: String,
    pub executable: PathBuf,
    pub root: PathBuf,
    pub fix: FixDetection,
}

pub fn scan_paths(paths: &[PathBuf]) -> Result<Vec<GameCandidate>> {
    let mut candidates = Vec::new();
    let mut seen = HashSet::new();
    for path in paths {
        if !path.is_dir() {
            continue;
        }
        for entry in WalkDir::new(path)
            .follow_links(true)
            .max_depth(8)
            .into_iter()
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_file())
        {
            let executable = entry.path();
            if !is_game_executable(executable) {
                continue;
            }
            let root = executable.parent().unwrap_or(path).to_path_buf();
            let key = executable
                .canonicalize()
                .unwrap_or_else(|_| executable.to_path_buf());
            if !seen.insert(key) {
                continue;
            }
            let fix = detect_and_prepare(&root)?;
            if !fix.is_fix_game() {
                continue;
            }
            candidates.push(GameCandidate {
                name: display_name(&root, executable),
                executable: executable.to_path_buf(),
                root,
                fix,
            });
        }
    }
    candidates.sort_by_key(|candidate| candidate.name.to_ascii_lowercase());
    Ok(candidates)
}

pub fn candidate_to_game(candidate: GameCandidate) -> Game {
    let mut game = Game::new(candidate.name, candidate.executable, candidate.root);
    game.overrides = candidate.fix.overrides;
    game.fake_steam_id = candidate
        .fix
        .fake_app_id
        .as_deref()
        .and_then(|value| value.parse::<u64>().ok());
    game.steam_app_id = candidate
        .fix
        .real_app_id
        .as_deref()
        .and_then(|value| value.parse::<u64>().ok())
        .or(game.fake_steam_id);
    game
}

fn is_game_executable(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|value| value.to_str()) else {
        return false;
    };
    if !path
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
    {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    !(lower.starts_with("unins")
        || lower.starts_with("unitycrashhandler")
        || lower.starts_with("crashreportclient")
        || lower == "launcher.exe")
}

fn display_name(root: &Path, executable: &Path) -> String {
    root.file_name()
        .or_else(|| executable.file_stem())
        .and_then(|value| value.to_str())
        .filter(|value| !value.is_empty())
        .unwrap_or("Game")
        .to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::tempdir;

    #[test]
    fn scans_only_fix_games_and_skips_launchers() {
        let dir = tempdir().unwrap();
        let game = dir.path().join("My Game");
        fs::create_dir_all(&game).unwrap();
        fs::write(game.join("Game.exe"), b"exe").unwrap();
        fs::write(game.join("SteamFix64.dll"), b"dll").unwrap();
        fs::write(game.join("Launcher.exe"), b"launcher").unwrap();
        let results = scan_paths(&[dir.path().to_path_buf()]).unwrap();
        assert_eq!(results.len(), 1);
        assert_eq!(results[0].name, "My Game");
    }
}
