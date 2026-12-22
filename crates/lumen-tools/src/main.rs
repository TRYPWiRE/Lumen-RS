//! lumen-tools: everything needed to publish Lumen and its plugins.
//!
//!   keygen                         make the signing key pair (once; keep keys/plugin_signing.key private)
//!   plugin <dir> <plugin.wasm>     sign a plugin into dist/plugins (with its preview) and update the catalogue
//!   catalogue                      rebuild + sign dist/plugins/catalogue.json from the packages there
//!   preview <plugin-id> <out.gif>  just make a plugin's preview animation
//!   release <installer.exe> <ver>  write + sign dist/app/latest.json so installed copies update
//!   verify <file.lumenplugin>      check a package's signature

mod preview;

use std::path::{Path, PathBuf};

use ed25519_dalek::SigningKey;
use lumen_plugin_sdk::Params;
use lumen_plugins::{catalogue::{Catalogue, Entry, REPO}, package, update::AppUpdate, Manifest, Package};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").canonicalize().expect("workspace folder")
}

fn fail(msg: impl std::fmt::Display) -> ! {
    eprintln!("error: {msg}");
    std::process::exit(1)
}

fn read(p: &Path) -> Vec<u8> {
    std::fs::read(p).unwrap_or_else(|e| fail(format!("can't read {}: {e}", p.display())))
}

fn write(p: &Path, data: &[u8]) {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).unwrap_or_else(|e| fail(e));
    }
    std::fs::write(p, data).unwrap_or_else(|e| fail(format!("can't write {}: {e}", p.display())));
}

fn signing_key() -> SigningKey {
    let p = root().join("keys/plugin_signing.key");
    let hex_str = std::fs::read_to_string(&p).unwrap_or_else(|_| fail("keys/plugin_signing.key is missing - run `lumen-tools keygen` first"));
    let bytes: [u8; 32] = hex::decode(hex_str.trim()).ok().and_then(|b| b.try_into().ok()).unwrap_or_else(|| fail("keys/plugin_signing.key is damaged"));
    let key = SigningKey::from_bytes(&bytes);
    let public = std::fs::read_to_string(root().join("keys/plugin_public.key")).unwrap_or_default();
    if public.trim() != hex::encode(key.verifying_key().to_bytes()) {
        fail("keys/plugin_public.key doesn't match the signing key - restore both files from your backup");
    }
    key
}

type NativeFn = fn(&str, &Params, &mut lumen_plugin_sdk::Image) -> Result<(), String>;

/// Wraps a plugin's Rust `run` so it can make previews without WebAssembly (`lumen-tools preview`).
pub fn native_runner(run: NativeFn) -> impl Fn(&str, &serde_json::Map<String, serde_json::Value>, &mut [u8], u32, u32) -> Result<(), String> {
    move |cmd, params, px, w, h| {
        let p = Params::parse(&serde_json::to_vec(params).unwrap());
        run(cmd, &p, &mut lumen_plugin_sdk::Image { width: w, height: h, pixels: px })
    }
}

/// Plugins whose code is also linked into lumen-tools, for quick previews without building wasm.
fn native(id: &str) -> Option<NativeFn> {
    match id {
        "basic-filters" => Some(basic_filters::run),
        "creative-filters" => Some(creative_filters::run),
        "adjustments" => Some(adjustments::run),
        "layer-effects" => Some(layer_effects::run),
        _ => None,
    }
}

