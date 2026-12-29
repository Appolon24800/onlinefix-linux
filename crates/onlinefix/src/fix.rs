use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use walkdir::WalkDir;

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum FixKind {
    #[default]
    Unknown,
    OnlineFix,
    FreeTp,
    Photon,
    EosFix,
    Combined,
}

#[derive(Clone, Debug, Default)]
pub struct FixDetection {
    pub kind: FixKind,
    pub overrides: String,
    pub real_app_id: Option<String>,
    pub fake_app_id: Option<String>,
    pub fix_path: Option<PathBuf>,
    pub patched_photon: bool,
    pub files: Vec<PathBuf>,
}

impl FixDetection {
    pub fn is_fix_game(&self) -> bool {
        // Override lists and generic Wine DLLs are common in every Proton
        // installation.  Only an identified fix marker makes a directory a
        // game candidate.
        self.kind != FixKind::Unknown
    }
}

pub fn detect_and_prepare(root: &Path) -> Result<FixDetection> {
    let mut detection = FixDetection::default();
    let mut overrides = BTreeSet::new();
    let mut ini_values = Vec::new();

    for entry in WalkDir::new(root)
        .follow_links(true)
        .into_iter()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_file())
    {
        let path = entry.path();
        let filename = path
            .file_name()
            .and_then(|value| value.to_str())
            .unwrap_or_default();
        let lower_name = filename.to_ascii_lowercase();
        let parent = path.parent().unwrap_or(root);

        if lower_name == "winmm.txt" || lower_name == "dlllist.txt" {
            detection.files.push(path.to_path_buf());
            for line in fs::read_to_string(path)
                .with_context(|| format!("reading {}", path.display()))?
                .lines()
            {
                let line = line.trim().replace('\\', "/");
                if line.to_ascii_lowercase().ends_with(".dll")
                    && let Some(stem) = Path::new(&line).file_stem().and_then(|s| s.to_str())
                {
                    overrides.insert(format!("{}=n", stem.to_ascii_lowercase()));
                }
            }
            continue;
        }

        if lower_name == "onlinefix.ini" || lower_name == "steamfix.ini" {
            detection.files.push(path.to_path_buf());
            let values = parse_ini(path)?;
            let real = values
                .get("onlinefix linux.realappid")
                .or_else(|| values.get("main.realappid"))
                .cloned();
            let fake = values.get("main.fakeappid").cloned();
            if lower_name == "steamfix.ini" {
                if !values.keys().any(|key| key.starts_with("onlinefix linux."))
                    && let (Some(real), Some(fake)) = (real.as_deref(), fake.as_deref())
                {
                    patch_ini_value(path, "Main", "RealAppId", fake)?;
                    patch_ini_value(path, "OnlineFix Linux", "RealAppId", real)?;
                }
                if values.contains_key("misc.extraprotection") {
                    patch_ini_value(path, "Misc", "ExtraProtection", "false")?;
                }
            }
            if detection.real_app_id.is_none() {
                detection.real_app_id = real.clone();
            }
            if detection.fake_app_id.is_none() {
                detection.fake_app_id = fake.clone();
            }
            ini_values.push((path.to_path_buf(), values));
            if lower_name == "steamfix.ini" {
                detection.kind = match detection.kind {
                    FixKind::Unknown => FixKind::FreeTp,
                    _ => FixKind::Combined,
                };
            } else if detection.kind == FixKind::Unknown {
                detection.kind = FixKind::OnlineFix;
            }
            continue;
        }

        if lower_name.starts_with("steamfix") && lower_name.ends_with(".dll") {
            detection
                .fix_path
                .get_or_insert_with(|| parent.to_path_buf());
            detection.files.push(path.to_path_buf());
            if detection.kind == FixKind::Unknown {
                detection.kind = FixKind::OnlineFix;
            }
        }

        if lower_name.starts_with("eos") && lower_name.ends_with(".dll") {
            detection.files.push(path.to_path_buf());
            detection.kind = match detection.kind {
                FixKind::Unknown => FixKind::EosFix,
                _ => FixKind::Combined,
            };
        }

        if lower_name.contains("epicfix") && lower_name.ends_with(".dll") {
            detection.files.push(path.to_path_buf());
            detection.kind = match detection.kind {
                FixKind::Unknown => FixKind::EosFix,
                _ => FixKind::Combined,
            };
        }

        let photon_marker =
            lower_name.starts_with("launch_data.of") || lower_name == "onlinefix.json";
        if photon_marker
            && parent.join("Launcher.exe").is_file()
            && !parent.join("Newtonsoft.Json.dll").is_file()
        {
            if install_newtonsoft(parent)? {
                detection.patched_photon = true;
            }
            detection.files.push(path.to_path_buf());
            detection.kind = match detection.kind {
                FixKind::Unknown => FixKind::Photon,
                _ => FixKind::Combined,
            };
        }

        if (lower_name.starts_with("win") && lower_name.ends_with(".dll"))
            || lower_name.starts_with("onlinefix")
            || lower_name.starts_with("steamfix")
            || lower_name.starts_with("eosfix")
            || lower_name.starts_with("epicfix")
        {
            detection.files.push(path.to_path_buf());
            let stem = path
                .file_stem()
                .and_then(|value| value.to_str())
                .unwrap_or_default();
            overrides.insert(format!("{}=n,b", stem.to_ascii_lowercase()));
            if lower_name.starts_with("onlinefix") && detection.kind == FixKind::Unknown {
                detection.kind = FixKind::OnlineFix;
            }
        }
    }

    for (path, values) in ini_values {
        if path
            .file_name()
            .and_then(|value| value.to_str())
            .is_some_and(|value| value.eq_ignore_ascii_case("steamfix.ini"))
            && !values.keys().any(|key| key.starts_with("onlinefix linux."))
        {
            detection.kind = FixKind::FreeTp;
        }
    }

    detection.overrides = overrides.into_iter().collect::<Vec<_>>().join(";");
    Ok(detection)
}

