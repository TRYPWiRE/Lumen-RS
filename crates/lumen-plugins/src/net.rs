//! HTTPS downloads with size limits, progress and cancel. Only a short list of hosts is ever contacted.

use std::io::Read;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::{Error, Result};

/// Where Lumen downloads from: GitHub (the catalogue, plugins, updates) and Hugging Face (AI models).
pub const ALLOWED_HOSTS: &[&str] = &[
    "raw.githubusercontent.com",
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "huggingface.co",
];

pub fn host_allowed(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("https://") else { return false };
    let host = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host.rsplit_once('@').map_or(host, |(_, h)| h); // no user@host tricks
    !host.contains(':') && ALLOWED_HOSTS.contains(&host.to_ascii_lowercase().as_str())
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .redirects(5)
        .https_only(true)
        .user_agent(concat!("Lumen/", env!("CARGO_PKG_VERSION")))
        .build()
}

/// Download `url` (at most `max` bytes). `progress(done, total)`; total is 0 when unknown.
pub fn get(url: &str, max: u64, cancel: &AtomicBool, progress: &mut dyn FnMut(u64, u64)) -> Result<Vec<u8>> {
    if !host_allowed(url) {
        return Err(Error::Network(format!("Lumen doesn't download from that address ({url}).")));
    }
    let resp = agent().get(url).call().map_err(|e| match e {
        ureq::Error::Status(404, _) => Error::Network("That file isn't on the server (404).".into()),
        ureq::Error::Status(code, _) => Error::Network(format!("The server answered {code}.")),
        ureq::Error::Transport(t) => Error::Network(format!("Couldn't connect - check your internet connection. ({t})")),
    })?;
    let total: u64 = resp.header("Content-Length").and_then(|v| v.parse().ok()).unwrap_or(0);
    if total > max {
        return Err(Error::Network("The download is bigger than expected.".into()));
    }
    let mut reader = resp.into_reader().take(max + 1);
    let mut out = Vec::with_capacity(total.min(max) as usize);
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Err(Error::Cancelled);
        }
        let n = reader.read(&mut buf).map_err(|e| Error::Network(format!("The download stopped: {e}")))?;
        if n == 0 {
            break;
        }
        out.extend_from_slice(&buf[..n]);
        if out.len() as u64 > max {
            return Err(Error::Network("The download is bigger than expected.".into()));
        }
        progress(out.len() as u64, total);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_https_to_known_hosts() {
        assert!(host_allowed("https://raw.githubusercontent.com/TRYPWiRE/x"));
        assert!(host_allowed("https://GitHub.com/a/b/releases/download/v1/x.exe"));
        assert!(!host_allowed("http://raw.githubusercontent.com/x"));
        assert!(!host_allowed("https://evil.com/raw.githubusercontent.com"));
        assert!(!host_allowed("https://raw.githubusercontent.com.evil.com/x"));
        assert!(!host_allowed("https://github.com@evil.com/x"));
        assert!(!host_allowed("https://github.com:8443/x"));
        assert!(!host_allowed("file:///C:/Windows"));
    }
}
