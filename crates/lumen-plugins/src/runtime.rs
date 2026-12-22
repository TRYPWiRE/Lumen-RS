//! The sandbox: runs a plugin's WebAssembly with wasmtime.
//!
//! What a plugin can do is decided here, and it's very little: read and write the picture it was handed (inside
//! its own memory), report progress, ask whether the user cancelled, and report an error. No WASI, no files, no
//! network, no clock, no threads. Memory is capped, and a watchdog makes Cancel (or a runaway plugin hitting
//! the time limit) stop it even if it never checks `cancelled()`.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use wasmtime::{Caller, Config, Engine, Linker, Module, Store, StoreLimits, StoreLimitsBuilder, UpdateDeadline};

use crate::{Error, Result};

/// Memory a plugin may use on top of two copies of the picture.
const BASE_MEMORY: usize = 256 * 1024 * 1024;
/// Hard ceiling (wasm32 can address 4 GB; leave room).
const MAX_MEMORY: usize = 3 * 1024 * 1024 * 1024;
/// A single run may not take longer than this.
pub const TIME_LIMIT: Duration = Duration::from_secs(15 * 60);
const TICK: Duration = Duration::from_millis(25);

fn engine() -> &'static Engine {
    static ENGINE: OnceLock<Engine> = OnceLock::new();
    ENGINE.get_or_init(|| {
        let mut c = Config::new();
        c.epoch_interruption(true);
        c.wasm_multi_memory(false);
        // current Rust toolchains emit these by default
        c.wasm_reference_types(true);
        c.wasm_bulk_memory(true);
        c.wasm_simd(true);
        c.wasm_relaxed_simd(false);
        c.cranelift_opt_level(wasmtime::OptLevel::Speed);
        let e = Engine::new(&c).expect("wasmtime engine");
        // the watchdog's clock: every tick, every running plugin gets a chance to be stopped
        let weak = e.weak();
        std::thread::Builder::new()
            .name("lumen-plugin-watchdog".into())
            .spawn(move || loop {
                std::thread::sleep(TICK);
                match weak.upgrade() {
                    Some(e) => e.increment_epoch(),
                    None => break,
                }
            })
            .ok();
        e
    })
}

struct Sandbox {
    memory: wasmtime::Memory,
    alloc: wasmtime::TypedFunc<i32, i32>,
    instance: wasmtime::Instance,
}

/// Compiled plugin code, ready to run many times.
#[derive(Clone)]
pub struct Plugin {
    module: Module,
    pub name: String,
    extra_memory: usize,
}

/// How a run is going, shared with the UI thread.
#[derive(Default)]
pub struct Progress {
    cancel: AtomicBool,
    /// 0..=10000
    done: AtomicU32,
}

impl Progress {
    pub fn new() -> Arc<Progress> {
        Arc::new(Progress::default())
    }
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
    /// Set how far along the work is, 0..=1 (for work done outside the sandbox).
    pub fn set(&self, f: f32) {
        self.done.store((f.clamp(0.0, 1.0) * 10000.0) as u32, Ordering::Relaxed);
    }
    pub fn fraction(&self) -> f32 {
        self.done.load(Ordering::Relaxed) as f32 / 10000.0
    }
}

struct HostState {
    limits: StoreLimits,
    progress: Arc<Progress>,
    error: Option<String>,
    started: Instant,
    log: Arc<Mutex<Vec<String>>>,
    /// What a `lumen_call` handed back with `reply`.
    reply: Option<Vec<u8>>,
}

/// Largest answer a plugin call may give.
pub const MAX_REPLY: usize = 1024 * 1024 * 1024;

fn read_str(caller: &mut Caller<'_, HostState>, ptr: i32, len: i32) -> String {
    let len = (len.max(0) as usize).min(4096);
    let Some(mem) = caller.get_export("memory").and_then(|e| e.into_memory()) else { return String::new() };
    let mut buf = vec![0u8; len];
    if mem.read(&caller, ptr as u32 as usize, &mut buf).is_err() {
        return String::new();
    }
    String::from_utf8_lossy(&buf).into_owned()
}