fn demo_list(m: &Manifest) -> Vec<preview::Demo> {
    m.commands.iter().map(|c| {
        // defaults, overridden by the command's "demo" settings
        let mut p: serde_json::Map<_, _> = c.params.iter().map(|x| (x.id.clone(), x.default_value())).collect();
        if let Some(d) = &c.demo {
            p.extend(d.clone());
        }
        // Lumen's default colours stand in for the foreground / background
        for v in p.values_mut() {
            match v.as_str() {
                Some("fg") => *v = "#000000".into(),
                Some("bg") => *v = "#ffffff".into(),
                _ => {}
            }
        }
        p.insert("_fg".into(), "#000000".into());
        p.insert("_bg".into(), "#ffffff".into());
        let layer = c.new_layer.as_ref().map(|n| {
            let blend = match n.blend.strip_prefix("param:") {
                Some(pid) => n.blends.get(p.get(pid).and_then(|v| v.as_u64()).unwrap_or(0) as usize).cloned().unwrap_or_default(),
                None => n.blend.clone(),
            };
            (n.above, blend)
        });
        preview::Demo { id: c.id.clone(), name: c.name.clone(), params: p, layer }
    }).collect()
}

/// The preview made by running the plugin's real WebAssembly in Lumen's sandbox; a hand-made preview.gif in the
/// plugin folder wins if there is one.
fn make_preview(m: &Manifest, dir: Option<&Path>, wasm: Option<&[u8]>) -> Option<Vec<u8>> {
    if let Some(p) = dir.map(|d| d.join("preview.gif")).filter(|p| p.exists()) {
        return Some(read(&p));
    }
    let cmds = demo_list(m);
    let gif = match (wasm, native(&m.id)) {
        (Some(w), _) => {
            let plugin = lumen_plugins::runtime::Plugin::compile(&m.name, w, m.extra_memory_mb).unwrap_or_else(|e| fail(e));
            let run = move |cmd: &str, params: &serde_json::Map<String, serde_json::Value>, px: &mut [u8], w: u32, h: u32| {
                plugin.run(cmd, &serde_json::Value::Object(params.clone()), px, w, h, lumen_plugins::runtime::Progress::new())
                    .map_err(|e| e.to_string())
            };
            preview::make(&run, &cmds)
        }
        (None, Some(n)) => preview::make(&native_runner(n), &cmds),
        (None, None) => return None,
    };
    Some(gif.unwrap_or_else(|e| fail(format!("preview failed: {e}"))))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = |i: usize| args.get(i).map(String::as_str);
    match a(0) {
        Some("keygen") => keygen(args.iter().any(|x| x == "--force")),
        Some("plugin") => match (a(1), a(2)) {
            (Some(dir), Some(wasm)) => plugin(Path::new(dir), Path::new(wasm)),
            _ => fail("usage: lumen-tools plugin <plugin-folder> <plugin.wasm>"),
        },
        Some("catalogue") => catalogue(),
        Some("preview") => match (a(1), a(2)) {
            (Some(id), Some(out)) => {
                let dir = root().join("plugins").join(id);
                let m = Manifest::parse(&read(&dir.join("manifest.json"))).unwrap_or_else(|e| fail(e));
                let wasm = args.get(3).map(|p| read(Path::new(p)));
                let gif = make_preview(&m, Some(&dir), wasm.as_deref()).unwrap_or_else(|| fail("this plugin has no preview"));
                write(Path::new(out), &gif);
                println!("{out}: {} KB", gif.len() / 1024);
            }
            _ => fail("usage: lumen-tools preview <plugin-id> <out.gif> [plugin.wasm]"),
        },
        Some("release") => match (a(1), a(2)) {
            (Some(exe), Some(ver)) => {
                let notes = args.iter().position(|x| x == "--notes").and_then(|i| args.get(i + 1)).cloned().unwrap_or_default();
                release(Path::new(exe), ver, notes)
            }
            _ => fail("usage: lumen-tools release <LumenSetup.exe> <version> [--notes \"text\"]"),
        },
        Some("version") => println!("{}", env!("CARGO_PKG_VERSION")),
        Some("bridge") => match (a(1), a(2), a(3)) {
            (Some(manifest), Some(exe), Some(ver)) => bridge(Path::new(manifest), Path::new(exe), ver),
            _ => fail("usage: lumen-tools bridge <old Lumen repo>\\updates\\manifest.json <LumenSetup.exe> <version>"),
        },
        Some("verify") => match a(1) {
            Some(f) => {
                let key = signing_key().verifying_key();
                match Package::from_bytes(&read(Path::new(f)), Some(&key)) {
                    Ok(p) => println!("OK: {} {} ({} files, signature good)", p.manifest.name, p.manifest.version, p.files.len()),
                    Err(e) => fail(e),
                }
            }
            None => fail("usage: lumen-tools verify <file.lumenplugin>"),
        },
        _ => {
            println!("lumen-tools {}\n", env!("CARGO_PKG_VERSION"));
            println!("  keygen [--force]                     make the signing keys (once)");
            println!("  plugin <folder> <plugin.wasm>        sign a plugin and update the catalogue");
            println!("  catalogue                            rebuild the signed catalogue");
            println!("  preview <plugin-id> <out.gif> [wasm] make a plugin's preview animation");
            println!("  release <LumenSetup.exe> <version>   publish an app update [--notes \"...\"]");
            println!("  verify <file.lumenplugin>            check a package");
            println!("  version                              print Lumen's version");
            println!("  bridge <manifest.json> <exe> <ver>   point the old Python Lumen's updater at this release");
        }
    }
}

