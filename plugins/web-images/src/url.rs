//! Just enough URL handling for naming images (no external crates, so the plugin stays small).

pub struct Parts<'a> {
    pub host: &'a str,
    pub path: &'a str,
    pub query: &'a str,
}

/// scheme://host[:port]/path?query#fragment → its parts (data: and relative URLs give an empty host).
pub fn parse(url: &str) -> Parts<'_> {
    let url = url.split('#').next().unwrap_or("");
    let (rest, query) = match url.find('?') {
        Some(i) => (&url[..i], &url[i + 1..]),
        None => (url, ""),
    };
    let (host, path) = match rest.find("://") {
        Some(i) => {
            let after = &rest[i + 3..];
            match after.find('/') {
                Some(j) => (&after[..j], &after[j..]),
                None => (after, ""),
            }
        }
        None => ("", rest),
    };
    // user:pass@host:port → host
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = if host.starts_with('[') { host } else { host.split(':').next().unwrap_or(host) };
    Parts { host, path, query }
}

/// %20 → space (twice, for addresses encoded twice); bad escapes are left as they are.
pub fn unquote(s: &str) -> String {
    fn once(s: &str) -> String {
        let b = s.as_bytes();
        let mut out = Vec::with_capacity(b.len());
        let mut i = 0;
        while i < b.len() {
            if b[i] == b'%' && i + 2 < b.len() {
                let hex = |c: u8| (c as char).to_digit(16);
                if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
            }
            out.push(b[i]);
            i += 1;
        }
        String::from_utf8_lossy(&out).into_owned()
    }
    once(&once(s))
}

/// The value(s) of `key` in a query string, decoded (+ means space).
pub fn query_values(query: &str, key: &str) -> Vec<String> {
    query.split('&').filter_map(|kv| {
        let (k, v) = kv.split_once('=')?;
        (k == key).then(|| unquote(&v.replace('+', " ")))
    }).filter(|v| !v.is_empty()).collect()
}

/// The size parts that wikis add after `/revision/latest` (Fandom's "vignette" image server).
const VIGNETTE: &[&str] = &[
    "scale-to-width-down", "scale-to-width", "scale-to-height-down", "smart", "thumbnail", "thumbnail-down",
    "top-crop", "top-crop-down", "zoom-crop", "zoom-crop-down", "fixed-aspect-ratio", "fixed-aspect-ratio-down",
    "window-crop", "window-crop-fixed",
];

/// The full-size address of a wiki thumbnail (Fandom, Wikipedia/MediaWiki); any other address unchanged.
///   …/Loaded_1.png/revision/latest/scale-to-width-down/120?cb=1 → …/Loaded_1.png/revision/latest?cb=1
///   …/commons/thumb/a/ab/Cat.jpg/120px-Cat.jpg → …/commons/a/ab/Cat.jpg
pub fn full_size(url: &str) -> String {
    if url.starts_with("data:") || !url.contains("://") {
        return url.to_string();
    }
    let (before_q, q) = match url.find(['?', '#']) {
        Some(i) => (&url[..i], &url[i..]),
        None => (url, ""),
    };
    if let Some(i) = before_q.find("/revision/latest/") {
        let after = &before_q[i + "/revision/latest/".len()..];
        let first = after.split('/').next().unwrap_or("");
        if VIGNETTE.contains(&first) {
            return format!("{}/revision/latest{q}", &before_q[..i]);
        }
    }
    // MediaWiki: /thumb/<hash dirs>/<file>/<N>px-<file>
    if let Some(t) = before_q.find("/thumb/") {
        let last_slash = before_q.rfind('/').unwrap_or(0);
        let last = &before_q[last_slash + 1..];
        let px = last.split_once("px-").filter(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()));
        let host = parse(url).host;
        if px.is_some() && last_slash > t + 7 && (host.contains("wiki") || before_q.contains("/commons/") || before_q.contains("/images/")) {
            return format!("{}/{}{q}", &before_q[..t], &before_q[t + 7..last_slash]);
        }
    }
    url.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parts_and_decoding() {
        let p = parse("https://user@static.example.co.uk:8080/a/b%20c.png?name=Hero+Shot&x=1#frag");
        assert_eq!((p.host, p.path, p.query), ("static.example.co.uk", "/a/b%20c.png", "name=Hero+Shot&x=1"));
        assert_eq!(query_values(p.query, "name"), ["Hero Shot"]);
        assert_eq!(unquote("In%2520The%20End%zz"), "In The End%zz");
        assert_eq!(parse("data:image/png;base64,xx").host, "");
    }

    #[test]
    fn full_sizes() {
        assert_eq!(full_size("https://static.wikia.nocookie.net/cod/images/1/1a/X.png/revision/latest/scale-to-width-down/120?cb=1"),
                   "https://static.wikia.nocookie.net/cod/images/1/1a/X.png/revision/latest?cb=1");
        assert_eq!(full_size("https://static.wikia.nocookie.net/cod/images/1/1a/X.png/revision/latest/smart/width/40/height/30"),
                   "https://static.wikia.nocookie.net/cod/images/1/1a/X.png/revision/latest");
        assert_eq!(full_size("https://upload.wikimedia.org/wikipedia/commons/thumb/a/ab/Cat.jpg/120px-Cat.jpg"),
                   "https://upload.wikimedia.org/wikipedia/commons/a/ab/Cat.jpg");
        for same in ["https://example.com/thumb/x/120px-y.png", "https://example.com/a.png", "data:image/png;base64,AA"] {
            assert_eq!(full_size(same), same);
        }
    }
}
