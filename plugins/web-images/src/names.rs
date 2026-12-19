//! Smart Names: good file names for images from the web, from every clue the page gives (alt text, captions,
//! table cells, wiki image names, file and folder names, the page title). Rules-based, instant and offline.
//! A port of the Python Lumen's namer, plus the "item name": the image's own name with the words every image
//! on the page shares removed ("Loaded 1 Calling Card MWIV" → "Loaded 1").

use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value};

use crate::url;

pub const MAX_WORDS: usize = 7;
pub const MAX_LEN: usize = 60;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    Spaced,
    Kebab,
    Snake,
    Title,
    Camel,
}

impl Style {
    pub const ALL: [Style; 5] = [Style::Spaced, Style::Kebab, Style::Snake, Style::Title, Style::Camel];

    pub fn id(self) -> &'static str {
        match self {
            Style::Spaced => "spaced",
            Style::Kebab => "kebab",
            Style::Snake => "snake",
            Style::Title => "title",
            Style::Camel => "camel",
        }
    }

    pub fn example(self) -> &'static str {
        match self {
            Style::Spaced => "Words With Spaces",
            Style::Kebab => "my-image-name",
            Style::Snake => "my_image_name",
            Style::Title => "My Image Name",
            Style::Camel => "myImageName",
        }
    }

    pub fn from_id(s: &str) -> Style {
        Style::ALL.iter().copied().find(|x| x.id() == s).unwrap_or(Style::Spaced)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
enum Source {
    Item,
    Cell,
    ImgName,
    Alt,
    Caption,
    Title,
    Aria,
    Link,
    File,
    Query,
    Folder,
    Page,
    Site,
}

impl Source {
    /// (why, weight): how much a clue from here says about this exact image.
    fn info(self) -> (&'static str, f32) {
        match self {
            Source::Item => ("item name", 1.08),
            Source::Cell => ("table", 0.97),
            Source::ImgName => ("image name", 0.96),
            Source::Alt => ("alt text", 1.00),
            Source::Caption => ("caption", 0.95),
            Source::Title => ("image title", 0.92),
            Source::Aria => ("label", 0.90),
            Source::Link => ("link text", 0.80),
            Source::File => ("file name", 0.86),
            Source::Query => ("address", 0.78),
            Source::Folder => ("folder in the address", 0.62),
            Source::Page => ("page title", 0.55),
            Source::Site => ("website", 0.30),
        }
    }

    fn from_address(self) -> bool {
        matches!(self, Source::File | Source::Folder | Source::Query | Source::Site)
    }
}

/// Words that describe how a site stores files, not what the picture shows.
const JUNK: &str = "img imgs image images pic pics picture pictures photo_ photos_ upload uploads uploaded wp content wpcontent \
static assets asset media cdn files file public resources resource res src source dist build content contents \
thumb thumbs thumbnail thumbnails small medium large xlarge xl lg md sm xs original orig full fullsize resized \
resize crop cropped scaled scale optimized optimised compressed min mini preview previews cache cached default \
version ver rev v1 v2 v3 v4 hd sd hq lq retina x2 x3 auto format fit quality q webp jpg jpeg png gif avif svg bmp \
tiff tif ico width height w h px dpr fm fl tr ar c_fill c_scale g_auto f_auto q_auto get api download dl index \
html htm php aspx jsp do id ids uid uuid key hash token sig signature expires amp utm ref rnd random nocache cb \
spacer pixel blank transparent placeholder dummy lazy lazyload loading noscript null undefined none true false \
www http https com net org co uk io app en us gb x y z final copy edit edited new old latest tmp temp test \
untitled unnamed screenshot scr dsc dscn dcim pxl mvimg products product catalog catalogue collections collection \
items item category categories posts post sites site gallery galleries album albums attachments attachment";

const STOP: &[&str] = &["a", "an", "and", "the", "of", "in", "on", "at", "to", "for", "from", "by", "with", "or", "is", "are",
                        "be", "as", "it", "its", "this", "that", "your", "our", "my"];
const TRIM: &[&str] = &["a", "an", "and", "the", "of", "in", "on", "at", "to", "for", "from", "by", "with", "or", "is", "are", "be", "as"];

fn junk() -> &'static HashSet<&'static str> {
    static J: std::sync::OnceLock<HashSet<&'static str>> = std::sync::OnceLock::new();
    J.get_or_init(|| JUNK.split_whitespace().collect())
}

// ------------------------------------------------------------------ cleaning
const IMAGE_EXTS: &[&str] = &["png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "bmp", "tif", "tiff", "ico", "heic"];

/// 'heroBanner_2024-FINAL%20v2.png' → ["hero", "Banner", "2024", "FINAL", "v2"]
pub fn split_words(text: &str) -> Vec<String> {
    let mut t = url::unquote(text);
    if let Some((stem, ext)) = t.rsplit_once('.') {
        if IMAGE_EXTS.contains(&ext.to_ascii_lowercase().as_str()) {
            t = stem.to_string();
        }
    }
    // camelCase and HTMLParser → spaces
    let chars: Vec<char> = t.chars().collect();
    let mut s = String::with_capacity(t.len() + 8);
    for (i, &c) in chars.iter().enumerate() {
        if i > 0 {
            let p = chars[i - 1];
            let next_lower = chars.get(i + 1).is_some_and(|n| n.is_lowercase());
            if (p.is_lowercase() && c.is_uppercase()) || (p.is_uppercase() && c.is_uppercase() && next_lower) {
                s.push(' ');
            }
        }
        s.push(c);
    }
    s.split(|c: char| c.is_whitespace() || "_-+.,;:!?()[]{}\"'/\\|=&#~*<>@%$^`".contains(c))
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

fn is_hexish(w: &str) -> bool {
    w.len() >= 6 && w.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_uuid(w: &str) -> bool {
    let h: String = w.chars().filter(|&c| c != '-').collect();
    h.len() == 32 && h.chars().all(|c| c.is_ascii_hexdigit())
}

/// 640x480, 300px, 1080p, w_400, @2x, q_80, c_fill, f_auto …
fn is_size(w: &str) -> bool {
    let w = w.to_ascii_lowercase();
    let digits = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
    if let Some((a, b)) = w.split_once('x') {
        if digits(a) && digits(b) {
            return true;
        }
    }
    for suf in ["px", "w", "h", "dpi"] {
        if let Some(n) = w.strip_suffix(suf) {
            if digits(n) {
                return true;
            }
        }
    }
    if let Some(n) = w.strip_suffix('p') {
        if digits(n) && (3..=4).contains(&n.len()) {
            return true;
        }
    }
    for pre in ["w_", "h_", "w", "h", "q_", "q"] {
        if let Some(n) = w.strip_prefix(pre) {
            if digits(n) {
                return true;
            }
        }
    }
    let x = w.strip_prefix('@').unwrap_or(&w);
    if let Some(n) = x.strip_suffix('x') {
        let mut it = n.splitn(2, '.');
        let a = it.next().unwrap_or("");
        let b = it.next();
        if a.len() == 1 && digits(a) && b.is_none_or(|b| b.len() == 1 && digits(b)) {
            return true;
        }
    }
    (w.starts_with("c_") || w.starts_with("f_")) && w.len() > 2
}

/// 202405 / 20240517 (a plain year is fine)
fn is_date(w: &str) -> bool {
    let ok_len = w.len() == 6 || w.len() == 8;
    if !ok_len || !w.chars().all(|c| c.is_ascii_digit()) {
        return false;
    }
    let y = &w[..2];
    let m: u32 = w[4..6].parse().unwrap_or(0);
    (y == "19" || y == "20") && (1..=12).contains(&m)
}

fn entropy(s: &str) -> f32 {
    let mut counts: HashMap<char, usize> = HashMap::new();
    for c in s.chars() {
        *counts.entry(c).or_default() += 1;
    }
    let n = s.chars().count() as f32;
    -counts.values().map(|&k| { let p = k as f32 / n; p * p.log2() }).sum::<f32>()
}

/// True for words a person wrote, false for IDs, hashes and random strings.
/// single_letters keeps one-letter words ("Loaded I", "Plan B") - right for written text, not addresses.
pub fn looks_like_word(w: &str, single_letters: bool) -> bool {
    let lw = w.to_lowercase();
    if !lw.is_empty() && lw.chars().all(|c| c.is_ascii_digit()) {
        return (1..=4).contains(&lw.len());
    }
    if lw.chars().count() < 2 && lw != "a" {
        return single_letters && w.chars().all(char::is_alphabetic);
    }
    if is_hexish(&lw) || is_uuid(&lw) || is_size(&lw) || is_date(&lw) {
        return false;
    }
    let ndig = lw.chars().filter(|c| c.is_ascii_digit()).count();
    let has_alpha = lw.chars().any(|c| c.is_ascii_alphabetic());
    if ndig > 0 && has_alpha {
        // 'ps5', 'mw3', '4k', 'gta6' are real; 'a8f3kd9' isn't
        let chars: Vec<char> = lw.chars().collect();
        let mut digit_letters_digit = false;
        for i in 0..chars.len() {
            if chars[i].is_ascii_digit() {
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_ascii_alphabetic() {
                    j += 1;
                }
                if j > i + 1 && j < chars.len() && chars[j].is_ascii_digit() {
                    digit_letters_digit = true;
                }
            }
        }
        return lw.len() <= 5 && ndig <= 2 && !digit_letters_digit;
    }
    let letters: Vec<char> = lw.chars().filter(|c| c.is_alphabetic()).collect();
    if letters.is_empty() {
        return false;
    }
    let vowels = letters.iter().filter(|c| "aeiouy".contains(**c)).count();
    if letters.len() >= 4 && (vowels == 0 || vowels as f32 / letters.len() as f32 > 0.8) {
        return false;
    }
    // 5+ consonants in a row
    let mut run = 0;
    for c in lw.chars() {
        if c.is_alphabetic() && !"aeiouy".contains(c) {
            run += 1;
            if run >= 5 {
                return false;
            }
        } else {
            run = 0;
        }
    }
    let n = lw.chars().count();
    if n > 18 || (n >= 10 && entropy(&lw) > 3.4) {
        return false;
    }
    true
}

/// The meaningful words of a clue, in order. numbers=false drops bare numbers (/2024/05/ folders);
/// junk=false keeps words like "New" or "Full" (junk in addresses, real in names).
pub fn clean_words(text: &str, numbers: bool, junk_filter: bool) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in split_words(text) {
        let lw = w.to_lowercase();
        let is_num = lw.chars().all(|c| c.is_ascii_digit());
        if (junk_filter && junk().contains(lw.as_str())) || !looks_like_word(&w, !junk_filter) || (!numbers && is_num) {
            continue;
        }
        if out.last().is_some_and(|l| l.to_lowercase() == lw) {
            continue;
        }
        out.push(w);
    }
    if out.len() > MAX_WORDS {
        out.truncate(MAX_WORDS);
        return trim(out);
    }
    out
}

/// No filler word left dangling at the end of a shortened name ('camo on the' → 'camo'); the start stays
/// ('In The End' is a real name).
fn trim(mut words: Vec<String>) -> Vec<String> {
    while words.len() > 1 && TRIM.contains(&words.last().unwrap().to_lowercase().as_str()) {
        words.pop();
    }
    words
}

/// 0..1: how much a set of words describes something.
fn quality(words: &[String]) -> f32 {
    let real: Vec<&String> = words.iter().filter(|w| !STOP.contains(&w.to_lowercase().as_str())).collect();
    if real.is_empty() || real.iter().all(|w| w.chars().all(|c| c.is_ascii_digit())) {
        return 0.0;
    }
    let avg = real.iter().map(|w| w.chars().count().min(9) as f32).sum::<f32>() / real.len() as f32;
    let mut q = 0.55 + 0.08 * real.len().min(4) as f32 + 0.02 * avg.min(8.0);
    if real.len() == 1 && real[0].chars().count() <= 3 {
        q -= 0.25;
    }
    q.clamp(0.0, 1.0)
}

// ------------------------------------------------------------------ styles
fn cap(w: &str) -> String {
    let mut c = w.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + &c.as_str().to_lowercase(),
        None => String::new(),
    }
}

pub fn styled(words: &[String], style: Style) -> String {
    if words.is_empty() {
        return String::new();
    }
    let name = match style {
        Style::Spaced => words.join(" "),
        Style::Snake => words.iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("_"),
        Style::Title => words.iter().map(|w| {
            if w.chars().all(|c| !c.is_lowercase()) && w.chars().count() <= 6 { w.clone() } else { cap(w) }
        }).collect::<Vec<_>>().join(" "),
        Style::Camel => words[0].to_lowercase() + &words[1..].iter().map(|w| cap(w)).collect::<String>(),
        Style::Kebab => words.iter().map(|w| w.to_lowercase()).collect::<Vec<_>>().join("-"),
    };
    let name = safe_filename(&name);
    let cut: String = name.chars().take(MAX_LEN).collect();
    cut.trim_matches(|c| " -_.".contains(c)).to_string()
}

pub fn safe_filename(name: &str) -> String {
    let n: String = name.chars().filter(|c| !"<>:\"/\\|?*".contains(*c) && (*c as u32) >= 32).collect();
    let n = n.trim_matches(|c| c == ' ' || c == '.').to_string();
    let up = n.to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&up.as_str())
        || ((up.starts_with("COM") || up.starts_with("LPT")) && up.len() == 4 && up.as_bytes()[3].is_ascii_digit());
    if reserved { format!("{n}-image") } else { n }
}

// ------------------------------------------------------------------ clues
pub fn site_name(page_url: &str) -> String {
    let host = url::parse(page_url).host.to_lowercase();
    if host.is_empty() || host == "localhost" || host.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ':') {
        return String::new();
    }
    let mut parts: Vec<&str> = host.split('.').filter(|p| !["www", "m", "cdn", "static", "img", "images", "media"].contains(p)).collect();
    let n = parts.len();
    if n >= 3 && ["co", "com", "org", "net", "ac", "gov"].contains(&parts[n - 2]) && parts[n - 1].len() == 2 {
        parts.truncate(n - 2);
    } else if n >= 2 {
        parts.truncate(n - 1);
    }
    parts.last().map(|s| s.to_string()).unwrap_or_default()
}

