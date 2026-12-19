//! `.lumenplugin` packages: reading them safely, checking their signature, and (for the developer tools)
//! building and signing them.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use base64::Engine as _;
use ed25519_dalek::{Signature, Signer, SigningKey, Verifier, VerifyingKey};
use sha2::{Digest, Sha256};

use crate::manifest::Manifest;
use crate::{Error, Result};

pub const EXT: &str = "lumenplugin";
/// Biggest package Lumen accepts.
pub const MAX_PACKAGE: u64 = 64 * 1024 * 1024;
const ALLOWED: &[&str] = &["manifest.json", "plugin.wasm", "preview.gif", "icon.png", "SIGNATURE"];
const MAX_FILE: u64 = 48 * 1024 * 1024;

#[derive(Clone, Debug)]
pub struct Package {
    pub manifest: Manifest,
    pub files: BTreeMap<String, Vec<u8>>,
}

/// What the signature covers: every file except SIGNATURE, by name, size and SHA-256.
pub fn digest(files: &BTreeMap<String, Vec<u8>>) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(b"LUMEN-PLUGIN-V1\0");
    for (name, data) in files {
        if name == "SIGNATURE" {
            continue;
        }
        h.update(name.as_bytes());
        h.update([0u8]);
        h.update((data.len() as u64).to_be_bytes());
        h.update(Sha256::digest(data));
    }
    h.finalize().into()
}

pub fn sha256_hex(data: &[u8]) -> String {
    hex::encode(Sha256::digest(data))
}

impl Package {
    /// Read and check a package. `key` = None skips the signature check (developer tools only).
    pub fn from_bytes(bytes: &[u8], key: Option<&VerifyingKey>) -> Result<Package> {
        if bytes.len() as u64 > MAX_PACKAGE {
            return Err(Error::Invalid("The plugin file is too big.".into()));
        }
        let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|_| Error::Invalid("That isn't a Lumen plugin file.".into()))?;
        if zip.len() > ALLOWED.len() {
            return Err(Error::Invalid("The plugin file has unexpected contents.".into()));
        }
        let mut files = BTreeMap::new();
        for i in 0..zip.len() {
            let mut f = zip.by_index(i).map_err(|_| Error::Invalid("The plugin file is damaged.".into()))?;
            let name = f.name().to_string();
            // exact names only: no folders, no "../", nothing extracted to disk
            if !ALLOWED.contains(&name.as_str()) || files.contains_key(&name) {
                return Err(Error::Invalid(format!("The plugin file contains something it shouldn't (“{name}”).")));
            }
            if f.size() > MAX_FILE {
                return Err(Error::Invalid("The plugin file is too big.".into()));
            }
            let mut data = Vec::with_capacity(f.size() as usize);
            // read at most MAX_FILE + 1 bytes even if the size in the header lies
            (&mut f).take(MAX_FILE + 1).read_to_end(&mut data).map_err(|_| Error::Invalid("The plugin file is damaged.".into()))?;
            if data.len() as u64 > MAX_FILE {
                return Err(Error::Invalid("The plugin file is too big.".into()));
            }
            files.insert(name, data);
        }
        let manifest = Manifest::parse(files.get("manifest.json").ok_or_else(|| Error::Invalid("The plugin has no manifest.".into()))?)?;
        if !files.contains_key("plugin.wasm") {
            return Err(Error::Invalid("The plugin has no code.".into()));
        }
        if let Some(key) = key {
            let sig_b64 = files.get("SIGNATURE").ok_or_else(|| Error::Signature(format!("{} isn't signed, so Lumen won't run it.", manifest.name)))?;
            let raw = base64::engine::general_purpose::STANDARD.decode(String::from_utf8_lossy(sig_b64).trim())
                .map_err(|_| Error::Signature("The plugin's signature is damaged.".into()))?;
            let sig = Signature::from_slice(&raw).map_err(|_| Error::Signature("The plugin's signature is damaged.".into()))?;
            key.verify(&digest(&files), &sig).map_err(|_| {
                Error::Signature(format!("{} wasn't published by Lumen (or was changed since), so it won't be installed.", manifest.name))
            })?;
        }
        Ok(Package { manifest, files })
    }

    pub fn wasm(&self) -> &[u8] {
        &self.files["plugin.wasm"]
    }

    pub fn preview(&self) -> Option<&[u8]> {
        self.files.get("preview.gif").map(|v| v.as_slice())
    }

    pub fn icon(&self) -> Option<&[u8]> {
        self.files.get("icon.png").map(|v| v.as_slice())
    }

    /// Build a signed package (developer tools).
    pub fn build(manifest_json: &[u8], wasm: &[u8], preview: Option<&[u8]>, icon: Option<&[u8]>, key: &SigningKey) -> Result<Vec<u8>> {
        Manifest::parse(manifest_json)?;
        let mut files = BTreeMap::new();
        files.insert("manifest.json".to_string(), manifest_json.to_vec());
        files.insert("plugin.wasm".to_string(), wasm.to_vec());
        if let Some(p) = preview {
            files.insert("preview.gif".to_string(), p.to_vec());
        }
        if let Some(i) = icon {
            files.insert("icon.png".to_string(), i.to_vec());
        }
        let sig = key.sign(&digest(&files));
        files.insert("SIGNATURE".to_string(), base64::engine::general_purpose::STANDARD.encode(sig.to_bytes()).into_bytes());
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            // fixed timestamps so the same input always gives the same file
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated)
                .last_modified_time(zip::DateTime::default());
            for (name, data) in &files {
                zw.start_file(name.as_str(), opts).map_err(|e| Error::Invalid(e.to_string()))?;
                zw.write_all(data)?;
            }
            zw.finish().map_err(|e| Error::Invalid(e.to_string()))?;
        }
        Ok(buf.into_inner())
    }
}

