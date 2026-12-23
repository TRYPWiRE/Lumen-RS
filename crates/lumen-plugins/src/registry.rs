//! Installed plugins: kept as their signed package files in Lumen's data folder, re-checked on every load.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use ed25519_dalek::VerifyingKey;

use crate::package::{Package, EXT};
use crate::runtime::Plugin;
use crate::{Error, Result};

pub struct Installed {
    pub package: Package,
    pub path: PathBuf,
    compiled: Mutex<Option<Plugin>>,
}

impl Installed {
    /// The compiled code (compiled on first use, then kept).
    pub fn plugin(&self) -> Result<Plugin> {
        let mut g = self.compiled.lock().map_err(|_| Error::Runtime("busy".into()))?;
        if let Some(p) = g.as_ref() {
            return Ok(p.clone());
        }
        let m = &self.package.manifest;
        let p = Plugin::compile(&m.name, self.package.wasm(), m.extra_memory_mb)?;
        *g = Some(p.clone());
        Ok(p)
    }
}

pub struct Registry {
    pub dir: PathBuf,
    key: Option<VerifyingKey>,
    pub plugins: Vec<Arc<Installed>>,
    /// Files that failed their checks: (file name, reason).
    pub problems: Vec<(String, String)>,
}

impl Registry {
    pub fn new(dir: PathBuf, key: Option<VerifyingKey>) -> Registry {
        Registry { dir, key, plugins: Vec::new(), problems: Vec::new() }
    }

    /// (Re)load every installed plugin, checking each signature.
    pub fn load(&mut self) {
        self.plugins.clear();
        self.problems.clear();
        let Ok(rd) = std::fs::read_dir(&self.dir) else { return };
        let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some(EXT)).collect();
        paths.sort();
        for p in paths {
            let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
            match self.check(&p) {
                Ok(pkg) => {
                    if self.plugins.iter().any(|i| i.package.manifest.id == pkg.manifest.id) {
                        continue;
                    }
                    self.plugins.push(Arc::new(Installed { package: pkg, path: p, compiled: Mutex::new(None) }));
                }
                Err(e) => self.problems.push((name, e.to_string())),
            }
        }
        self.plugins.sort_by(|a, b| a.package.manifest.name.to_lowercase().cmp(&b.package.manifest.name.to_lowercase()));
    }

    fn check(&self, path: &Path) -> Result<Package> {
        let key = self.key.as_ref().ok_or_else(|| Error::Signature("This copy of Lumen has no plugin key.".into()))?;
        let meta = std::fs::metadata(path)?;
        if meta.len() > crate::package::MAX_PACKAGE {
            return Err(Error::Invalid("too big".into()));
        }
        Package::from_bytes(&std::fs::read(path)?, Some(key))
    }

    /// Install (or update) from package bytes. The signature is checked before anything is written.
    pub fn install(&mut self, bytes: &[u8], app_version: &str) -> Result<String> {
        let key = self.key.as_ref().ok_or_else(|| Error::Signature("This copy of Lumen has no plugin key.".into()))?;
        let pkg = Package::from_bytes(bytes, Some(key))?;
        let m = &pkg.manifest;
        if !m.min_app.is_empty() && crate::version_cmp(app_version, &m.min_app) == std::cmp::Ordering::Less {
            return Err(Error::Invalid(format!("{} needs Lumen {} or newer. Update Lumen first (Help › Check for Updates).", m.name, m.min_app)));
        }
        // make sure it compiles here before replacing a working version
        Plugin::compile(&m.name, pkg.wasm(), m.extra_memory_mb)?;
        std::fs::create_dir_all(&self.dir)?;
        let dest = self.dir.join(format!("{}.{EXT}", m.id));
        let tmp = self.dir.join(format!(".{}.{EXT}.part", m.id));
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, &dest).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        let name = m.name.clone();
        self.load();
        Ok(name)
    }

    pub fn remove(&mut self, id: &str) -> Result<()> {
        if let Some(i) = self.plugins.iter().find(|i| i.package.manifest.id == id) {
            std::fs::remove_file(&i.path)?;
        }
        self.load();
        Ok(())
    }

    pub fn get(&self, id: &str) -> Option<&Arc<Installed>> {
        self.plugins.iter().find(|i| i.package.manifest.id == id)
    }

    pub fn versions(&self) -> HashMap<String, String> {
        self.plugins.iter().map(|i| (i.package.manifest.id.clone(), i.package.manifest.version.clone())).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::package::tests::{key, MANIFEST};

    const WAT: &str = r#"(module (memory (export "memory") 1)
        (func (export "lumen_abi_version") (result i32) (i32.const 1))
        (func (export "lumen_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "lumen_run") (param i32 i32 i32 i32 i32 i32 i32) (result i32) (i32.const 0)))"#;

    #[test]
    fn install_load_remove() {
        let dir = std::env::temp_dir().join(format!("lumen-reg-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let k = key();
        let mut reg = Registry::new(dir.clone(), Some(k.verifying_key()));
        let wasm = wat::parse_str(WAT).unwrap();
        let bytes = Package::build(MANIFEST, &wasm, None, None, &k).unwrap();
        assert_eq!(reg.install(&bytes, "1.0.0").unwrap(), "Demo");
        assert_eq!(reg.plugins.len(), 1);
        assert!(reg.get("demo").unwrap().plugin().is_ok());
        // a file someone dropped in the folder that isn't signed by us is ignored and reported
        let other = ed25519_dalek::SigningKey::from_bytes(&[3u8; 32]);
        let fake = Package::build(br#"{"id":"fake","name":"Fake","version":"1"}"#, &wasm, None, None, &other).unwrap();
        std::fs::write(dir.join("fake.lumenplugin"), fake).unwrap();
        reg.load();
        assert_eq!(reg.plugins.len(), 1);
        assert_eq!(reg.problems.len(), 1);
        // too-new plugins are refused
        let newer = Package::build(br#"{"id":"newer","name":"Newer","version":"1","min_app":"9.0.0"}"#, &wasm, None, None, &k).unwrap();
        assert!(reg.install(&newer, "1.0.0").is_err());
        reg.remove("demo").unwrap();
        assert!(reg.plugins.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