/// 'Black Ops 7 Camos | TKO Store' → ["Black Ops 7 Camos", "TKO Store"] (the site's part last).
pub fn page_title_parts(title: &str, page_url: &str) -> Vec<String> {
    let mut parts: Vec<String> = Vec::new();
    let mut cur = String::new();
    let words: Vec<&str> = title.split_whitespace().collect();
    for w in words {
        if w.chars().count() == 1 && "|-–—:•·»".contains(w) {
            if !cur.trim().is_empty() {
                parts.push(cur.trim().to_string());
            }
            cur.clear();
        } else {
            cur.push_str(w);
            cur.push(' ');
        }
    }
    if !cur.trim().is_empty() {
        parts.push(cur.trim().to_string());
    }
    if parts.len() > 1 {
        let site = site_name(page_url);
        if !site.is_empty() {
            parts.sort_by_key(|p| p.to_lowercase().replace(' ', "").contains(&site));
        }
    }
    parts
}

/// Wiki image addresses put sizes after the file name (…/Loaded_1.png/revision/latest/…, /thumb/…/120px-X.jpg).
pub fn wiki_file_path(path: Vec<String>) -> Vec<String> {
    let mut p = path;
    if let Some(i) = p.iter().position(|s| s == "revision") {
        p.truncate(i);
    }
    if p.len() >= 2 && p.iter().any(|s| s == "thumb") {
        let last = p.last().unwrap();
        if let Some((n, _)) = last.split_once("px-") {
            if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
                p.pop();
            }
        }
    }
    p
}

