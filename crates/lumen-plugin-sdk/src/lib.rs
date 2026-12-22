//! Lumen plugin SDK.
//!
//! A plugin is a Rust crate built for `wasm32-unknown-unknown`. It gets one picture (straight RGBA8) and the
//! values the user picked in its dialog, changes the pixels in place, and returns. It can't open files, use the
//! network or see anything else on the computer: Lumen only gives it the four functions in [`host`].
//!
//! ```ignore
//! fn run(command: &str, params: &lumen_plugin_sdk::Params, img: &mut lumen_plugin_sdk::Image) -> Result<(), String> {
//!     match command {
//!         "invert" => { for p in img.pixels.chunks_exact_mut(4) { p[0] = 255 - p[0]; } Ok(()) }
//!         _ => Err(format!("unknown command {command}")),
//!     }
//! }
//! lumen_plugin_sdk::export_plugin!(run);
//! ```

pub const ABI_VERSION: i32 = 1;

/// The picture a plugin works on: straight (not premultiplied) RGBA, 4 bytes a pixel, row by row.
pub struct Image<'a> {
    pub width: u32,
    pub height: u32,
    pub pixels: &'a mut [u8],
}

impl Image<'_> {
    #[inline]
    pub fn index(&self, x: u32, y: u32) -> usize {
        ((y * self.width + x) * 4) as usize
    }
}

/// The values from the plugin's dialog, by parameter id.
pub struct Params(serde_json::Map<String, serde_json::Value>);

impl Params {
    pub fn parse(json: &[u8]) -> Params {
        match serde_json::from_slice::<serde_json::Value>(json) {
            Ok(serde_json::Value::Object(m)) => Params(m),
            _ => Params(serde_json::Map::new()),
        }
    }
    pub fn empty() -> Params {
        Params(serde_json::Map::new())
    }
    pub fn with(mut self, key: &str, v: impl Into<serde_json::Value>) -> Params {
        self.0.insert(key.to_string(), v.into());
        self
    }
    pub fn f32(&self, key: &str, default: f32) -> f32 {
        self.0.get(key).and_then(|v| v.as_f64()).map(|v| v as f32).filter(|v| v.is_finite()).unwrap_or(default)
    }
    pub fn int(&self, key: &str, default: i64) -> i64 {
        self.0.get(key).and_then(|v| v.as_f64()).map(|v| v.round() as i64).unwrap_or(default)
    }
    pub fn bool(&self, key: &str, default: bool) -> bool {
        self.0.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
    }
    /// The raw JSON value of a parameter (for structured values such as curves).
    pub fn raw(&self, key: &str) -> Option<&serde_json::Value> {
        self.0.get(key)
    }
    /// Index of the chosen option of a "choice" parameter.
    pub fn choice(&self, key: &str, default: usize) -> usize {
        self.0.get(key).and_then(|v| v.as_u64()).map(|v| v as usize).unwrap_or(default)
    }
    /// A colour parameter, "#rrggbb" or [r, g, b, a].
    pub fn color(&self, key: &str, default: [u8; 4]) -> [u8; 4] {
        match self.0.get(key) {
            Some(serde_json::Value::String(s)) => {
                let s = s.trim_start_matches('#');
                if s.len() >= 6 {
                    let v = |i: usize| u8::from_str_radix(&s[i..i + 2], 16).ok();
                    if let (Some(r), Some(g), Some(b)) = (v(0), v(2), v(4)) {
                        return [r, g, b, 255];
                    }
                }
                default
            }
            Some(serde_json::Value::Array(a)) if a.len() >= 3 => {
                let c = |i: usize| a.get(i).and_then(|v| v.as_u64()).unwrap_or(255).min(255) as u8;
                [c(0), c(1), c(2), if a.len() > 3 { c(3) } else { 255 }]
            }
            _ => default,
        }
    }
}

