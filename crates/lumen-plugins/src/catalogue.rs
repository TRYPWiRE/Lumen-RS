//! The list of published plugins, downloaded from GitHub and checked against Lumen's built-in key.

use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::{net, package, Error, Result};

/// Where the published plugins live. Change `REPO` if the project moves.
pub const REPO: &str = "TRYPWiRE/Lumen-RS";

pub fn catalogue_url() -> String {
    format!("https://raw.githubusercontent.com/{REPO}/main/dist/plugins/catalogue.json")
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Entry {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub min_app: String,
    /// Package size in bytes and its SHA-256.
    pub size: u64,
    pub sha256: String,
    pub url: String,
    /// The short animated preview shown in the catalogue.
    #[serde(default)]
    pub preview_url: String,
    #[serde(default)]
    pub preview_sha256: String,
    /// Names of what it adds, for the catalogue page.
    #[serde(default)]
    pub features: Vec<String>,
    #[serde(default)]
    pub category: String,
    /// Permissions the plugin asks for (shown before installing).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub permissions: Vec<String>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Catalogue {
    pub format: u32,
    /// When it was signed (seconds since 1970). Lumen refuses a list older than one it has already seen, so an
    /// old (signed) list can't be replayed to offer outdated plugins.
    #[serde(default)]
    pub published: u64,
    pub plugins: Vec<Entry>,
}

impl Catalogue {
    pub fn parse_verified(json: &[u8], sig: &str, key: &ed25519_dalek::VerifyingKey) -> Result<Catalogue> {
        package::verify_bytes(json, sig, key)?;
        let c: Catalogue = serde_json::from_slice(json).map_err(|e| Error::Invalid(format!("The plugin list is damaged: {e}")))?;
        for e in &c.plugins {
            if !net::host_allowed(&e.url) || (!e.preview_url.is_empty() && !net::host_allowed(&e.preview_url)) {
                return Err(Error::Invalid("The plugin list points somewhere Lumen doesn't download from.".into()));
            }
        }
        Ok(c)
    }

    /// Download and check the catalogue.
    pub fn fetch(cancel: &AtomicBool) -> Result<Catalogue> {
        let key = crate::trusted_key().ok_or_else(|| Error::Signature("This copy of Lumen has no plugin key, so it can't install plugins.".into()))?;
        if let Some(dir) = test_dir() {
            let json = std::fs::read(dir.join("catalogue.json"))?;
            let sig = std::fs::read_to_string(dir.join("catalogue.json.sig"))?;
            return Catalogue::parse_verified(&json, sig.trim(), &key);
        }
        let url = catalogue_url();
        let json = net::get(&url, 4 * 1024 * 1024, cancel, &mut |_, _| {})?;
        let sig = net::get(&format!("{url}.sig"), 4096, cancel, &mut |_, _| {})?;
        Catalogue::parse_verified(&json, &String::from_utf8_lossy(&sig), &key)
    }
}

/// Debug builds only: LUMEN_TEST_CATALOGUE=<folder> reads the catalogue and files from a local folder (by file
/// name) instead of GitHub, for testing the catalogue window. Signatures and hashes are still checked. Release
/// builds ignore it.
fn test_dir() -> Option<std::path::PathBuf> {
    if cfg!(debug_assertions) {
        std::env::var_os("LUMEN_TEST_CATALOGUE").map(std::path::PathBuf::from)
    } else {
        None
    }
}

fn get(url: &str, max: u64, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>> {
    if let Some(dir) = test_dir() {
        let name = url.rsplit('/').next().unwrap_or("");
        let sub = if url.contains("/previews/") { dir.join("previews") } else { dir };
        std::thread::sleep(std::time::Duration::from_millis(400));
        let b = std::fs::read(sub.join(name))?;
        progress(b.len() as u64, b.len() as u64);
        return Ok(b);
    }
    net::get(url, max, cancel, progress)
}

/// Download a plugin package and check it matches the catalogue (size and SHA-256).
pub fn download(e: &Entry, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>> {
    let bytes = get(&e.url, e.size.min(package::MAX_PACKAGE), cancel, progress)?;
    if bytes.len() as u64 != e.size || package::sha256_hex(&bytes) != e.sha256.to_ascii_lowercase() {
        return Err(Error::Signature(format!("The download of {} was damaged - please try again.", e.name)));
    }
    Ok(bytes)
}

/// Download an entry's preview animation (checked against the catalogue's SHA-256).
pub fn preview(e: &Entry, cancel: &AtomicBool) -> Result<Vec<u8>> {
    if e.preview_url.is_empty() {
        return Err(Error::Invalid("No preview.".into()));
    }
    let bytes = get(&e.preview_url, 12 * 1024 * 1024, cancel, &mut |_, _| {})?;
    if !e.preview_sha256.is_empty() && package::sha256_hex(&bytes) != e.preview_sha256.to_ascii_lowercase() {
        return Err(Error::Signature("The preview was damaged.".into()));
    }
    Ok(bytes)
}