fn path_segments(u: &str) -> Vec<String> {
    wiki_file_path(url::unquote(url::parse(u).path).split('/').filter(|s| !s.is_empty()).map(str::to_string).collect())
}

fn hint_strings(h: &Map<String, Value>, key: &str) -> Vec<String> {
    match h.get(key) {
        Some(Value::String(s)) if !s.is_empty() => vec![s.clone()],
        Some(Value::Array(a)) => a.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).map(str::to_string).collect(),
        _ => vec![],
    }
}

fn clues(u: &str, h: &Map<String, Value>, page_title: &str, page_url: &str) -> Vec<(Source, String)> {
    let mut out = Vec::new();
    for key in ["imgname", "cell"] {
        for s in hint_strings(h, key) {
            out.insert(0, (if key == "cell" { Source::Cell } else { Source::ImgName }, s));
        }
    }
    for (key, src) in [("alt", Source::Alt), ("caption", Source::Caption), ("title", Source::Title), ("aria", Source::Aria), ("link", Source::Link)] {
        for s in hint_strings(h, key) {
            out.push((src, s));
        }
    }
    if !u.is_empty() && !u.starts_with("data:") {
        let path = path_segments(u);
        if let Some(f) = path.last() {
            out.push((Source::File, f.clone()));
        }
        let q = url::parse(u).query;
        for k in ["name", "title", "filename", "file", "alt", "caption", "q", "query", "s", "keyword"] {
            for v in url::query_values(q, k) {
                out.push((Source::Query, v.rsplit('/').next().unwrap_or(&v).to_string()));
            }
        }
        if path.len() > 1 {
            for seg in path[..path.len() - 1].iter().rev() {
                // wikis' hash folders (/images/1/1a/)
                if !(seg.len() <= 2 && seg.chars().all(|c| c.is_ascii_hexdigit())) {
                    out.push((Source::Folder, seg.clone()));
                }
            }
        }
    }
    let pu = if page_url.is_empty() { u } else { page_url };
    for p in page_title_parts(page_title, pu).into_iter().take(2) {
        out.push((Source::Page, p));
    }
    let site = site_name(pu);
    if !site.is_empty() {
        out.push((Source::Site, site));
    }
    out
}

