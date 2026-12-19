// Bakes the public half of the plugin signing key into Lumen. Only plugins signed with the matching private
// key (which never leaves the developer's PC) will install or run.
fn main() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../keys/plugin_public.key");
    println!("cargo:rerun-if-changed={}", root.display());
    let key = std::fs::read_to_string(&root).unwrap_or_default();
    let key = key.trim();
    let ok = key.len() == 64 && key.chars().all(|c| c.is_ascii_hexdigit());
    println!("cargo:rerun-if-env-changed=LUMEN_MAKING_KEYS");
    // while build.bat is making the keys the file can't exist yet, so don't alarm anyone
    if !ok && std::env::var_os("LUMEN_MAKING_KEYS").is_none() {
        println!("cargo:warning=keys/plugin_public.key is missing: this build will refuse every plugin. \
                  Run `cargo run -p lumen-tools -- keygen` once (build.bat does it for you).");
    }
    println!("cargo:rustc-env=LUMEN_PLUGIN_PUBLIC_KEY={}", if ok { key } else { "" });
}