fn keygen(force: bool) {
    let dir = root().join("keys");
    let secret = dir.join("plugin_signing.key");
    if secret.exists() && !force {
        println!("Keys already exist in {} - keeping them.", dir.display());
        println!("(Making new keys would stop every installed copy of Lumen accepting your plugins and updates.)");
        return;
    }
    let key = SigningKey::generate(&mut rand::rngs::OsRng);
    write(&secret, hex::encode(key.to_bytes()).as_bytes());
    write(&dir.join("plugin_public.key"), hex::encode(key.verifying_key().to_bytes()).as_bytes());
    println!("Made {} (PRIVATE - never commit or share it; back it up somewhere safe)", secret.display());
    println!("and  {} (public - commit this one)", dir.join("plugin_public.key").display());
}

fn plugins_dir() -> PathBuf {
    root().join("dist/plugins")
}

fn plugin(dir: &Path, wasm_path: &Path) {
    let key = signing_key();
    let manifest_json = read(&dir.join("manifest.json"));
    let m = Manifest::parse(&manifest_json).unwrap_or_else(|e| fail(e));
    let wasm = read(wasm_path);
    // compile it now so a broken plugin never gets published
    lumen_plugins::runtime::Plugin::compile(&m.name, &wasm, m.extra_memory_mb).unwrap_or_else(|e| fail(format!("{} doesn't load: {e}", m.name)));
    let preview = make_preview(&m, Some(dir), Some(&wasm));
    let icon = Some(dir.join("icon.png")).filter(|p| p.exists()).map(|p| read(&p));
    let pkg = Package::build(&manifest_json, &wasm, preview.as_deref(), icon.as_deref(), &key).unwrap_or_else(|e| fail(e));
    let out = plugins_dir();
    std::fs::create_dir_all(&out).unwrap_or_else(|e| fail(e));
    // only the newest version of each plugin is kept
    for e in std::fs::read_dir(&out).into_iter().flatten().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with(&format!("{}-", m.id)) && n.ends_with(".lumenplugin") {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let file = out.join(format!("{}-{}.{}", m.id, m.version, package::EXT));
    write(&file, &pkg);
    if let Some(p) = &preview {
        write(&out.join("previews").join(format!("{}.gif", m.id)), p);
    }
    println!("Packed {} ({} KB, preview {} KB)", file.display(), pkg.len() / 1024, preview.as_ref().map_or(0, |p| p.len() / 1024));
    catalogue();
}

fn catalogue() {
    let key = signing_key();
    let out = plugins_dir();
    let base = format!("https://raw.githubusercontent.com/{REPO}/main/dist/plugins");
    let mut plugins: Vec<Entry> = Vec::new();
    let mut files: Vec<_> = std::fs::read_dir(&out).into_iter().flatten().flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(&format!(".{}", package::EXT))).collect();
    files.sort_by_key(|e| e.file_name());
    for e in files {
        let bytes = read(&e.path());
        let p = Package::from_bytes(&bytes, Some(&key.verifying_key()))
            .unwrap_or_else(|err| fail(format!("{}: {err}", e.path().display())));
        let m = &p.manifest;
        if let Some(old) = plugins.iter().position(|x| x.id == m.id) {
            if lumen_plugins::version_cmp(&plugins[old].version, &m.version).is_ge() {
                continue;
            }
            plugins.remove(old);
        }
        let name = e.file_name().to_string_lossy().to_string();
        let preview = out.join("previews").join(format!("{}.gif", m.id));
        let (preview_url, preview_sha256) = if preview.exists() {
            (format!("{base}/previews/{}.gif", m.id), package::sha256_hex(&read(&preview)))
        } else {
            (String::new(), String::new())
        };
        plugins.push(Entry {
            id: m.id.clone(),
            name: m.name.clone(),
            version: m.version.clone(),
            author: m.author.clone(),
            description: m.description.clone(),
            min_app: m.min_app.clone(),
            size: bytes.len() as u64,
            sha256: package::sha256_hex(&bytes),
            url: format!("{base}/{name}"),
            preview_url,
            preview_sha256,
            features: m.commands.iter().map(|c| c.name.trim_end_matches('…').to_string()).collect(),
            category: m.category.clone(),
            permissions: m.permissions.clone(),
        });
    }
    let published = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let cat = Catalogue { format: 1, published, plugins };
    let json = serde_json::to_vec_pretty(&cat).unwrap();
    write(&out.join("catalogue.json"), &json);
    write(&out.join("catalogue.json.sig"), package::sign_bytes(&json, &key).as_bytes());
    println!("Signed catalogue with {} plugin(s): {}", cat.plugins.len(), out.join("catalogue.json").display());
}

