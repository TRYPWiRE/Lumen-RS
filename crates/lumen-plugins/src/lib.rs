//! Lumen's plugin host.
//!
//! * **Packages** (`.lumenplugin`) are small zip files: `manifest.json`, `plugin.wasm`, an optional
//!   `preview.gif` and `icon.png`, and a `SIGNATURE`. The signature (Ed25519) covers every other file, and is
//!   checked against the key built into Lumen when a plugin is installed *and* every time it's loaded.
//! * **The catalogue** lists the published plugins; it is signed the same way.
//! * **The sandbox** runs plugin code with wasmtime. A plugin gets no files, no network and no system calls -
//!   only the picture it was given and four functions (progress, cancelled, error, log). Its memory is capped,
//!   and Cancel stops it within a fraction of a second even if the plugin never checks.

pub mod catalogue;
pub mod manifest;
pub mod net;
pub mod package;
pub mod registry;
pub mod runtime;
pub mod update;

pub use manifest::{Command, Manifest, NewLayer, Param, ParamKind};
pub use package::Package;

#[derive(Debug)]
pub enum Error {
    Invalid(String),
    Signature(String),
    Network(String),
    Runtime(String),
    Cancelled,
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Invalid(s) => write!(f, "{s}"),
            Error::Signature(s) => write!(f, "{s}"),
            Error::Network(s) => write!(f, "{s}"),
            Error::Runtime(s) => write!(f, "{s}"),
            Error::Cancelled => write!(f, "Cancelled."),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// The public key official plugins are signed with (empty when this build has none).
pub const PUBLIC_KEY_HEX: &str = env!("LUMEN_PLUGIN_PUBLIC_KEY");

pub fn trusted_key() -> Option<ed25519_dalek::VerifyingKey> {
    let bytes: [u8; 32] = hex::decode(PUBLIC_KEY_HEX).ok()?.try_into().ok()?;
    ed25519_dalek::VerifyingKey::from_bytes(&bytes).ok()
}

/// Compare dotted versions ("1.2.10" > "1.2.9"). Pre-release tags ("-beta.1") sort before the release.
pub fn version_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    let split = |v: &str| -> (Vec<u64>, String) {
        let v = v.trim().trim_start_matches(['v', 'V']);
        let (main, pre) = v.split_once('-').unwrap_or((v, ""));
        (main.split('.').map(|p| p.parse().unwrap_or(0)).collect(), pre.to_string())
    };
    let (ma, pa) = split(a);
    let (mb, pb) = split(b);
    let n = ma.len().max(mb.len());
    for i in 0..n {
        let (x, y) = (ma.get(i).copied().unwrap_or(0), mb.get(i).copied().unwrap_or(0));
        if x != y {
            return x.cmp(&y);
        }
    }
    match (pa.is_empty(), pb.is_empty()) {
        (true, true) => std::cmp::Ordering::Equal,
        (true, false) => std::cmp::Ordering::Greater,
        (false, true) => std::cmp::Ordering::Less,
        (false, false) => {
            // "beta.10" > "beta.9": numeric parts compare as numbers
            let (xa, xb): (Vec<&str>, Vec<&str>) = (pa.split('.').collect(), pb.split('.').collect());
            for (x, y) in xa.iter().zip(&xb) {
                let o = match (x.parse::<u64>(), y.parse::<u64>()) {
                    (Ok(a), Ok(b)) => a.cmp(&b),
                    (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                    (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                    _ => x.cmp(y),
                };
                if o != std::cmp::Ordering::Equal {
                    return o;
                }
            }
            xa.len().cmp(&xb.len())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::version_cmp;
    use std::cmp::Ordering::*;

    #[test]
    fn versions() {
        assert_eq!(version_cmp("1.2.10", "1.2.9"), Greater);
        assert_eq!(version_cmp("v1.0", "1.0.0"), Equal);
        assert_eq!(version_cmp("1.0.0-beta.1", "1.0.0"), Less);
        assert_eq!(version_cmp("0.9", "1.0.0-beta.1"), Less);
        assert_eq!(version_cmp("1.0.0-beta.10", "1.0.0-beta.9"), Greater);
        assert_eq!(version_cmp("1.0.0-rc.1", "1.0.0-beta.3"), Greater);
    }
}
