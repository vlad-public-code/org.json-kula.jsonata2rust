//! Flat sampling profiler for one expression (Windows only; a developer tool, not part of the API).
//!
//! `cargo run --release --example prof -- '<jsonata>' [items|orders|numbers|analytical] [seconds]`
//!
//! A second thread suspends the evaluating thread about every 100 us, reads its instruction
//! pointer and resolves the enclosing function through `dbghelp` (the example's PDB). Prints the
//! functions by self samples. Inlined callees are attributed to the function they were inlined
//! into, so build with `[profile.release] debug = true` and read the result with that in mind.
#![cfg_attr(not(windows), allow(unused))]

#[cfg(windows)]
mod win {
    use std::collections::HashMap;
    use std::ffi::c_void;

    #[repr(C, align(16))]
    pub struct Context([u8; 1232]);

    #[repr(C)]
    struct SymbolInfo {
        size_of_struct: u32,
        type_index: u32,
        reserved: [u64; 2],
        index: u32,
        size: u32,
        mod_base: u64,
        flags: u32,
        value: u64,
        address: u64,
        register: u32,
        scope: u32,
        tag: u32,
        name_len: u32,
        max_name_len: u32,
        name: [u8; 512],
    }

    #[repr(C)]
    struct Line64 {
        size_of_struct: u32,
        key: *mut c_void,
        line_number: u32,
        file_name: *const u8,
        address: u64,
    }

    #[link(name = "dbghelp")]
    extern "system" {
        fn SymInitialize(process: *mut c_void, path: *const u8, invade: i32) -> i32;
        fn SymSetOptions(opts: u32) -> u32;
        fn SymAddrIncludeInlineTrace(process: *mut c_void, addr: u64) -> u32;
        fn SymQueryInlineTrace(
            process: *mut c_void,
            start: u64,
            start_ctx: u32,
            start_ret: u64,
            cur: u64,
            cur_ctx: *mut u32,
            cur_idx: *mut u32,
        ) -> i32;
        fn SymGetLineFromInlineContext(
            process: *mut c_void,
            addr: u64,
            ctx: u32,
            base: u64,
            disp: *mut u32,
            line: *mut Line64,
        ) -> i32;
        fn SymFromInlineContext(process: *mut c_void, addr: u64, ctx: u32, disp: *mut u64, sym: *mut SymbolInfo)
            -> i32;
        fn SymGetLineFromAddr64(process: *mut c_void, addr: u64, disp: *mut u32, line: *mut Line64) -> i32;
        fn SymFromAddr(process: *mut c_void, addr: u64, disp: *mut u64, sym: *mut SymbolInfo) -> i32;
    }
    extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn GetCurrentThread() -> *mut c_void;
        fn GetCurrentProcessId() -> u32;
        fn DuplicateHandle(
            sp: *mut c_void,
            sh: *mut c_void,
            tp: *mut c_void,
            th: *mut *mut c_void,
            access: u32,
            inherit: i32,
            opts: u32,
        ) -> i32;
        fn SuspendThread(h: *mut c_void) -> u32;
        fn ResumeThread(h: *mut c_void) -> u32;
        fn GetThreadContext(h: *mut c_void, ctx: *mut Context) -> i32;
    }

    pub struct ThreadHandle(pub usize);

    pub fn current_thread_handle() -> ThreadHandle {
        let mut h: *mut c_void = std::ptr::null_mut();
        // SAFETY: duplicating the pseudo handle of this thread into a real one.
        unsafe {
            let p = GetCurrentProcess();
            DuplicateHandle(p, GetCurrentThread(), p, &mut h, 0, 0, 2 /* DUPLICATE_SAME_ACCESS */);
        }
        ThreadHandle(h as usize)
    }

    /// Instruction pointers of the target thread, sampled until `stop` is set.
    pub fn sample(t: ThreadHandle, stop: &std::sync::atomic::AtomicBool) -> Vec<u64> {
        let mut out = Vec::new();
        let h = t.0 as *mut c_void;
        while !stop.load(std::sync::atomic::Ordering::Relaxed) {
            // SAFETY: the handle is a duplicate with full access; the context buffer is
            // CONTEXT-sized and 16-byte aligned; ContextFlags at +0x30, Rip at +0xF8 (x64).
            unsafe {
                if SuspendThread(h) != u32::MAX {
                    let mut c = Context([0; 1232]);
                    c.0[0x30..0x34].copy_from_slice(&0x0010_0001u32.to_le_bytes()); // CONTEXT_CONTROL
                    if GetThreadContext(h, &mut c) != 0 {
                        out.push(u64::from_le_bytes(c.0[0xF8..0x100].try_into().unwrap()));
                    }
                    ResumeThread(h);
                }
            }
            std::thread::sleep(std::time::Duration::from_micros(100));
        }
        out
    }

    pub fn report(samples: &[u64]) {
        // SAFETY: plain dbghelp calls on this process; the symbol buffer is sized for 512 chars.
        unsafe {
            SymSetOptions(0x2 /* UNDEFINED_NAMES */ | 0x1 /* CASE_INSENSITIVE */);
            let p = GetCurrentProcess();
            let _ = GetCurrentProcessId();
            let exe = std::env::current_exe().unwrap();
            let mut path = exe.parent().unwrap().to_string_lossy().into_owned().into_bytes();
            path.push(0);
            SymInitialize(p, path.as_ptr(), 1);
            let mut by_fn: HashMap<String, usize> = HashMap::new();
            let mut by_line: HashMap<String, usize> = HashMap::new();
            let mut by_inline: HashMap<String, usize> = HashMap::new();
            for &ip in samples {
                let mut s: SymbolInfo = std::mem::zeroed();
                s.size_of_struct = 88; // sizeof(SYMBOL_INFO) in C, including Name[1]
                s.max_name_len = 512;
                let mut disp = 0u64;
                let name = if SymFromAddr(p, ip, &mut disp, &mut s) != 0 {
                    let n = (s.name_len as usize).min(511);
                    String::from_utf8_lossy(&s.name[..n]).into_owned()
                } else {
                    format!("?{ip:x}")
                };
                let mut ln: Line64 = std::mem::zeroed();
                ln.size_of_struct = std::mem::size_of::<Line64>() as u32;
                let mut d32 = 0u32;
                let mut got = false;
                let mut inline_name = None;
                if SymAddrIncludeInlineTrace(p, ip) > 0 {
                    let (mut cctx, mut cidx) = (0u32, 0u32);
                    if SymQueryInlineTrace(p, ip, 0, ip, ip, &mut cctx, &mut cidx) != 0 {
                        got = SymGetLineFromInlineContext(p, ip, cctx, 0, &mut d32, &mut ln) != 0;
                        let mut s2: SymbolInfo = std::mem::zeroed();
                        s2.size_of_struct = 88;
                        s2.max_name_len = 512;
                        let mut dd = 0u64;
                        if SymFromInlineContext(p, ip, cctx, &mut dd, &mut s2) != 0 {
                            let n = (s2.name_len as usize).min(511);
                            inline_name = Some(String::from_utf8_lossy(&s2.name[..n]).into_owned());
                        }
                    }
                }
                if !got {
                    got = SymGetLineFromAddr64(p, ip, &mut d32, &mut ln) != 0;
                }
                if let Some(n) = inline_name {
                    *by_inline.entry(n).or_default() += 1;
                }
                if got && !ln.file_name.is_null() {
                    let f = std::ffi::CStr::from_ptr(ln.file_name as *const _).to_string_lossy().into_owned();
                    let short = f.rsplit(|c| c == '\\' || c == '/').next().unwrap_or(&f).to_string();
                    *by_line.entry(format!("{short}:{}", ln.line_number)).or_default() += 1;
                }
                *by_fn.entry(name).or_default() += 1;
            }
            let mut lines: Vec<_> = by_line.into_iter().collect();
            lines.sort_by(|a, b| b.1.cmp(&a.1));
            println!("-- hottest source lines --");
            for (n, c) in lines.iter().take(25) {
                println!("{:5.1}%  {}", *c as f64 * 100.0 / samples.len().max(1) as f64, n);
            }
            let mut inl: Vec<_> = by_inline.into_iter().collect();
            inl.sort_by(|a, b| b.1.cmp(&a.1));
            println!("-- innermost (inlined) functions --");
            for (n, c) in inl.iter().take(25) {
                println!("{:5.1}%  {}", *c as f64 * 100.0 / samples.len().max(1) as f64, n);
            }
            println!("-- functions --");
            let mut v: Vec<_> = by_fn.into_iter().collect();
            v.sort_by(|a, b| b.1.cmp(&a.1));
            let total = samples.len().max(1);
            println!("{} samples", samples.len());
            for (n, c) in v.iter().take(40) {
                println!("{:5.1}%  {}", *c as f64 * 100.0 / total as f64, n);
            }
        }
    }
}