impl Plugin {
    /// Check and compile plugin code. Refuses code that asks for anything Lumen doesn't provide.
    pub fn compile(name: &str, wasm: &[u8], extra_memory_mb: u32) -> Result<Plugin> {
        let module = Module::new(engine(), wasm).map_err(|e| Error::Invalid(format!("{name}'s code is damaged: {e}")))?;
        for imp in module.imports() {
            let ok = imp.module() == "lumen" && matches!(imp.name(), "progress" | "cancelled" | "error" | "log" | "reply");
            if !ok {
                return Err(Error::Invalid(format!(
                    "{name} asks for something Lumen doesn't allow plugins to use ({}.{}), so it won't run.",
                    imp.module(), imp.name())));
            }
        }
        for need in ["memory", "lumen_alloc", "lumen_abi_version"] {
            if module.get_export(need).is_none() {
                return Err(Error::Invalid(format!("{name} isn't a Lumen plugin (missing “{need}”).")));
            }
        }
        if module.get_export("lumen_run").is_none() && module.get_export("lumen_call").is_none() {
            return Err(Error::Invalid(format!("{name} isn't a Lumen plugin (it has nothing to run).")));
        }
        Ok(Plugin { module, name: name.to_string(), extra_memory: (extra_memory_mb.min(2048) as usize) * 1024 * 1024 })
    }

    fn stopped(&self, e: wasmtime::Error, store: &Store<HostState>) -> Error {
        if store.data().progress.is_cancelled() {
            Error::Cancelled
        } else if store.data().started.elapsed() > TIME_LIMIT {
            Error::Runtime(format!("{} took too long and was stopped.", self.name))
        } else {
            let msg = e.to_string();
            if msg.contains("memory") || msg.contains("grow") {
                Error::Runtime(format!("{} ran out of memory. Try a smaller picture or selection.", self.name))
            } else {
                Error::Runtime(format!("{} stopped with an error: {}", self.name, e.root_cause()))
            }
        }
    }