/// The words of an image's own name (wiki image name, else file name).
pub fn name_words(u: &str, h: &Map<String, Value>) -> Vec<String> {
    let v = hint_strings(h, "imgname").into_iter().next().or_else(|| {
        if u.is_empty() || u.starts_with("data:") { None } else { path_segments(u).last().cloned() }
    });
    clean_words(&v.unwrap_or_default(), true, false)
}

/// Words most images on a page have in their names ("calling", "card", "mwiv"), lower case.
/// Needs at least 3 named images; a word counts when over half of them have it.
pub fn shared_words(lists: &[Vec<String>]) -> HashSet<String> {
    let named: Vec<HashSet<String>> = lists.iter().filter(|w| !w.is_empty())
        .map(|w| w.iter().map(|x| x.to_lowercase()).collect()).collect();
    if named.len() < 3 {
        return HashSet::new();
    }
    let mut counts: HashMap<&String, usize> = HashMap::new();
    for set in &named {
        for w in set {
            *counts.entry(w).or_default() += 1;
        }
    }
    counts.into_iter().filter(|(w, n)| *n * 2 > named.len() && !w.chars().all(|c| c.is_ascii_digit()))
        .map(|(w, _)| w.clone()).collect()
}

fn strip_shared(mut words: Vec<String>, shared: &HashSet<String>) -> Vec<String> {
    while words.last().is_some_and(|w| shared.contains(&w.to_lowercase())) {
        words.pop();
    }
    while words.first().is_some_and(|w| shared.contains(&w.to_lowercase())) {
        words.remove(0);
    }
    words
}