#[cfg(windows)]
fn main() {
    use jsonata2rust::{CompileOptions, Engine, Scratch};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Arc;
    let a: Vec<String> = std::env::args().skip(1).collect();
    let expr = a.first().expect("expression").clone();
    let input = a.get(1).cloned().unwrap_or_else(|| "items".into());
    let secs: f64 = a.get(2).and_then(|s| s.parse().ok()).unwrap_or(4.0);
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("benches/fixtures/inputs");
    let bytes = std::fs::read(dir.join(format!("{input}.json"))).unwrap();
    let engine = Engine::new();
    let e = engine.compile_with(&expr, CompileOptions::default()).expect("compile");
    let doc = engine.parse_json(&bytes).unwrap();
    let mut sc = Scratch::new();
    for _ in 0..200 {
        e.evaluate(&doc, &mut sc).unwrap();
    }
    let stop = Arc::new(AtomicBool::new(false));
    let h = win::current_thread_handle();
    let st = stop.clone();
    let th = std::thread::spawn(move || win::sample(h, &st));
    let t0 = std::time::Instant::now();
    let mut n = 0u64;
    while t0.elapsed().as_secs_f64() < secs {
        e.evaluate(&doc, &mut sc).unwrap();
        n += 1;
    }
    stop.store(true, Ordering::Relaxed);
    let samples = th.join().unwrap();
    println!(
        "{} evaluations, {:.2} us each (sampling slows evaluation)",
        n,
        t0.elapsed().as_secs_f64() * 1e6 / n as f64
    );
    win::report(&samples);
}

#[cfg(not(windows))]
fn main() {
    eprintln!("prof is Windows only");
}