    /// A fresh sandbox for one run: limited memory, the watchdog, and only Lumen's own functions.
    fn start(&self, memory_cap: usize, progress: Arc<Progress>) -> Result<(Store<HostState>, Sandbox)> {
        let log = Arc::new(Mutex::new(Vec::new()));
        let state = HostState {
            limits: StoreLimitsBuilder::new().memory_size(memory_cap).instances(1).tables(4).memories(1)
                .table_elements(100_000).trap_on_grow_failure(false).build(),
            progress: progress.clone(),
            error: None,
            started: Instant::now(),
            log: log.clone(),
            reply: None,
        };
        let mut store = Store::new(engine(), state);
        store.limiter(|s| &mut s.limits);
        store.set_epoch_deadline(1);
        store.epoch_deadline_callback(|ctx| {
            let s = ctx.data();
            if s.progress.is_cancelled() {
                return Err(wasmtime::Error::msg("cancelled"));
            }
            if s.started.elapsed() > TIME_LIMIT {
                return Err(wasmtime::Error::msg("time limit"));
            }
            Ok(UpdateDeadline::Continue(1))
        });

        let mut linker: Linker<HostState> = Linker::new(engine());
        let rt = |e: wasmtime::Error| Error::Runtime(e.to_string());
        linker.func_wrap("lumen", "progress", |c: Caller<'_, HostState>, v: f32| {
            let v = if v.is_finite() { v.clamp(0.0, 1.0) } else { 0.0 };
            c.data().progress.done.store((v * 10000.0) as u32, Ordering::Relaxed);
        }).map_err(rt)?;
        linker.func_wrap("lumen", "cancelled", |c: Caller<'_, HostState>| -> i32 {
            c.data().progress.is_cancelled() as i32
        }).map_err(rt)?;
        linker.func_wrap("lumen", "error", |mut c: Caller<'_, HostState>, p: i32, l: i32| {
            let s = read_str(&mut c, p, l);
            c.data_mut().error = Some(s);
        }).map_err(rt)?;
        linker.func_wrap("lumen", "reply", |mut c: Caller<'_, HostState>, p: i32, l: i32| {
            let len = l.max(0) as usize;
            if len > MAX_REPLY {
                c.data_mut().error = Some("The plugin's answer was too big.".into());
                return;
            }
            let Some(mem) = c.get_export("memory").and_then(|e| e.into_memory()) else { return };
            let mut buf = vec![0u8; len];
            if mem.read(&c, p as u32 as usize, &mut buf).is_ok() {
                c.data_mut().reply = Some(buf);
            }
        }).map_err(rt)?;
        linker.func_wrap("lumen", "log", |mut c: Caller<'_, HostState>, p: i32, l: i32| {
            let s = read_str(&mut c, p, l);
            if let Ok(mut v) = c.data().log.lock() {
                if v.len() < 200 {
                    v.push(s);
                }
            }
        }).map_err(rt)?;

        let stopped = |e: wasmtime::Error, store: &Store<HostState>| self.stopped(e, store);

        let instance = linker.instantiate(&mut store, &self.module).map_err(|e| stopped(e, &store))?;
        let abi = instance.get_typed_func::<(), i32>(&mut store, "lumen_abi_version").map_err(rt)?
            .call(&mut store, ()).map_err(|e| stopped(e, &store))?;
        if abi != 1 {
            return Err(Error::Invalid(format!("{} needs a newer Lumen.", self.name)));
        }
        let memory = instance.get_memory(&mut store, "memory").ok_or_else(|| Error::Invalid("no memory".into()))?;
        let alloc = instance.get_typed_func::<i32, i32>(&mut store, "lumen_alloc").map_err(rt)?;
        Ok((store, Sandbox { memory, alloc, instance }))

    }

    /// Ask a plugin something that isn't about pixels (e.g. "names for this image"): JSON in, JSON out.
    /// Uses the plugin's `lumen_call` export; the answer comes back through `reply`.
    pub fn call(&self, command: &str, input: &[u8], progress: Arc<Progress>) -> Result<Vec<u8>> {
        if input.len() > MAX_REPLY {
            return Err(Error::Runtime("Too much to send to the plugin.".into()));
        }
        let cap = (input.len() * 4 + BASE_MEMORY + self.extra_memory).min(MAX_MEMORY);
        let (mut store, Sandbox { memory, alloc, instance }) = self.start(cap, progress)?;
        let call = instance.get_typed_func::<(i32, i32, i32, i32), i32>(&mut store, "lumen_call")
            .map_err(|_| Error::Invalid(format!("{} doesn't answer questions.", self.name)))?;
        let put = |store: &mut Store<HostState>, data: &[u8]| -> Result<i32> {
            let len = i32::try_from(data.len()).map_err(|_| Error::Runtime("Too big.".into()))?;
            let ptr = alloc.call(&mut *store, len.max(1)).map_err(|e| self.stopped(e, store))?;
            if ptr <= 0 {
                return Err(Error::Runtime(format!("{} couldn't get memory.", self.name)));
            }
            memory.write(&mut *store, ptr as u32 as usize, data)
                .map_err(|_| Error::Runtime(format!("{} gave a bad memory address.", self.name)))?;
            Ok(ptr)
        };
        let c = put(&mut store, command.as_bytes())?;
        let i = put(&mut store, input)?;
        let code = call.call(&mut store, (c, command.len() as i32, i, input.len() as i32)).map_err(|e| self.stopped(e, &store))?;
        if code != 0 {
            return Err(Error::Runtime(store.data().error.clone().unwrap_or_else(|| format!("{} couldn't do that.", self.name))));
        }
        store.data_mut().reply.take().ok_or_else(|| Error::Runtime(format!("{} gave no answer.", self.name)))
    }

    /// Run `command` on straight RGBA `pixels` (changed in place).
    pub fn run(&self, command: &str, params: &serde_json::Value, pixels: &mut [u8], width: u32, height: u32,
               progress: Arc<Progress>) -> Result<()> {
        let n = width as usize * height as usize * 4;
        if pixels.len() != n || n == 0 {
            return Err(Error::Runtime("Bad picture size.".into()));
        }
        let memory_cap = (n * 2 + BASE_MEMORY + self.extra_memory).min(MAX_MEMORY);
        if n * 2 > memory_cap {
            return Err(Error::Runtime("The picture is too big for this plugin.".into()));
        }
        let (mut store, sb) = self.start(memory_cap, progress.clone())?;
        let Sandbox { memory, alloc, instance } = sb;
        let stopped = |e: wasmtime::Error, store: &Store<HostState>| self.stopped(e, store);
        let run = instance.get_typed_func::<(i32, i32, i32, i32, i32, i32, i32), i32>(&mut store, "lumen_run")
            .map_err(|_| Error::Invalid(format!("{} has no picture commands.", self.name)))?;
        let params = serde_json::to_vec(params).unwrap_or_else(|_| b"{}".to_vec());
        let put = |store: &mut Store<HostState>, data: &[u8]| -> Result<i32> {
            let len = i32::try_from(data.len()).map_err(|_| Error::Runtime("Too big.".into()))?;
            let ptr = alloc.call(&mut *store, len).map_err(|e| stopped(e, store))?;
            if ptr <= 0 {
                return Err(Error::Runtime(format!("{} couldn't get memory for the picture.", self.name)));
            }
            memory.write(&mut *store, ptr as u32 as usize, data)
                .map_err(|_| Error::Runtime(format!("{} gave a bad memory address.", self.name)))?;
            Ok(ptr)
        };
        let cmd_ptr = put(&mut store, command.as_bytes())?;
        let par_ptr = put(&mut store, &params)?;
        let img_ptr = put(&mut store, pixels)?;
        let code = run
            .call(&mut store, (cmd_ptr, command.len() as i32, par_ptr, params.len() as i32, img_ptr, width as i32, height as i32))
            .map_err(|e| stopped(e, &store))?;
        if code != 0 {
            let msg = store.data().error.clone().unwrap_or_else(|| format!("{} couldn't do that.", self.name));
            return Err(Error::Runtime(msg));
        }
        memory.read(&store, img_ptr as u32 as usize, pixels)
            .map_err(|_| Error::Runtime(format!("{} gave a bad memory address.", self.name)))?;
        progress.done.store(10000, Ordering::Relaxed);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A tiny plugin written by hand in WebAssembly text: inverts RGB, reports progress.
    const INVERT: &str = r#"
      (module
        (import "lumen" "progress" (func $progress (param f32)))
        (import "lumen" "cancelled" (func $cancelled (result i32)))
        (memory (export "memory") 1)
        (global $next (mut i32) (i32.const 1024))
        (func (export "lumen_abi_version") (result i32) (i32.const 1))
        (func (export "lumen_alloc") (param $n i32) (result i32)
          (local $p i32)
          (local.set $p (global.get $next))
          (global.set $next (i32.add (global.get $next) (i32.add (local.get $n) (i32.const 16))))
          ;; grow memory if needed
          (block $done
            (loop $grow
              (br_if $done (i32.le_u (global.get $next) (i32.mul (memory.size) (i32.const 65536))))
              (if (i32.eq (memory.grow (i32.const 16)) (i32.const -1)) (then (return (i32.const 0))))
              (br $grow)))
          (local.get $p))
        (func (export "lumen_run") (param $c i32) (param $cl i32) (param $p i32) (param $pl i32)
                                   (param $img i32) (param $w i32) (param $h i32) (result i32)
          (local $i i32) (local $end i32)
          (local.set $end (i32.add (local.get $img) (i32.mul (i32.mul (local.get $w) (local.get $h)) (i32.const 4))))
          (local.set $i (local.get $img))
          (block $out
            (loop $l
              (br_if $out (i32.ge_u (local.get $i) (local.get $end)))
              (i32.store8 (local.get $i) (i32.sub (i32.const 255) (i32.load8_u (local.get $i))))
              (i32.store8 offset=1 (local.get $i) (i32.sub (i32.const 255) (i32.load8_u offset=1 (local.get $i))))
              (i32.store8 offset=2 (local.get $i) (i32.sub (i32.const 255) (i32.load8_u offset=2 (local.get $i))))
              (local.set $i (i32.add (local.get $i) (i32.const 4)))
              (br $l)))
          (call $progress (f32.const 1))
          (i32.const 0)))"#;

    const SPIN: &str = r#"
      (module
        (memory (export "memory") 1)
        (func (export "lumen_abi_version") (result i32) (i32.const 1))
        (func (export "lumen_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "lumen_run") (param i32 i32 i32 i32 i32 i32 i32) (result i32)
          (loop $forever (br $forever))
          (i32.const 0)))"#;

    const GREEDY: &str = r#"
      (module
        (memory (export "memory") 1)
        (func (export "lumen_abi_version") (result i32) (i32.const 1))
        (func (export "lumen_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "lumen_run") (param i32 i32 i32 i32 i32 i32 i32) (result i32)
          (drop (memory.grow (i32.const 60000)))
          (if (i32.eq (memory.grow (i32.const 60000)) (i32.const -1)) (then unreachable))
          (i32.const 0)))"#;

    const SNEAKY: &str = r#"
      (module
        (import "wasi_snapshot_preview1" "fd_write" (func (param i32 i32 i32 i32) (result i32)))
        (memory (export "memory") 1)
        (func (export "lumen_abi_version") (result i32) (i32.const 1))
        (func (export "lumen_alloc") (param i32) (result i32) (i32.const 1024))
        (func (export "lumen_run") (param i32 i32 i32 i32 i32 i32 i32) (result i32) (i32.const 0)))"#;

    /// Answers "upper" by sending back its input in capitals.
    const ECHO: &str = r#"
      (module
        (import "lumen" "reply" (func $reply (param i32 i32)))
        (memory (export "memory") 1)
        (global $next (mut i32) (i32.const 1024))
        (func (export "lumen_abi_version") (result i32) (i32.const 1))
        (func (export "lumen_alloc") (param $n i32) (result i32)
          (local $p i32) (local.set $p (global.get $next))
          (global.set $next (i32.add (global.get $next) (i32.add (local.get $n) (i32.const 16)))) (local.get $p))
        (func (export "lumen_call") (param $c i32) (param $cl i32) (param $i i32) (param $il i32) (result i32)
          (local $k i32) (local $b i32)
          (block $out (loop $l
            (br_if $out (i32.ge_u (local.get $k) (local.get $il)))
            (local.set $b (i32.load8_u (i32.add (local.get $i) (local.get $k))))
            (if (i32.and (i32.ge_u (local.get $b) (i32.const 97)) (i32.le_u (local.get $b) (i32.const 122)))
              (then (i32.store8 (i32.add (local.get $i) (local.get $k)) (i32.sub (local.get $b) (i32.const 32)))))
            (local.set $k (i32.add (local.get $k) (i32.const 1))) (br $l)))
          (call $reply (local.get $i) (local.get $il))
          (i32.const 0)))"#;

    #[test]
    fn calls_return_answers() {
        let p = Plugin::compile("echo", &wat::parse_str(ECHO).unwrap(), 0).unwrap();
        assert_eq!(p.call("upper", b"loaded 1", Progress::new()).unwrap(), b"LOADED 1");
        let inv = Plugin::compile("invert", &wat::parse_str(INVERT).unwrap(), 0).unwrap();
        assert!(inv.call("x", b"{}", Progress::new()).is_err(), "no lumen_call export");
        assert!(p.run("x", &serde_json::json!({}), &mut [0u8; 4], 1, 1, Progress::new()).is_err(), "no lumen_run export");
    }

    #[test]
    fn runs_a_plugin_in_place() {
        let p = Plugin::compile("Invert", &wat::parse_str(INVERT).unwrap(), 0).unwrap();
        let mut px: Vec<u8> = (0..300 * 200).flat_map(|i| [(i % 256) as u8, 10, 250, 77]).collect();
        let before = px.clone();
        let prog = Progress::new();
        p.run("invert", &serde_json::json!({}), &mut px, 300, 200, prog.clone()).unwrap();
        assert_eq!(px[0..4], [255 - before[0], 245, 5, 77]);
        assert_eq!(prog.fraction(), 1.0);
        // runs again from a clean state
        p.run("invert", &serde_json::json!({}), &mut px, 300, 200, Progress::new()).unwrap();
        assert_eq!(px, before);
    }

    #[test]
    fn cancel_stops_even_a_plugin_that_never_checks() {
        let p = Plugin::compile("Spin", &wat::parse_str(SPIN).unwrap(), 0).unwrap();
        let prog = Progress::new();
        let p2 = prog.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            p2.cancel();
        });
        let t = Instant::now();
        let mut px = vec![0u8; 16];
        let r = p.run("x", &serde_json::json!({}), &mut px, 2, 2, prog);
        assert!(matches!(r, Err(Error::Cancelled)), "{r:?}");
        assert!(t.elapsed() < Duration::from_secs(3));
    }

    #[test]
    fn memory_is_capped_and_system_access_refused() {
        let p = Plugin::compile("Greedy", &wat::parse_str(GREEDY).unwrap(), 0).unwrap();
        let mut px = vec![0u8; 16];
        let r = p.run("x", &serde_json::json!({}), &mut px, 2, 2, Progress::new());
        assert!(r.is_err(), "asking for ~7.5 GB must fail");
        let e = Plugin::compile("Sneaky", &wat::parse_str(SNEAKY).unwrap(), 0).err().unwrap();
        assert!(e.to_string().contains("doesn't allow"), "{e}");
        assert!(Plugin::compile("Junk", b"\0asm\x01\0\0\0junk", 0).is_err());
    }
}
