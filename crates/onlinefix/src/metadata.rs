use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde_json::Value;

pub fn steam_header_url(app_id: u64) -> String {
    format!("https://cdn.akamai.steamstatic.com/steam/apps/{app_id}/header.jpg")
}

pub fn steam_library_url(app_id: u64) -> String {
    format!("https://cdn.akamai.steamstatic.com/steam/apps/{app_id}/library_600x900.jpg")
}

pub fn steamgriddb_search_url(app_id: u64) -> String {
    format!("https://www.steamgriddb.com/api/v2/grids/steam/{app_id}?dimensions=600x900")
}

pub fn fetch_cover(app_id: u64, cache_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir).with_context(|| format!("creating {}", cache_dir.display()))?;
    let target = cache_dir.join(format!("{app_id}.jpg"));
    if target.is_file() {
        return Ok(target);
    }

    if let Some(api_key) = std::env::var_os("STEAMGRIDDB_API_KEY")
        && let Ok(url) = fetch_steamgriddb_url(app_id, &api_key.to_string_lossy())
        && download(&url, &target).is_ok()
    {
        return Ok(target);
    }

    let header = steam_header_url(app_id);
    if download(&header, &target).is_err() {
        let library = steam_library_url(app_id);
        download(&library, &target)
            .with_context(|| format!("fetching Steam cover for app {app_id}"))?;
    }
    Ok(target)
}

fn fetch_steamgriddb_url(app_id: u64, api_key: &str) -> Result<String> {
    let mut response = ureq::get(&steamgriddb_search_url(app_id))
        .header("Authorization", &format!("Bearer {api_key}"))
        .call()
        .context("requesting SteamGridDB artwork")?;
    let body: Value = response
        .body_mut()
        .read_json()
        .context("reading SteamGridDB response")?;
    body["data"]
        .as_array()
        .and_then(|items| items.first())
        .and_then(|item| item["url"].as_str().or_else(|| item["thumb"].as_str()))
        .map(str::to_owned)
        .context("SteamGridDB returned no artwork")
}

fn download(url: &str, target: &Path) -> Result<()> {
    let mut response = ureq::get(url)
        .call()
        .with_context(|| format!("requesting {url}"))?;
    let bytes = response
        .body_mut()
        .read_to_vec()
        .context("reading artwork response")?;
    fs::write(target, bytes).with_context(|| format!("writing {}", target.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_known_cover_urls() {
        assert_eq!(
            steam_header_url(480),
            "https://cdn.akamai.steamstatic.com/steam/apps/480/header.jpg"
        );
        assert_eq!(
            steam_library_url(480),
            "https://cdn.akamai.steamstatic.com/steam/apps/480/library_600x900.jpg"
        );
        assert!(steamgriddb_search_url(480).contains("/steam/480"));
    }
}