/// Sign arbitrary bytes (the catalogue). Returns base64.
pub fn sign_bytes(data: &[u8], key: &SigningKey) -> String {
    let mut h = Sha256::new();
    h.update(b"LUMEN-CATALOGUE-V1\0");
    h.update(data);
    base64::engine::general_purpose::STANDARD.encode(key.sign(&h.finalize()).to_bytes())
}

pub fn verify_bytes(data: &[u8], sig_b64: &str, key: &VerifyingKey) -> Result<()> {
    let raw = base64::engine::general_purpose::STANDARD.decode(sig_b64.trim()).map_err(|_| Error::Signature("Bad signature.".into()))?;
    let sig = Signature::from_slice(&raw).map_err(|_| Error::Signature("Bad signature.".into()))?;
    let mut h = Sha256::new();
    h.update(b"LUMEN-CATALOGUE-V1\0");
    h.update(data);
    key.verify(&h.finalize(), &sig).map_err(|_| Error::Signature("The plugin list's signature doesn't match.".into()))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    pub const MANIFEST: &[u8] = br#"{"id":"demo","name":"Demo","version":"1.0.0","commands":[{"id":"invert","name":"Invert Demo"}]}"#;

    #[test]
    fn signed_package_round_trip_and_tamper_detection() {
        let k = key();
        let bytes = Package::build(MANIFEST, b"\0asm fake", Some(b"GIF89a"), None, &k).unwrap();
        let again = Package::build(MANIFEST, b"\0asm fake", Some(b"GIF89a"), None, &k).unwrap();
        assert_eq!(bytes, again, "packages are reproducible");
        let p = Package::from_bytes(&bytes, Some(&k.verifying_key())).unwrap();
        assert_eq!(p.manifest.id, "demo");
        assert_eq!(p.preview(), Some(&b"GIF89a"[..]));
        // a different key is refused
        let other = SigningKey::from_bytes(&[9u8; 32]);
        assert!(matches!(Package::from_bytes(&bytes, Some(&other.verifying_key())), Err(Error::Signature(_))));
        // changing the code is refused
        let mut files = p.files.clone();
        files.insert("plugin.wasm".into(), b"\0asm evil".to_vec());
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            for (n, d) in &files {
                zw.start_file(n.as_str(), zip::write::SimpleFileOptions::default()).unwrap();
                zw.write_all(d).unwrap();
            }
            zw.finish().unwrap();
        }
        assert!(matches!(Package::from_bytes(&buf.into_inner(), Some(&k.verifying_key())), Err(Error::Signature(_))));
    }

    #[test]
    fn refuses_odd_contents() {
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zw = zip::ZipWriter::new(&mut buf);
            zw.start_file("../evil.dll", zip::write::SimpleFileOptions::default()).unwrap();
            zw.write_all(b"x").unwrap();
            zw.finish().unwrap();
        }
        assert!(Package::from_bytes(&buf.into_inner(), None).is_err());
        assert!(Package::from_bytes(b"not a zip", None).is_err());
        let sig = sign_bytes(b"hello", &key());
        assert!(verify_bytes(b"hello", &sig, &key().verifying_key()).is_ok());
        assert!(verify_bytes(b"hellO", &sig, &key().verifying_key()).is_err());
    }
}
