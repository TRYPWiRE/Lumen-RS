//! Lumen's own updates. The release list is signed with the same key as plugins, and the installer is checked
//! against its SHA-256 and size before it's run, so a hijacked download can't install anything.

use std::sync::atomic::AtomicBool;

use serde::{Deserialize, Serialize};

use crate::{catalogue::REPO, net, package, Error, Result};

pub const MAX_INSTALLER: u64 = 400 * 1024 * 1024;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct AppUpdate {
    pub version: String,
    pub url: String,
    pub size: u64,
    pub sha256: String,
    #[serde(default)]
    pub notes: String,
}

pub fn update_url() -> String {
    std::env::var("LUMEN_UPDATE_URL").ok().filter(|u| net::host_allowed(u))
        .unwrap_or_else(|| format!("https://raw.githubusercontent.com/{REPO}/main/dist/app/latest.json"))
}

impl AppUpdate {
    pub fn parse_verified(json: &[u8], sig: &str, key: &ed25519_dalek::VerifyingKey) -> Result<AppUpdate> {
        package::verify_bytes(json, sig, key)?;
        let u: AppUpdate = serde_json::from_slice(json).map_err(|e| Error::Invalid(format!("The update info is damaged: {e}")))?;
        if !net::host_allowed(&u.url) || u.size == 0 || u.size > MAX_INSTALLER || u.sha256.len() != 64 {
            return Err(Error::Invalid("The update info isn't valid.".into()));
        }
        Ok(u)
    }

    /// The newest release, if it's newer than `current`.
    pub fn check(current: &str, cancel: &AtomicBool) -> Result<Option<AppUpdate>> {
        let key = crate::trusted_key().ok_or_else(|| Error::Signature("This copy of Lumen can't check for updates (no key).".into()))?;
        let url = update_url();
        let json = net::get(&url, 256 * 1024, cancel, &mut |_, _| {})?;
        let sig = net::get(&format!("{url}.sig"), 4096, cancel, &mut |_, _| {})?;
        let u = AppUpdate::parse_verified(&json, String::from_utf8_lossy(&sig).trim(), &key)?;
        Ok((crate::version_cmp(&u.version, current) == std::cmp::Ordering::Greater).then_some(u))
    }

    pub fn download(&self, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>> {
        let bytes = net::get(&self.url, self.size, cancel, progress)?;
        if bytes.len() as u64 != self.size || package::sha256_hex(&bytes) != self.sha256.to_ascii_lowercase() {
            return Err(Error::Signature("The update download was damaged - please try again.".into()));
        }
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signed_update_info() {
        let key = crate::package::tests::key();
        let u = AppUpdate { version: "1.2.0".into(), url: "https://github.com/TRYPWiRE/Lumen-RS/releases/download/v1.2.0/LumenSetup-1.2.0.exe".into(),
            size: 10, sha256: "a".repeat(64), notes: String::new() };
        let json = serde_json::to_vec(&u).unwrap();
        let sig = package::sign_bytes(&json, &key);
        assert_eq!(AppUpdate::parse_verified(&json, &sig, &key.verifying_key()).unwrap(), u);
        let mut evil = u.clone();
        evil.url = "https://evil.example/x.exe".into();
        let ej = serde_json::to_vec(&evil).unwrap();
        assert!(AppUpdate::parse_verified(&ej, &sig, &key.verifying_key()).is_err(), "signature no longer matches");
        let esig = package::sign_bytes(&ej, &key);
        assert!(AppUpdate::parse_verified(&ej, &esig, &key.verifying_key()).is_err(), "host not allowed even if signed");
    }
}