/// What the plugin can ask of Lumen.
pub mod host {
    #[cfg(target_arch = "wasm32")]
    #[link(wasm_import_module = "lumen")]
    extern "C" {
        #[link_name = "progress"]
        fn host_progress(done: f32);
        #[link_name = "cancelled"]
        fn host_cancelled() -> i32;
        #[link_name = "error"]
        fn host_error(ptr: *const u8, len: usize);
        #[link_name = "log"]
        fn host_log(ptr: *const u8, len: usize);
        #[link_name = "reply"]
        fn host_reply(ptr: *const u8, len: usize);
    }

    /// Hand back the answer to a `call` (done for you by `export_plugin!(call = …)`).
    pub fn reply(data: &[u8]) {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            host_reply(data.as_ptr(), data.len())
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = data;
    }

    /// Report how far along the work is, 0.0..=1.0 (shown as a progress bar).
    pub fn progress(done: f32) {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            host_progress(done)
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = done;
    }

    /// True once the user pressed Cancel. Long loops should check it now and then and stop.
    pub fn cancelled() -> bool {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            host_cancelled() != 0
        }
        #[cfg(not(target_arch = "wasm32"))]
        false
    }

    pub fn error(msg: &str) {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            host_error(msg.as_ptr(), msg.len())
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = msg;
    }

    /// A message for the log (developers only).
    pub fn log(msg: &str) {
        #[cfg(target_arch = "wasm32")]
        unsafe {
            host_log(msg.as_ptr(), msg.len())
        }
        #[cfg(not(target_arch = "wasm32"))]
        let _ = msg;
    }
}

