use std::fs::{self, File};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;
use serde::Deserialize;
use tar::Archive;

#[derive(Clone, Debug, Deserialize)]
pub struct ProtonRelease {
    pub tag_name: String,
    pub assets: Vec<ProtonAsset>,
}

#[derive(Clone, Debug, Deserialize)]
pub struct ProtonAsset {
    pub name: String,
    pub browser_download_url: String,
}

pub fn available_releases() -> Result<Vec<ProtonRelease>> {
    let mut response = ureq::get(
        "https://api.github.com/repos/GloriousEggroll/proton-ge-custom/releases?per_page=30",
    )
    .header("User-Agent", "onlinefix-linux")
    .call()
    .context("requesting GE-Proton releases")?;
    response
        .body_mut()
        .read_json()
        .context("reading GE-Proton releases")
}

pub fn latest_release_for_arch<'a>(
    releases: &'a [ProtonRelease],
    arch: &str,
) -> Option<(&'a ProtonRelease, &'a ProtonAsset)> {
    releases.iter().find_map(|release| {
        release.assets.iter().find_map(|asset| {
            let is_archive = asset.name.ends_with(".tar.gz");
            let is_arch = match arch {
                "aarch64" => asset.name.contains("aarch64"),
                _ => !asset.name.contains("aarch64"),
            };
            (is_archive && is_arch).then_some((release, asset))
        })
    })
}

pub fn install_latest(protons_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(protons_dir)
        .with_context(|| format!("creating {}", protons_dir.display()))?;
    let releases = available_releases()?;
    let arch = if cfg!(target_arch = "aarch64") {
        "aarch64"
    } else {
        "x86_64"
    };
    let Some((release, asset)) = latest_release_for_arch(&releases, arch) else {
        bail!("no GE-Proton archive was found for {arch}");
    };
    let temp =
        std::env::temp_dir().join(format!("onlinefix-ge-proton-{}.tar.gz", std::process::id()));
    let mut response = ureq::get(&asset.browser_download_url)
        .header("User-Agent", "onlinefix-linux")
        .call()
        .context("downloading GE-Proton")?;
    let bytes = response
        .body_mut()
        .read_to_vec()
        .context("reading GE-Proton archive")?;
    fs::write(&temp, bytes).context("saving GE-Proton archive")?;
    let archive = File::open(&temp).context("opening GE-Proton archive")?;
    let decoder = GzDecoder::new(archive);
    let mut archive = Archive::new(decoder);
    archive
        .unpack(protons_dir)
        .context("unpacking GE-Proton archive")?;
    let installed = protons_dir.join(&release.tag_name);
    if !installed.join("proton").is_file() {
        bail!("GE-Proton unpacked without a proton executable")
    }
    Ok(installed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_matching_architecture_and_archive() {
        let releases = vec![ProtonRelease {
            tag_name: "GE-Proton-Test".to_owned(),
            assets: vec![
                ProtonAsset {
                    name: "GE-Proton-Test-aarch64.tar.gz".to_owned(),
                    browser_download_url: "a".to_owned(),
                },
                ProtonAsset {
                    name: "GE-Proton-Test.tar.gz".to_owned(),
                    browser_download_url: "b".to_owned(),
                },
            ],
        }];
        assert_eq!(
            latest_release_for_arch(&releases, "x86_64")
                .unwrap()
                .1
                .browser_download_url,
            "b"
        );
        assert_eq!(
            latest_release_for_arch(&releases, "aarch64")
                .unwrap()
                .1
                .browser_download_url,
            "a"
        );
    }
}