fn release(exe: &Path, version: &str, notes: String) {
    let key = signing_key();
    let bytes = read(exe);
    let name = exe.file_name().unwrap().to_string_lossy();
    let u = AppUpdate {
        version: version.to_string(),
        url: format!("https://github.com/{REPO}/releases/download/v{version}/{name}"),
        size: bytes.len() as u64,
        sha256: package::sha256_hex(&bytes),
        notes,
    };
    let json = serde_json::to_vec_pretty(&u).unwrap();
    let dir = root().join("dist/app");
    write(&dir.join("latest.json"), &json);
    write(&dir.join("latest.json.sig"), package::sign_bytes(&json, &key).as_bytes());
    println!("Signed dist/app/latest.json for Lumen {version}. Upload {name} to the v{version} GitHub release, then push.");
}

/// Moves people on the old Python Lumen to this one: their updater reads updates/manifest.json in the TRYPWiRE/Lumen
/// repo, so its "app" entry is pointed at the new installer (which installs over the old app, same install id).
fn bridge(manifest: &Path, exe: &Path, version: &str) {
    let mut m: serde_json::Value = serde_json::from_slice(&read(manifest)).unwrap_or_else(|e| fail(format!("{}: {e}", manifest.display())));
    let bytes = read(exe);
    let name = exe.file_name().unwrap().to_string_lossy();
    m["app"] = serde_json::json!({
        "version": version,
        "url": format!("https://github.com/{REPO}/releases/download/v{version}/{name}"),
        "sha256": package::sha256_hex(&bytes),
        "size": bytes.len(),
        "notes": format!("Lumen {version} is a complete rewrite: much faster, with plugins you choose in Plugins > Plugins..."),
    });
    write(manifest, (serde_json::to_string_pretty(&m).unwrap() + "\n").as_bytes());
    println!("Updated {} - push the old Lumen repo and every Python Lumen will offer {version}.", manifest.display());
}