/// Ranked name suggestions: [(name, why)], never empty.
#[allow(clippy::too_many_arguments)]
pub fn suggest(u: &str, h: &Map<String, Value>, page_title: &str, page_url: &str, style: Style, index: usize, limit: usize,
               shared: &HashSet<String>) -> Vec<(String, String)> {
    let mut scored: HashMap<String, (f32, String, &'static str)> = HashMap::new();
    let mut add = |words: &[String], src: Source, bonus: f32| {
        let name = styled(words, style);
        if name.is_empty() {
            return;
        }
        let (why, weight) = src.info();
        let mut score = weight * quality(words) * bonus;
        if score <= 0.0 {
            return;
        }
        if src == Source::Item {
            score += 10.0; // the image's own name minus what every image shares: always first
        }
        let key = name.to_lowercase();
        if scored.get(&key).is_none_or(|(s, _, _)| *s < score) {
            scored.insert(key, (score, name, why));
        }
    };
    let mut by_source: HashMap<Source, Vec<String>> = HashMap::new();
    for (src, text) in clues(u, h, page_title, page_url) {
        let words = clean_words(&text, src != Source::Folder, src.from_address());
        if words.is_empty() {
            continue;
        }
        if !shared.is_empty() && matches!(src, Source::ImgName | Source::File | Source::Alt | Source::Title | Source::Caption | Source::Link) {
            let item = strip_shared(clean_words(&text, true, false), shared);
            if !item.is_empty() && item != words && quality(&item) > 0.0 {
                add(&item, Source::Item, 1.0);
            }
        }
        by_source.entry(src).or_insert_with(|| words.clone());
        add(&words, src, 1.0);
        if words.len() > 4 {
            let short = trim(words[..4].to_vec());
            if short.len() >= 2 {
                add(&short, src, 0.9);
            }
        }
    }
    let site = by_source.get(&Source::Site).cloned().unwrap_or_default();
    let page = by_source.get(&Source::Page).cloned().unwrap_or_default();
    for src in [Source::File, Source::Folder, Source::Query] {
        if let Some(w) = by_source.get(&src) {
            if w.len() == 1 && !w[0].chars().all(|c| c.is_ascii_digit()) {
                if !page.is_empty() {
                    let mut v: Vec<String> = page.iter().take(3).cloned().collect();
                    v.extend(w.iter().cloned());
                    v.truncate(MAX_WORDS);
                    add(&v, src, 0.9);
                }
                if !site.is_empty() && site[0].to_lowercase() != w[0].to_lowercase() {
                    let mut v = site.clone();
                    v.extend(w.iter().cloned());
                    add(&v, src, 0.88);
                }
            }
        }
    }
    if !page.is_empty() && !site.is_empty() && !page.iter().any(|x| x.to_lowercase() == site[0].to_lowercase()) {
        let mut v = site.clone();
        v.extend(page.iter().take(3).cloned());
        add(&v, Source::Page, 0.92);
    }
    let mut ranked: Vec<(f32, String, &str)> = scored.into_values().collect();
    ranked.sort_by(|a, b| b.0.total_cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    let mut out: Vec<(String, String)> = ranked.into_iter().map(|(_, n, w)| (n, w.to_string())).collect();
    if out.is_empty() && !u.is_empty() && !u.starts_with("data:") {
        // nothing meaningful: the plain file name ('a.png' → 'a') still beats a number, unless it's an ID
        let stem = url::unquote(url::parse(u).path.rsplit('/').next().unwrap_or(""));
        let raw: Vec<String> = split_words(&stem).into_iter()
            .filter(|w| !(is_hexish(w) || is_uuid(w) || (w.chars().all(|c| c.is_ascii_digit()) && w.len() > 4))).collect();
        if !raw.is_empty() && raw.concat().len() <= 40 {
            out.push((styled(&raw, style), "file name".into()));
        }
    }
    let mut fb: Vec<String> = if site.is_empty() { vec!["web".into()] } else { site.clone() };
    fb.push("image".into());
    fb.push((index + 1).to_string());
    let fallback = styled(&fb, style);
    if !out.iter().any(|(n, _)| n.to_lowercase() == fallback.to_lowercase()) {
        out.push((fallback, "numbered".into()));
    }
    out.truncate(limit.max(1));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(u: &str) -> Vec<String> {
        suggest(u, &Map::new(), "", "", Style::Spaced, 0, 6, &HashSet::new()).into_iter().map(|(n, _)| n).collect()
    }

    #[test]
    fn words() {
        assert_eq!(split_words("heroBanner_2024-FINAL%20v2.png"), ["hero", "Banner", "2024", "FINAL", "v2"]);
        assert_eq!(split_words("InTheEnd"), ["In", "The", "End"]);
        assert_eq!(split_words("HTMLParser"), ["HTML", "Parser"]);
        assert!(looks_like_word("ps5", false) && looks_like_word("2025", false) && looks_like_word("MWIII", false));
        assert!(!looks_like_word("a8f3kd9", false) && !looks_like_word("640x480", false) && !looks_like_word("3f9a7c2e", false));
        assert!(!looks_like_word("I", false) && looks_like_word("I", true));
        assert!(!looks_like_word("20240517", false) && !looks_like_word("@2x", false) && !looks_like_word("w_400", false));
    }

    #[test]
    fn spaced_names_from_files() {
        assert_eq!(names("https://x.com/a/Loaded_1.png")[0], "Loaded 1");
        assert_eq!(names("https://x.com/a/InTheEnd.png")[0], "In The End");
        assert_eq!(names("https://x.com/a/a.png")[0], "a");
        assert!(!names("https://example.com/images/IMG_4532.jpg").iter().any(|n| n.contains("4532")));
        assert_eq!(styled(&["My".into(), "Image".into(), "CON".into()], Style::Kebab), "my-image-con");
        assert_eq!(safe_filename("CON"), "CON-image");
        assert_eq!(styled(&["Loaded".into(), "1".into()], Style::Camel), "loaded1");
    }

    #[test]
    fn page_titles_and_sites() {
        assert_eq!(page_title_parts("Black Ops 7 Camos Guide | TKO Store", "https://tko1.xyz/x"),
                   ["Black Ops 7 Camos Guide", "TKO Store"]);
        assert_eq!(site_name("https://www.bbc.co.uk/news"), "bbc");
        assert_eq!(site_name("http://127.0.0.1:8000/"), "");
    }
}