fn parse_ini(path: &Path) -> Result<std::collections::BTreeMap<String, String>> {
    let mut values = std::collections::BTreeMap::new();
    let mut section = String::new();
    for line in fs::read_to_string(path)
        .with_context(|| format!("reading {}", path.display()))?
        .lines()
    {
        let line = line.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(section_name) = line
            .strip_prefix('[')
            .and_then(|line| line.strip_suffix(']'))
        {
            section = section_name.trim().to_ascii_lowercase();
            continue;
        }
        if let Some((key, value)) = line.split_once('=') {
            values.insert(
                format!("{}.{}", section, key.trim().to_ascii_lowercase()),
                value.trim().to_owned(),
            );
        }
    }
    Ok(values)
}

fn patch_ini_value(path: &Path, section: &str, key: &str, value: &str) -> Result<()> {
    let source = fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let mut lines = source.lines().map(str::to_owned).collect::<Vec<_>>();
    let mut current_section = String::new();
    let mut found = false;
    for line in &mut lines {
        let trimmed = line.trim();
        if let Some(name) = trimmed
            .strip_prefix('[')
            .and_then(|name| name.strip_suffix(']'))
        {
            current_section = name.trim().to_ascii_lowercase();
        } else if current_section.eq_ignore_ascii_case(section)
            && let Some((existing_key, _)) = trimmed.split_once('=')
            && existing_key.trim().eq_ignore_ascii_case(key)
        {
            *line = format!("{key}={value}");
            found = true;
        }
    }
    if !found {
        if !lines.is_empty() && !lines.last().is_some_and(|line| line.is_empty()) {
            lines.push(String::new());
        }
        lines.push(format!("[{section}]"));
        lines.push(format!("{key}={value}"));
    }
    fs::write(path, format!("{}\n", lines.join("\n")))
        .with_context(|| format!("writing {}", path.display()))?;
    Ok(())
}

fn install_newtonsoft(parent: &Path) -> Result<bool> {
    let source = include_bytes!("../assets/Newtonsoft.Json.dll");
    if source.is_empty() {
        return Ok(false);
    }
    let target = parent.join("Newtonsoft.Json.dll");
    fs::write(&target, source).with_context(|| format!("writing {}", target.display()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn detects_onlinefix_dll_and_winmm_overrides() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("SteamFix64.dll"), b"dll").unwrap();
        fs::write(dir.path().join("winmm.txt"), b"foo\\OnlineFix.dll\n").unwrap();
        let detection = detect_and_prepare(dir.path()).unwrap();
        assert_eq!(detection.kind, FixKind::OnlineFix);
        assert!(detection.overrides.contains("steamfix64=n,b"));
        assert!(detection.overrides.contains("onlinefix=n"));
    }

    #[test]
    fn applies_freetp_compatibility_patch() {
        let dir = tempdir().unwrap();
        let ini = dir.path().join("SteamFix.ini");
        fs::write(
            &ini,
            "[Main]\nRealAppId=123\nFakeAppId=480\n[Misc]\nExtraProtection=true\n",
        )
        .unwrap();
        let detection = detect_and_prepare(dir.path()).unwrap();
        assert_eq!(detection.kind, FixKind::FreeTp);
        let patched = fs::read_to_string(ini).unwrap();
        assert!(patched.contains("[OnlineFix Linux]"));
        assert!(patched.contains("RealAppId=123"));
        assert!(patched.contains("ExtraProtection=false"));
    }

    #[test]
    fn detects_photon_marker_and_writes_dependency() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("Launcher.exe"), b"exe").unwrap();
        fs::write(dir.path().join("onlinefix.json"), b"{}").unwrap();
        let detection = detect_and_prepare(dir.path()).unwrap();
        assert_eq!(detection.kind, FixKind::Photon);
        assert!(detection.patched_photon);
        assert!(dir.path().join("Newtonsoft.Json.dll").is_file());
    }
}