/// Generates the functions Lumen calls.
///
/// - `export_plugin!(run)` or `export_plugin!(run = run)`: picture commands,
///   `fn(&str, &Params, &mut Image) -> Result<(), String>`.
/// - `export_plugin!(call = call)`: questions that aren't about pixels (JSON in, JSON out),
///   `fn(&str, &[u8]) -> Result<Vec<u8>, String>`.
/// - `export_plugin!(run = run, call = call)`: both.
#[macro_export]
macro_rules! export_plugin {
    (run = $run:path, call = $call:path) => {
        $crate::__lumen_common!();
        $crate::__lumen_run!($run);
        $crate::__lumen_call!($call);
    };
    (call = $call:path) => {
        $crate::__lumen_common!();
        $crate::__lumen_call!($call);
    };
    (run = $run:path) => {
        $crate::__lumen_common!();
        $crate::__lumen_run!($run);
    };
    ($run:path) => {
        $crate::__lumen_common!();
        $crate::__lumen_run!($run);
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __lumen_common {
    () => {
        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub extern "C" fn lumen_abi_version() -> i32 {
            $crate::ABI_VERSION
        }

        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub extern "C" fn lumen_alloc(len: usize) -> *mut u8 {
            let mut v: ::std::vec::Vec<u8> = ::std::vec::Vec::with_capacity(len.max(1));
            let p = v.as_mut_ptr();
            ::std::mem::forget(v);
            p
        }

        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub unsafe extern "C" fn lumen_free(ptr: *mut u8, len: usize) {
            if !ptr.is_null() {
                drop(::std::vec::Vec::from_raw_parts(ptr, 0, len.max(1)));
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __lumen_run {
    ($run:path) => {
        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub unsafe extern "C" fn lumen_run(cmd: *const u8, cmd_len: usize, params: *const u8, params_len: usize,
                                           img: *mut u8, width: u32, height: u32) -> i32 {
            let cmd = ::std::slice::from_raw_parts(cmd, cmd_len);
            let cmd = ::std::str::from_utf8(cmd).unwrap_or("");
            let params = $crate::Params::parse(::std::slice::from_raw_parts(params, params_len));
            let n = (width as usize) * (height as usize) * 4;
            let mut image = $crate::Image { width, height, pixels: ::std::slice::from_raw_parts_mut(img, n) };
            match $run(cmd, &params, &mut image) {
                Ok(()) => 0,
                Err(e) => {
                    $crate::host::error(&e);
                    1
                }
            }
        }
    };
}

#[doc(hidden)]
#[macro_export]
macro_rules! __lumen_call {
    ($call:path) => {
        #[cfg(target_arch = "wasm32")]
        #[no_mangle]
        pub unsafe extern "C" fn lumen_call(cmd: *const u8, cmd_len: usize, input: *const u8, input_len: usize) -> i32 {
            let cmd = ::std::str::from_utf8(::std::slice::from_raw_parts(cmd, cmd_len)).unwrap_or("");
            let input = ::std::slice::from_raw_parts(input, input_len);
            match $call(cmd, input) {
                Ok(out) => {
                    $crate::host::reply(&out);
                    0
                }
                Err(e) => {
                    $crate::host::error(&e);
                    1
                }
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn params() {
        let p = Params::parse(br##"{"r": 3.5, "n": 4, "on": true, "c": "#ff8000", "k": 2, "arr": [1,2,3]}"##);
        assert_eq!(p.f32("r", 0.0), 3.5);
        assert_eq!(p.int("n", 0), 4);
        assert!(p.bool("on", false));
        assert_eq!(p.color("c", [0; 4]), [255, 128, 0, 255]);
        assert_eq!(p.color("arr", [0; 4]), [1, 2, 3, 255]);
        assert_eq!(p.choice("k", 0), 2);
        assert_eq!(p.f32("missing", 7.0), 7.0);
        assert_eq!(Params::parse(b"garbage").f32("r", 1.0), 1.0);
    }
}

/// Settings plus files in one message (for plugins that work on files rather than the open picture):
/// "LMB1", the JSON's length and the JSON, the number of files, then each file's length and bytes.
pub mod envelope {
    const MAGIC: &[u8; 4] = b"LMB1";

    pub fn pack(json: &serde_json::Value, blobs: &[&[u8]]) -> Vec<u8> {
        let j = serde_json::to_vec(json).unwrap_or_else(|_| b"{}".to_vec());
        let mut out = Vec::with_capacity(12 + j.len() + blobs.iter().map(|b| b.len() + 4).sum::<usize>());
        out.extend_from_slice(MAGIC);
        out.extend_from_slice(&(j.len() as u32).to_le_bytes());
        out.extend_from_slice(&j);
        out.extend_from_slice(&(blobs.len() as u32).to_le_bytes());
        for b in blobs {
            out.extend_from_slice(&(b.len() as u32).to_le_bytes());
            out.extend_from_slice(b);
        }
        out
    }

    pub fn unpack(data: &[u8]) -> Result<(serde_json::Value, Vec<&[u8]>), String> {
        let bad = || "The message was damaged.".to_string();
        let mut i = 0usize;
        let mut take = |n: usize| -> Result<&[u8], String> {
            let s = data.get(i..i.checked_add(n).ok_or_else(bad)?).ok_or_else(bad)?;
            i += n;
            Ok(s)
        };
        if take(4)? != MAGIC {
            return Err(bad());
        }
        let u = |b: &[u8]| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize;
        let jl = u(take(4)?);
        let json = serde_json::from_slice(take(jl)?).map_err(|_| bad())?;
        let n = u(take(4)?);
        if n > 100_000 {
            return Err(bad());
        }
        let mut blobs = Vec::with_capacity(n);
        for _ in 0..n {
            let l = u(take(4)?);
            blobs.push(take(l)?);
        }
        Ok((json, blobs))
    }

    #[cfg(test)]
    #[test]
    fn round_trip() {
        let v = serde_json::json!({"a": 1});
        let p = pack(&v, &[b"xy", b""]);
        let (j, b) = unpack(&p).unwrap();
        assert_eq!(j, v);
        assert_eq!(b, vec![&b"xy"[..], &b""[..]]);
        assert!(unpack(&p[..p.len() - 1]).is_err());
    }
}
