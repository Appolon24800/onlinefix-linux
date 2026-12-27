use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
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

pub fn steam_appdetails_url(app_id: u64) -> String {
    format!("https://store.steampowered.com/api/appdetails?appids={app_id}&cc=us&l=en")
}

pub fn fetch_cover(app_id: u64, cache_dir: &Path) -> Result<PathBuf> {
    fs::create_dir_all(cache_dir).with_context(|| format!("creating {}", cache_dir.display()))?;
    let target = cache_dir.join(format!("{app_id}.jpg"));
    if target.is_file() && is_image(&target) {
        return Ok(target);
    }

    if let Some(api_key) = std::env::var_os("STEAMGRIDDB_API_KEY")
        && let Ok(url) = fetch_steamgriddb_url(app_id, &api_key.to_string_lossy())
        && download(&url, &target).is_ok()
    {
        return Ok(target);
    }

    if let Ok(url) = fetch_steam_store_url(app_id)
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

pub fn steam_app_id_from_root(root: &Path) -> Option<u64> {
    let common = root
        .ancestors()
        .find(|path| path.file_name().is_some_and(|name| name == "common"))?;
    let steamapps = common.parent()?;
    let install_dir = root
        .ancestors()
        .find(|path| path.parent().is_some_and(|parent| parent == common))?
        .file_name()?
        .to_str()?;
    let entries = fs::read_dir(steamapps).ok()?;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("appmanifest_") && name.ends_with(".acf"))
        {
            continue;
        }
        let source = fs::read_to_string(path).ok()?;
        let manifest_install_dir = quoted_value(&source, "installdir")?;
        if !manifest_install_dir.eq_ignore_ascii_case(install_dir) {
            continue;
        }
        let app_id = quoted_value(&source, "appid")?.parse().ok()?;
        return Some(app_id);
    }
    None
}

pub fn search_steam_app_id(name: &str) -> Option<u64> {
    let name = name.trim();
    if name.is_empty() || matches!(name.to_ascii_lowercase().as_str(), "game" | "win64") {
        return None;
    }
    let url = format!(
        "https://store.steampowered.com/api/storesearch/?term={}&cc=us&l=en",
        percent_encode(name)
    );
    let mut response = ureq::get(&url).call().ok()?;
    let body: Value = response.body_mut().read_json().ok()?;
    let items = body["items"].as_array()?;
    items
        .iter()
        .find(|item| {
            item["name"]
                .as_str()
                .is_some_and(|item_name| item_name.eq_ignore_ascii_case(name))
        })
        .or_else(|| items.first())
        .and_then(|item| item["id"].as_u64())
}

pub fn fetch_cover_for_game(
    name: &str,
    root: &Path,
    known_app_id: Option<u64>,
    cache_dir: &Path,
) -> Result<(u64, PathBuf)> {
    let mut candidates = Vec::new();
    for app_id in [
        known_app_id,
        steam_app_id_from_root(root),
        search_steam_app_id(name),
    ] {
        if let Some(app_id) = app_id
            && !candidates.contains(&app_id)
        {
            candidates.push(app_id);
        }
    }
    if candidates.is_empty() {
        bail!("no Steam app ID found for {name}");
    }
    let mut last_error = None;
    for app_id in candidates {
        match fetch_cover(app_id, cache_dir) {
            Ok(path) => return Ok((app_id, path)),
            Err(error) => last_error = Some(error),
        }
    }
    Err(last_error.unwrap_or_else(|| anyhow::anyhow!("no Steam artwork found for {name}")))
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

fn fetch_steam_store_url(app_id: u64) -> Result<String> {
    let mut response = ureq::get(&steam_appdetails_url(app_id))
        .call()
        .context("requesting Steam app details")?;
    let body: Value = response
        .body_mut()
        .read_json()
        .context("reading Steam app details")?;
    body[app_id.to_string()]["data"]["header_image"]
        .as_str()
        .map(str::to_owned)
        .context("Steam app details returned no header artwork")
}

fn download(url: &str, target: &Path) -> Result<()> {
    let mut response = ureq::get(url)
        .call()
        .with_context(|| format!("requesting {url}"))?;
    let bytes = response
        .body_mut()
        .read_to_vec()
        .context("reading artwork response")?;
    if !is_image_bytes(&bytes) {
        bail!("artwork response was not an image");
    }
    fs::write(target, bytes).with_context(|| format!("writing {}", target.display()))?;
    Ok(())
}

fn is_image(path: &Path) -> bool {
    fs::read(path)
        .map(|bytes| is_image_bytes(&bytes))
        .unwrap_or(false)
}

fn is_image_bytes(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\xff\xd8\xff")
        || bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(b"GIF8")
        || bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
}

fn quoted_value(source: &str, key: &str) -> Option<String> {
    source.lines().find_map(|line| {
        let mut parts = line.split('"');
        let _ = parts.next()?;
        let current_key = parts.next()?;
        if current_key != key {
            return None;
        }
        let _ = parts.next()?;
        Some(parts.next()?.to_owned())
    })
}

fn percent_encode(value: &str) -> String {
    let mut encoded = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(byte as char);
        } else {
            encoded.push_str(&format!("%{:02X}", byte));
        }
    }
    encoded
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
        assert!(steam_appdetails_url(480).contains("appids=480"));
    }

    #[test]
    fn encodes_store_search_terms() {
        assert_eq!(percent_encode("A game & more"), "A%20game%20%26%20more");
    }
}
