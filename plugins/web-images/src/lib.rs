//! Web Images: the logic behind Lumen's Web Images window.
//!
//! Lumen provides the browser (a real Edge/Chrome window) and the gallery; this plugin decides what to collect
//! from a page and what to call each image, so both can improve with plugin updates. It answers questions
//! (JSON in, JSON out):
//!
//! - `scripts`  → `{"collect": js, "scroll": js}`: run in the page to find images (with naming clues) and to
//!   load lazy images.
//! - `prepare`  → takes `{"items": [{"u", "h"}], "page", "url"}` from the collect script; merges thumbnails
//!   with their full-size files and works out the words every image shares. Gives `{"items": [...], "shared": [...]}`.
//! - `names`    → name suggestions for a list of images, best first.

pub mod names;
pub mod url;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

pub const COLLECT_JS: &str = include_str!("collect.js");
pub const SCROLL_JS: &str = include_str!("scroll.js");

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Item {
    /// The address to show (full size when known).
    pub u: String,
    /// Naming clues: alt, title, caption, aria, link, imgname, cell (string or list of strings).
    #[serde(default)]
    pub h: Map<String, Value>,
    /// Other addresses of the same picture (e.g. the page's thumbnail), tried if the first fails.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub alts: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct PrepareIn {
    #[serde(default)]
    items: Vec<Item>,
}

#[derive(Debug, Deserialize)]
struct NamesIn {
    #[serde(default)]
    items: Vec<Item>,
    #[serde(default)]
    page: String,
    #[serde(default)]
    url: String,
    #[serde(default)]
    style: String,
    #[serde(default)]
    shared: Vec<String>,
    #[serde(default = "six")]
    limit: usize,
}

fn six() -> usize {
    6
}

/// Merge thumbnails into their full-size files (one entry per picture), keeping every clue.
pub fn prepare(items: Vec<Item>) -> (Vec<Item>, Vec<String>) {
    let mut out: Vec<Item> = Vec::new();
    let mut index = std::collections::HashMap::new();
    for it in items {
        if it.u.is_empty() {
            continue;
        }
        let full = url::full_size(&it.u);
        let i = *index.entry(full.clone()).or_insert_with(|| {
            out.push(Item { u: full.clone(), h: Map::new(), alts: Vec::new() });
            out.len() - 1
        });
        let e = &mut out[i];
        if it.u != full && !e.alts.contains(&it.u) {
            e.alts.push(it.u.clone());
        }
        for a in it.alts {
            if a != full && !e.alts.contains(&a) {
                e.alts.push(a);
            }
        }
        for (k, v) in it.h {
            e.h.entry(k).or_insert(v);
        }
    }
    let words: Vec<Vec<String>> = out.iter().map(|i| names::name_words(&i.u, &i.h)).collect();
    let mut shared: Vec<String> = names::shared_words(&words).into_iter().collect();
    shared.sort();
    (out, shared)
}

pub fn call(cmd: &str, input: &[u8]) -> Result<Vec<u8>, String> {
    let out = match cmd {
        "scripts" => serde_json::json!({"collect": COLLECT_JS, "scroll": SCROLL_JS, "version": 1}),
        "prepare" => {
            let inp: PrepareIn = serde_json::from_slice(input).map_err(|e| format!("bad input: {e}"))?;
            let (items, shared) = prepare(inp.items);
            serde_json::json!({"items": items, "shared": shared})
        }
        "names" => {
            let inp: NamesIn = serde_json::from_slice(input).map_err(|e| format!("bad input: {e}"))?;
            let style = names::Style::from_id(&inp.style);
            let shared: std::collections::HashSet<String> = inp.shared.iter().map(|s| s.to_lowercase()).collect();
            let all: Vec<Vec<(String, String)>> = inp.items.iter().enumerate()
                .map(|(i, it)| names::suggest(&it.u, &it.h, &inp.page, &inp.url, style, i, inp.limit.clamp(1, 12), &shared))
                .collect();
            serde_json::json!({"names": all})
        }
        "styles" => serde_json::json!({"styles": names::Style::ALL.iter().map(|s| [s.id(), s.example()]).collect::<Vec<_>>()}),
        other => return Err(format!("Web Images doesn't know “{other}”.")),
    };
    serde_json::to_vec(&out).map_err(|e| e.to_string())
}

lumen_plugin_sdk::export_plugin!(call = call);

#[cfg(test)]
mod tests {
    use super::*;

    fn wiki(f: &str, thumb: bool) -> String {
        let base = format!("https://static.wikia.nocookie.net/callofduty/images/1/1a/{f}/revision/latest");
        if thumb { format!("{base}/scale-to-width-down/120?cb=2025") } else { format!("{base}?cb=2025") }
    }

    #[test]
    fn fandom_page_end_to_end() {
        let files = ["Loaded_1_Calling_Card_MWIV.png", "InTheEnd_Calling_Card_MWIV.png", "Full_Auto_Calling_Card_MWIV.png", "New_Order_Calling_Card_MWIV.png"];
        let mut items = Vec::new();
        for (k, f) in files.iter().enumerate() {
            let mut h = Map::new();
            h.insert("imgname".into(), f.replace('_', " ").into());
            if k == 0 {
                h.insert("cell".into(), serde_json::json!(["Loaded I", "Get 50 kills"]));
            }
            items.push(Item { u: wiki(f, true), h: h.clone(), alts: vec![] });
            items.push(Item { u: wiki(f, false), h, alts: vec![] });
        }
        let input = serde_json::json!({"items": items});
        let out: Value = serde_json::from_slice(&call("prepare", &serde_json::to_vec(&input).unwrap()).unwrap()).unwrap();
        let items: Vec<Item> = serde_json::from_value(out["items"].clone()).unwrap();
        assert_eq!(items.len(), 4, "thumbnail + full size = one picture");
        assert_eq!(items[0].u, wiki(files[0], false));
        assert_eq!(items[0].alts, vec![wiki(files[0], true)]);
        let shared = out["shared"].clone();
        assert_eq!(shared, serde_json::json!(["calling", "card", "mwiv"]));
        let q = serde_json::json!({"items": items, "page": "Calling Cards | Call of Duty Wiki | Fandom",
                                   "url": "https://callofduty.fandom.com/wiki/Calling_Cards", "style": "spaced", "shared": shared});
        let out: Value = serde_json::from_slice(&call("names", &serde_json::to_vec(&q).unwrap()).unwrap()).unwrap();
        let first: Vec<String> = out["names"].as_array().unwrap().iter().map(|n| n[0][0].as_str().unwrap().to_string()).collect();
        assert_eq!(first, ["Loaded 1", "In The End", "Full Auto", "New Order"]);
        let choices: Vec<String> = out["names"][0].as_array().unwrap().iter().map(|n| n[0].as_str().unwrap().to_string()).collect();
        assert!(choices.contains(&"Loaded I".to_string()), "{choices:?}");
        assert!(choices.contains(&"Loaded 1 Calling Card MWIV".to_string()), "{choices:?}");
    }

    #[test]
    fn scripts_and_errors() {
        let s: Value = serde_json::from_slice(&call("scripts", b"").unwrap()).unwrap();
        assert!(s["collect"].as_str().unwrap().contains("querySelectorAll('img')"));
        assert!(call("nope", b"{}").is_err());
        assert!(call("names", b"garbage").is_err());
    }
}
