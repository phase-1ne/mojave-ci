//! Where a DLL's import comes from: the small 32-bit helper (nt.dll), the handlers here, the
//! engine's own
//! Windows functions, Wine's 32-bit C runtime (its folder: [`set_runtime`]); else a stub that
//! answers with the function's failure and says so (`refuse.rs`).
//!
//! Several threads may be in here at once. What the handlers keep for themselves has a lock of its
//! own, never held across a call of the engine or of a DLL.
use super::counts::{self, Failure};
use super::jit;
use super::memory;
use super::refuse;
use super::waits::WAITS;
use super::x86::{
    self, engine_function, import, modules, note, pop_of, put, run, stub, text, Call, Do, HostFn,
    TEXT,
};
use engine_core::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::string::String;
use std::sync::atomic::{AtomicU32, Ordering::*};
use std::sync::{Mutex, PoisonError};

const INVALID_PARAMETER: u32 = 87;
const MOD_NOT_FOUND: u32 = 126;
/// How often a thread has begun to wait at an address, or has taken a wake that came too late.
#[cfg(test)]
pub static EVENT_WAITS: AtomicU32 = AtomicU32::new(0);
/// What happens once, as soon as the time of a wait is up.
#[cfg(test)]
pub static TIME_UP: Mutex<Option<fn(&mut Engine)>> = Mutex::new(None);
type Table = HashMap<&'static str, AbiFn>;
/// The engine's Windows functions as they are.
pub fn engine_functions() -> Table {
    engine_platform::imports()
        .into_iter()
        .chain(engine_core::units::platform::imports())
        .map(|(_, name, f)| (name, f))
        .collect()
}
/// The Windows functions the DLLs get from the engine: its own, but for the main thread's waits
/// while the game's threads run one at a time.
fn engine_table() -> &'static Table {
    static T: std::sync::OnceLock<Table> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = engine_functions();
        t.extend(WAITS.map(|(name, _, f)| (name, f)));
        t
    })
}
static RUNTIME: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
/// The folder of Wine's 32-bit DLLs.
pub fn set_runtime(folder: PathBuf) {
    let _ = RUNTIME.set(folder);
}
/// Loads one of the C runtime's DLLs.
fn attach_runtime(e: &mut Engine, dll: &str) -> Result<&'static x86::Module, String> {
    let bytes = std::fs::read(
        RUNTIME
            .get()
            .ok_or("no folder for the C runtime")?
            .join(dll),
    )
    .map_err(|w| w.to_string())?;
    attach(e, dll, None, &bytes)
}
fn runtime(dll: &str) -> Option<&'static str> {
    if dll.starts_with("api-ms-win-crt") || dll.starts_with("ucrtbase") {
        return Some("ucrtbase.dll");
    }
    [
        "msvcp140_atomic_wait.dll",
        "msvcp140.dll",
        "vcruntime140.dll",
        "msvcp140_1.dll",
        "msvcp140_2.dll",
        "msvcp140_codecvt_ids.dll",
        "concrt140.dll",
        "msvcp_win.dll",
        "msvcr100.dll",
        "msvcp100.dll",
        "msvcr120.dll",
        "msvcp120.dll",
        "msvcr90.dll",
    ]
    .into_iter()
    .find(|d| *d == dll)
}
pub fn resolve(e: &mut Engine, dll: &str, name: &str) -> u32 {
    if let Some(d) = runtime(dll) {
        let m = match find(d) {
            Some(m) => m,
            None => attach_runtime(e, d).unwrap_or_else(|w| panic!("{d}: {w}")),
        };
        return m.exports.get(name).copied().unwrap_or_else(|| {
            note(format!("{d} has no {name}"));
            stub(name, 0, Do::Missing)
        });
    }
    if let Some(m) = find("nt.dll") {
        if let Some(&v) = m.exports.get(name) {
            if handler(name).is_none() {
                return v;
            }
        }
    }
    windows(name)
}
fn windows(name: &str) -> u32 {
    let pop = pop_of(name);
    if let Some(f) = handler(name) {
        return stub(name, pop.unwrap_or(0), Do::Host(f));
    }
    let Some(pop) = pop else {
        return stub(name, 0, Do::Missing);
    };
    if let Some(&f) = engine_table().get(name) {
        return stub(name, pop, Do::Engine(f, pop / 4, import(name)));
    }
    stub(name, pop, Do::Zero)
}
fn find(name: &str) -> Option<&'static x86::Module> {
    let n = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap()
        .to_ascii_lowercase();
    modules().find(|m| m.name == n || m.name.strip_suffix(".dll") == Some(&n))
}
/// Loads a DLL and runs its `DllMain` (attach).
pub fn attach(
    e: &mut Engine,
    name: &str,
    file: Option<&Path>,
    bytes: &[u8],
) -> Result<&'static x86::Module, String> {
    // A damaged file must not end the game: what is wrong with it shows as an index out of range.
    let m = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        x86::load(e, name, file, bytes, resolve)
    }))
    .unwrap_or_else(|_| Err("the file is damaged or needs something that is missing".into()))?;
    if m.entry != 0 {
        let r = run(e, m.entry, &[m.base, 1, 0], 0, 0).map_err(|w| format!("DllMain: {w}"))?;
        if r.eax == 0 {
            return Err("DllMain answered FALSE".into());
        }
    }
    Ok(m)
}
pub fn wide(e: &Engine, at: u32) -> String {
    let mut s = Vec::new();
    let mut p = at;
    while e.mem.u16(p) != 0 {
        s.push(e.mem.u16(p));
        p += 2;
    }
    String::from_utf16_lossy(&s)
}
fn set_wide(e: &mut Engine, to: u32, room: u32, t: &str) -> u32 {
    let v: Vec<u8> = t
        .encode_utf16()
        .chain([0])
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let n = v.len() as u32 / 2;
    if n > room {
        return n;
    }
    e.mem.write(to, &v);
    n - 1
}
fn set_text(e: &mut Engine, to: u32, room: u32, t: &str) -> u32 {
    let n = t.len() as u32 + 1;
    if n > room {
        return n;
    }
    e.mem.write(to, t.as_bytes());
    e.mem.set_u8(to + n - 1, 0);
    n - 1
}
/// Writes as much of a text as there is room for, and its end. Without room for all of it the answer
/// is the room, with an error.
fn set_cut(e: &mut Engine, to: u32, room: u32, t: &str, wide: bool) -> u32 {
    const INSUFFICIENT_BUFFER: u32 = 122;
    let n = if wide {
        set_wide(e, to, room, t)
    } else {
        set_text(e, to, room, t)
    };
    if n < room {
        return n;
    }
    if room != 0 {
        let (mut b, unit): (Vec<u8>, usize) = if wide {
            (t.encode_utf16().flat_map(u16::to_le_bytes).collect(), 2)
        } else {
            (t.into(), 1)
        };
        b.truncate((room as usize - 1) * unit);
        b.resize(room as usize * unit, 0);
        e.mem.write(to, &b);
    }
    error(e, INSUFFICIENT_BUFFER);
    room
}
/// A call of one of the engine's own Windows functions.
fn eng(e: &mut Engine, name: &str, words: &[u32]) -> u32 {
    let f = engine_table()
        .get(name)
        .copied()
        .unwrap_or_else(|| panic!("the engine has no {name}"));
    engine_function(e, f, import(name), words).eax
}
/// A thread's last error is one for the game and the DLLs: the engine's.
fn last_error(e: &mut Engine) -> u32 {
    eng(e, "GetLastError", &[])
}
pub fn error(e: &mut Engine, n: u32) {
    eng(e, "SetLastError", &[n]);
}
/// Whether a `ShellExecuteA` opens a settings file, as nvse_stewie_tweaks does with its own when
/// left Ctrl, Shift and S are held at the start. Anything else, a program above all, is the
/// engine's to answer or to stop at.
pub fn opens_settings(e: &Engine, verb: u32, file: u32) -> bool {
    (verb == 0 || text(e, verb) == "open") && text(e, file).to_ascii_lowercase().ends_with(".ini")
}
/// The words of a `W` call with the path at argument `i` turned to the engine's code page, given to
/// the `A` function.
fn as_a(e: &mut Engine, name: &str, w: Vec<u32>, at: &[usize]) -> u32 {
    with_a(e, w, at, |e, w| eng(e, name, w))
}
fn with_a(
    e: &mut Engine,
    mut w: Vec<u32>,
    at: &[usize],
    f: impl FnOnce(&mut Engine, &[u32]) -> u32,
) -> u32 {
    let t: Vec<Vec<u8>> = at
        .iter()
        .map(|&i| {
            if w[i] == 0 {
                vec![]
            } else {
                let mut b: Vec<u8> = wide(e, w[i])
                    .chars()
                    .map(|c| if (c as u32) < 256 { c as u8 } else { b'?' })
                    .collect();
                b.push(0);
                b
            }
        })
        .collect();
    let room: usize = t.iter().map(Vec::len).sum();
    e.with_stack((room as u32).next_multiple_of(4).max(4), |e, p| {
        let mut q = p.addr();
        for (k, &i) in at.iter().enumerate() {
            if w[i] != 0 {
                e.mem.write(q, &t[k]);
                w[i] = q;
                q += t[k].len() as u32;
            }
        }
        f(e, &w)
    })
}
fn args(e: &Engine, c: &Call, n: u32) -> Vec<u32> {
    (0..n).map(|i| c.arg(e, i)).collect()
}
fn folder(e: &Engine) -> String {
    let _guard = engine_core::real_threads::kernel_guard(e);
    String::from_utf8_lossy(&e.kernel.current_directory).into_owned()
}
pub fn host_path(e: &Engine, p: &str) -> PathBuf {
    let p = p.strip_prefix("\\\\?\\").unwrap_or(p);
    let full = if p.as_bytes().get(1) == Some(&b':') {
        p.to_string()
    } else {
        format!("{}\\{}", folder(e), p.trim_start_matches(".\\"))
    };
    engine_platform::files::host_path(full.as_bytes())
}
/// The full path of `p`, a path as [`text`] reads it, as the engine's file functions take it.
fn game_path(e: &Engine, p: &str) -> Vec<u8> {
    let p = p.strip_prefix("\\\\?\\").unwrap_or(p);
    let name: Vec<u8> = p.chars().map(|c| c as u8).collect();
    let _guard = engine_core::real_threads::kernel_guard(e);
    engine_platform::files::full_path(e, &name)
}
/// The bytes of a file: as the game or a DLL wrote it in this run (the engine keeps such files in
/// its memory), else the player's own. None where the game finds none. [`host_path`] knows only
/// the disk.
fn contents(e: &Engine, p: &str) -> Option<Vec<u8>> {
    let path = game_path(e, p);
    let _guard = engine_core::real_threads::kernel_guard(e);
    engine_platform::files::read_whole(e, &path)
}
/// Its size alone, without reading a file on the disk, which may be a large archive.
fn size(e: &Engine, p: &str) -> u64 {
    let path = game_path(e, p);
    let _guard = engine_core::real_threads::kernel_guard(e);
    if engine_platform::files::made_in_this_run(e, &path) {
        return engine_platform::files::read_whole(e, &path).map_or(0, |b| b.len() as u64);
    }
    let file = engine_platform::files::host_path(&path);
    std::fs::metadata(file).map_or(0, |m| m.len())
}
/// Changes a `find` record of the A kind (0x140 bytes) to the W kind.
fn find_w(e: &mut Engine, from: u32, to: u32) {
    let b = e.mem.bytes(from, 44);
    e.mem.write(to, &b);
    let n = text(e, from + 44);
    set_wide(e, to + 44, 260, &n);
    e.mem.set_u16(to + 44 + 520, 0);
}
fn attributes(e: &mut Engine, a: u32, to: u32) -> u32 {
    let v = eng(e, "GetFileAttributesA", &[a]);
    if v == u32::MAX {
        error(e, 2);
        return 0;
    }
    let folder = v & 0x10 != 0;
    let n = if folder { 0 } else { size(e, &text(e, a)) };
    e.mem.write(to, &[0; 36]);
    for (o, x) in [
        (0, v),
        (4, 0xd000_0000),
        (8, 0x01d9_0000),
        (12, 0xd000_0000),
        (16, 0x01d9_0000),
        (20, 0xd000_0000),
        (24, 0x01d9_0000),
        (28, (n >> 32) as u32),
        (32, n as u32),
    ] {
        e.mem.set_u32(to + o, x);
    }
    1
}
fn module(e: &Engine, name: &str) -> u32 {
    let n = name
        .rsplit(['\\', '/'])
        .next()
        .unwrap()
        .to_ascii_lowercase();
    let _ = e;
    if n.is_empty() || n.starts_with("falloutnv") {
        return 0x0040_0000;
    }
    if let Some(d) = runtime(&n) {
        return find(d).map_or(0, |m| m.base);
    }
    if let Some(m) = find(&n) {
        return m.base;
    }
    if [
        "kernel32",
        "kernelbase",
        "ntdll",
        "user32",
        "api-ms-win-core",
        "advapi32",
        "gdi32",
        "shell32",
    ]
    .iter()
    .any(|d| n.starts_with(d))
    {
        return find("nt.dll").unwrap().base;
    }
    note(format!("no module {name}"));
    0
}
/// The module that an address lies in; 0 without one.
fn module_of(at: u32) -> u32 {
    if let Some(m) = x86::module_at(at) {
        return m.base;
    }
    // A function of Windows that this program answers itself lies in no DLL's code.
    if x86::stub_at(at).is_some() {
        return find("nt.dll").unwrap().base;
    }
    if memory::IMAGE.contains(&at) {
        return memory::IMAGE.start;
    }
    0
}
/// Loads a DLL unless it is there. One thread at a time, as under Windows' loader lock; the thread
/// that loads may load more on the way (`DllMain`, imports).
fn library(e: &mut Engine, name: &str) -> u32 {
    /// The thread that loads (its number and 1), and how deep it is in here.
    static LOADING: Mutex<(usize, u32)> = Mutex::new((0, 0));
    let loading = || LOADING.lock().unwrap_or_else(PoisonError::into_inner);
    let me = e.thread_index() + 1;
    loop {
        let mut l = loading();
        if l.1 == 0 || l.0 == me {
            *l = (me, l.1 + 1);
            break;
        }
        drop(l);
        eng(e, "Sleep", &[1]);
    }
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| library_now(e, name)));
    loading().1 -= 1;
    r.unwrap_or_else(|stop| std::panic::resume_unwind(stop))
}
fn library_now(e: &mut Engine, name: &str) -> u32 {
    if let Some(m) = Some(name)
        .filter(|n| n.contains(['\\', '/']) || find(n).is_some())
        .and_then(find)
    {
        return m.base;
    }
    if let Some(d) = runtime(&name.to_ascii_lowercase()) {
        return find(d)
            .or_else(|| attach_runtime(e, d).ok())
            .map_or(0, |m| m.base);
    }
    let p = host_path(e, name);
    if !p.is_file() {
        let m = module(e, name);
        if m == 0 {
            error(e, 126);
        }
        return m;
    }
    let name = p.file_name().unwrap().to_string_lossy().into_owned();
    match std::fs::read(&p)
        .map_err(|w| w.to_string())
        .and_then(|b| attach(e, &name, Some(&p), &b))
    {
        Ok(m) => {
            eprintln!("script extender: {name} is loaded");
            m.base
        }
        Err(w) => {
            eprintln!("script extender: {name} could not be loaded: {w}");
            counts::failed(u8::MAX, Failure::GaveUp, 1, || {
                format!("{name} could not be loaded: {w}")
            });
            error(e, 1114);
            0
        }
    }
}
fn proc_address(e: &mut Engine, m: u32, n: u32) -> u32 {
    let name = if n < 0x1_0000 {
        format!("#{n}")
    } else {
        text(e, n)
    };
    if let Some(x) = modules().find(|x| x.base == m && x.name != "nt.dll") {
        return match x.exports.get(&name) {
            Some(&v) => v,
            None => {
                let s = x.name.clone();
                if !name.starts_with("NVSE") {
                    note(format!("GetProcAddress: no {name} in {s}"));
                }
                error(e, 127);
                0
            }
        };
    }
    if let Some(&v) = find("nt.dll").unwrap().exports.get(&name) {
        return v;
    }
    if handler(&name).is_some()
        || engine_table().contains_key(name.as_str()) && pop_of(&name).is_some()
    {
        return windows(&name);
    }
    note(format!("GetProcAddress: none for {name}"));
    error(e, 127);
    0
}
const GAME_PROC: u32 = 0x0086_a0a0;
/// The window procedure in force.
static WNDPROC: AtomicU32 = AtomicU32::new(GAME_PROC);
/// The game's window procedure, once a DLL has put its own in front.
fn window_message(e: &mut Engine, w: &[u32]) -> Ret {
    let p = WNDPROC.load(Acquire);
    if p == GAME_PROC {
        x86::original(p);
    }
    run(e, p, w, 0, 0).unwrap_or_else(|m| panic!("window procedure: {m}"))
}
/// The file mappings: their handles are [`MAPPING`] and four times their number here.
static MAPS: Mutex<Vec<u32>> = Mutex::new(Vec::new());
const MAPPING: u32 = 0x5a00_0000;
fn section(e: &mut Engine, path: &str, key: Option<&str>) -> Option<Vec<String>> {
    let t = contents(e, path)?;
    let t: String = t.iter().map(|&b| b as char).collect();
    let names = |l: &str| {
        l.trim()
            .strip_prefix('[')
            .and_then(|l| l.split(']').next())
            .map(|s| s.trim().to_string())
    };
    match key {
        None => Some(t.lines().filter_map(names).collect()),
        Some(k) => {
            let mut on = false;
            let mut v = vec![];
            for l in t.lines() {
                if let Some(n) = names(l) {
                    on = n.eq_ignore_ascii_case(k);
                    continue;
                }
                let l = l.trim();
                if on && !l.is_empty() && !l.starts_with(';') {
                    v.push(l.to_string());
                }
            }
            Some(v)
        }
    }
}
fn list(e: &mut Engine, v: Vec<String>, to: u32, room: u32) -> u32 {
    let mut b: Vec<u8> = v
        .iter()
        .flat_map(|s| s.chars().map(|c| c as u8).chain([0]))
        .collect();
    let room = room as usize;
    let cut = b.len() + 1 > room;
    if cut {
        b.truncate(room.saturating_sub(2));
    }
    let n = b.len() as u32;
    b.push(0);
    if cut || n == 0 {
        b.push(0);
    }
    b.truncate(room);
    e.mem.write(to, &b);
    n
}

/// The engine's function `name` on the critical section that nt.dll asks about.
fn section_call(e: &mut Engine, c: &Call, name: &str) -> u32 {
    let section = c.arg(e, 0);
    eng(e, name, &[section])
}

/// A DLL may have changed the code in this range: it runs as it is now. An address of 0 stands for
/// all memory (`FlushInstructionCache`).
fn code_changed(e: &mut Engine, at: u32, size: u32) {
    let end = if at == 0 {
        u32::MAX
    } else {
        at.saturating_add(size)
    };
    x86::take_patches_in(e, at..end);
}

/// `ReadProcessMemory` and `WriteProcessMemory`: all is copied and the number of bytes told, or
/// nothing where a page is not there.
fn copy(e: &mut Engine, from: u32, to: u32, n: u32, done: u32) -> u32 {
    const PARTIAL_COPY: u32 = 299;
    const NOACCESS: u32 = 998;
    let there = |at: u32| {
        let all = |last: u32| (at >> 12..=last >> 12).all(|page| memory::is_there(e, page << 12));
        n == 0 || at.checked_add(n - 1).is_some_and(all)
    };
    let why = match (there(from), there(to)) {
        (true, true) => 0,
        (_, false) => NOACCESS,
        (false, _) => PARTIAL_COPY,
    };
    let n = if why == 0 { n } else { 0 };
    let b = x86::guest(e, from, n);
    x86::set_guest(e, to, &b);
    if done != 0 {
        e.mem.set_u32(done, n);
    }
    if why != 0 {
        error(e, why);
    }
    (why == 0) as u32
}

/// `MoveFileEx(from, to, flags)`. Without a new name the file goes at once, not when Windows starts
/// again. No other thread sees the target gone in between.
fn move_file(e: &mut Engine, w: &[u32]) -> u32 {
    const REPLACE_EXISTING: u32 = 1;
    const PATH_NOT_FOUND: u32 = 3;
    const ALREADY_EXISTS: u32 = 183;
    if w[0] == 0 {
        error(e, PATH_NOT_FOUND);
        return 0;
    }
    let _guard = engine_core::real_threads::kernel_guard(e);
    if w[1] == 0 {
        return eng(e, "DeleteFileA", &w[..1]);
    }
    let moved = eng(e, "MoveFileA", &w[..2]);
    if moved != 0 || w[2] & REPLACE_EXISTING == 0 || last_error(e) != ALREADY_EXISTS {
        return moved;
    }
    // The file to move is there, and it is another one.
    if eng(e, "DeleteFileA", &w[1..2]) == 0 {
        return 0;
    }
    eng(e, "MoveFileA", &w[..2])
}

fn handler(name: &str) -> Option<HostFn> {
    Some(match name {
        // --- nt.dll's own questions ---
        "hSleep" => |e, c| {
            let n = c.arg(e, 0);
            eng(e, "Sleep", &[n])
        },
        // The `n`th wait for the same lock. Where threads run in turn, each wait sleeps: to yield
        // first would change the order of their turns.
        "hNap" => |e, c| match c.arg(e, 0) {
            _ if e.real.is_none() => eng(e, "Sleep", &[1]),
            ..64 => {
                std::hint::spin_loop();
                0
            }
            n => eng(e, "Sleep", &[(n >= 80) as u32]),
        },
        // What wakes a thread that waits at an address: made once for each thread.
        "hEvent" => |e, _| {
            let was = last_error(e);
            let event = eng(e, "CreateEventA", &[0, 0, 0, 0]);
            error(e, was);
            event
        },
        // Whether the event came in time.
        "hWait" => |e, c| {
            #[cfg(test)]
            EVENT_WAITS.fetch_add(1, SeqCst);
            let w = args(e, c, 2);
            let came = eng(e, "WaitForSingleObject", &w) == 0;
            #[cfg(test)]
            if !came {
                let then = TIME_UP.lock().unwrap().take();
                then.into_iter().for_each(|then| then(e));
            }
            came as u32
        },
        "hSet" => |e, c| {
            let w = args(e, c, 1);
            eng(e, "SetEvent", &w)
        },
        "hTid" => |e, _| eng(e, "GetCurrentThreadId", &[]),
        "hSlot" => |e, _| e.thread_index() as u32,
        // The engine keeps who holds a section beside the game's memory: a lock of a plugin's own
        // making would not keep the game out.
        "hInitSection" => |e, c| section_call(e, c, "InitializeCriticalSection"),
        "hDeleteSection" => |e, c| section_call(e, c, "DeleteCriticalSection"),
        "hEnterSection" => |e, c| section_call(e, c, "EnterCriticalSection"),
        "hTrySection" => |e, c| section_call(e, c, "TryEnterCriticalSection"),
        "hLeaveSection" => |e, c| section_call(e, c, "LeaveCriticalSection"),
        "hNow" => |e, c| {
            let w = args(e, c, 1);
            eng(e, "GetSystemTimeAsFileTime", &w)
        },
        "hPages" => |e, c| memory::pages(c.arg(e, 0)),
        // `VirtualAlloc(address, size, type)` with an address: the engine's own gives a place only
        // where nothing is. The protection stays in nt.c: the engine takes the game's alone
        // (`PAGE_READWRITE`), and code runs in any memory here.
        "hPagesAt" => |e, c| {
            let w = args(e, c, 3);
            if let Some(answer) = memory::without_the_engine(e, w[0], w[1], w[2]) {
                return answer;
            }
            let kind = w[2] & (memory::COMMIT | memory::RESERVE);
            let got = eng(e, "VirtualAlloc", &[w[0], w[1], kind, 4]);
            if got != 0 && kind & memory::RESERVE != 0 {
                jit::open_low(got, w[0] + w[1]);
            }
            got
        },
        "hNote" => |e, c| {
            note(format!("nt.dll: {}", text(e, c.arg(e, 0))));
            0
        },
        "hUnhandled" => |e, c| {
            let r = c.arg(e, 0);
            let w = args(
                e,
                &Call {
                    name: String::new(),
                    esp: r.wrapping_sub(4),
                },
                10,
            );
            let mut st = vec![];
            let mut p = c.esp;
            while st.len() < 24 && e.mem.is_mapped(p) && p < c.esp + 0x3000 {
                let v = e.mem.u32(p);
                if x86::module_at(v).is_some_and(|m| m.code.iter().any(|r| r.contains(&v)))
                    || TEXT.contains(&v)
                {
                    st.push(x86::place(v));
                }
                p += 4;
            }
            counts::failed(counts::row(w[3]), Failure::Fault, 1, || {
                format!(
                    "exception {:08x} at {} that nothing handles",
                    w[0],
                    x86::place(w[3])
                )
            });
            panic!(
                "unhandled exception {:08x} at {} info {:x?}; stack: {}",
                w[0],
                x86::place(w[3]),
                &w[5..],
                st.join(", ")
            )
        },
        // --- modules ---
        "GetModuleHandleA" => |e, c| {
            let n = c.arg(e, 0);
            let t = if n == 0 { String::new() } else { text(e, n) };
            module(e, &t)
        },
        "GetModuleHandleW" => |e, c| {
            let n = c.arg(e, 0);
            let t = if n == 0 { String::new() } else { wide(e, n) };
            module(e, &t)
        },
        "GetModuleHandleExW" | "GetModuleHandleExA" => |e, c| {
            const FROM_ADDRESS: u32 = 4;
            let (f, n, to) = (c.arg(e, 0), c.arg(e, 1), c.arg(e, 2));
            if to == 0 {
                error(e, INVALID_PARAMETER);
                return 0;
            }
            let m = if n == 0 {
                module(e, "")
            } else if f & FROM_ADDRESS != 0 {
                module_of(n)
            } else {
                let t = if c.name.ends_with('W') {
                    wide(e, n)
                } else {
                    text(e, n)
                };
                module(e, &t)
            };
            e.mem.set_u32(to, m);
            if m == 0 {
                error(e, MOD_NOT_FOUND);
            }
            (m != 0) as u32
        },
        "LoadLibraryA" | "LoadLibraryExA" => |e, c| {
            let n = c.arg(e, 0);
            let t = text(e, n);
            library(e, &t)
        },
        "LoadLibraryW" | "LoadLibraryExW" => |e, c| {
            let n = c.arg(e, 0);
            let t = wide(e, n);
            library(e, &t)
        },
        "FreeLibrary" => |_, _| 1,
        // Nothing is unloaded here, and the call never comes back: the thread ends.
        "FreeLibraryAndExitThread" => |e, c| {
            let code = c.arg(e, 1);
            eng(e, "ExitThread", &[code])
        },
        "GetProcAddress" => |e, c| {
            let (m, n) = (c.arg(e, 0), c.arg(e, 1));
            proc_address(e, m, n)
        },
        "GetModuleFileNameA" | "GetModuleFileNameW" => |e, c| {
            let (m, to, room) = (c.arg(e, 0), c.arg(e, 1), c.arg(e, 2));
            let module = modules().find(|x| x.base == m);
            if module.is_none() && ![0, memory::IMAGE.start].contains(&m) {
                error(e, MOD_NOT_FOUND);
                return 0;
            }
            let t = match module {
                Some(x86::Module {
                    file: Some(file), ..
                }) => engine_core::exe::game_view(file),
                Some(x) => format!("C:\\Windows\\SysWOW64\\{}", x.name),
                None => format!("{}\\FalloutNV.exe", folder(e)),
            };
            set_cut(e, to, room, &t, c.name.ends_with('W'))
        },
        "GetSystemDirectoryA" | "GetWindowsDirectoryA" => |e, c| {
            let (to, n) = (c.arg(e, 0), c.arg(e, 1));
            set_text(e, to, n, "C:\\Windows\\SysWOW64")
        },
        "GetSystemDirectoryW" => |e, c| {
            let (to, n) = (c.arg(e, 0), c.arg(e, 1));
            set_wide(e, to, n, "C:\\Windows\\SysWOW64")
        },
        "GetCurrentDirectoryW" => |e, c| {
            let t = folder(e);
            let (n, to) = (c.arg(e, 0), c.arg(e, 1));
            set_wide(e, to, n, &t)
        },
        "GetCurrentDirectoryA" => |e, c| {
            let t = folder(e);
            let (n, to) = (c.arg(e, 0), c.arg(e, 1));
            set_text(e, to, n, &t)
        },
        "VirtualProtect" => |e, c| {
            code_changed(e, c.arg(e, 0), c.arg(e, 1));
            let old = c.arg(e, 3);
            if old != 0 {
                e.mem.set_u32(old, 0x40);
            }
            1
        },
        "VirtualProtectEx" => |e, c| {
            code_changed(e, c.arg(e, 1), c.arg(e, 2));
            let old = c.arg(e, 4);
            if old != 0 {
                e.mem.set_u32(old, 0x40);
            }
            1
        },
        "VirtualQuery" => memory::query,
        "VirtualFree" => |e, c| {
            let w = args(e, c, 3);
            let (done, failed) = match memory::free(e, w[0], w[1], w[2]) {
                Ok(true) => (1, 0),
                Ok(false) => (eng(e, "VirtualFree", &w), 487),
                Err(failed) => (0, failed),
            };
            if done == 0 {
                error(e, failed);
            }
            done
        },
        "FlushInstructionCache" => |e, c| {
            code_changed(e, c.arg(e, 1), c.arg(e, 2));
            1
        },
        "WriteProcessMemory" => |e, c| {
            let (to, from, n, done) = (c.arg(e, 1), c.arg(e, 2), c.arg(e, 3), c.arg(e, 4));
            let copied = copy(e, from, to, n, done);
            if copied != 0 && n != 0 {
                code_changed(e, to, n);
            }
            copied
        },
        "ReadProcessMemory" => |e, c| {
            let (from, to, n, done) = (c.arg(e, 1), c.arg(e, 2), c.arg(e, 3), c.arg(e, 4));
            copy(e, from, to, n, done)
        },
        "OutputDebugStringA" | "OutputDebugStringW" => |_, _| 0,
        "MessageBoxA" => |e, c| {
            eprintln!(
                "MCI: a mod says: {}: {}",
                text(e, c.arg(e, 2)),
                text(e, c.arg(e, 1))
            );
            1
        },
        "MessageBoxW" => |e, c| {
            let said = |e: &Engine, at: u32| match at {
                0 => String::new(),
                _ => wide(e, at),
            };
            let (title, body) = (c.arg(e, 2), c.arg(e, 1));
            eprintln!("MCI: a mod says: {}: {}", said(e, title), said(e, body));
            1
        },
        // In the words the host knows as an end the game asked for, not a stop.
        "ExitProcess" | "TerminateProcess" => |e, c| {
            let code = c.arg(e, u32::from(c.name == "TerminateProcess"));
            let from = x86::place(e.mem.u32(c.esp));
            panic!("ExitProcess({code}): the game ended its process ({from} asked for it)")
        },
        // --- files: the engine's own functions, which keep every write out of the game's folder
        // ---
        "CreateFileA" => |e, c| {
            let w = args(e, c, 7);
            eng(e, "CreateFileA", &w)
        },
        "CreateFileW" => |e, c| {
            let w = args(e, c, 7);
            as_a(e, "CreateFileA", w, &[0])
        },
        "CreateFile2" => |e, c| {
            let w = args(e, c, 5);
            as_a(
                e,
                "CreateFileA",
                vec![w[0], w[1], w[2], 0, w[3], 0x80, 0],
                &[0],
            )
        },
        "ReadFile" | "WriteFile" => |e, c| {
            let w = args(e, c, 5);
            eng(
                e,
                if c.name == "ReadFile" {
                    "ReadFile"
                } else {
                    "WriteFile"
                },
                &w,
            )
        },
        "SetFilePointer" => |e, c| {
            let w = args(e, c, 4);
            error(e, 0);
            eng(e, "SetFilePointer", &w)
        },
        "SetFilePointerEx" => |e, c| {
            let w = args(e, c, 5);
            e.with_stack(8, |e, p| {
                let p = p.addr();
                e.mem.set_u32(p, w[2]);
                let lo = eng(e, "SetFilePointer", &[w[0], w[1], p, w[4]]);
                if w[3] != 0 {
                    let hi = e.mem.u32(p);
                    e.mem.set_u32(w[3], lo);
                    e.mem.set_u32(w[3] + 4, hi);
                }
                1
            })
        },
        "GetFileSize" => |e, c| {
            let w = args(e, c, 2);
            e.with_stack(8, |e, p| {
                let p = p.addr();
                if eng(e, "GetFileSizeEx", &[w[0], p]) == 0 {
                    return u32::MAX;
                }
                if w[1] != 0 {
                    let h = e.mem.u32(p + 4);
                    e.mem.set_u32(w[1], h);
                }
                e.mem.u32(p)
            })
        },
        "GetFileInformationByHandleEx" => |e, c| {
            let w = args(e, c, 4);
            e.mem.write(w[2], &vec![0; w[3] as usize]);
            if w[1] == 1 {
                eng(e, "GetFileSizeEx", &[w[0], w[2]]);
                let (l, h) = (e.mem.u32(w[2]), e.mem.u32(w[2] + 4));
                e.mem.set_u32(w[2] + 8, l);
                e.mem.set_u32(w[2] + 12, h);
                e.mem.set_u32(w[2] + 16, 1);
            }
            1
        },
        "GetFileAttributesA" => |e, c| {
            let w = args(e, c, 1);
            eng(e, "GetFileAttributesA", &w)
        },
        "GetFileAttributesW" => |e, c| {
            let w = args(e, c, 1);
            let r = as_a(e, "GetFileAttributesA", w, &[0]);
            if r == u32::MAX {
                error(e, 2);
            }
            r
        },
        "GetFileAttributesExA" => |e, c| {
            let w = args(e, c, 3);
            attributes(e, w[0], w[2])
        },
        "GetFileAttributesExW" => |e, c| {
            let w = args(e, c, 3);
            let mut b: Vec<u8> = wide(e, w[0]).chars().map(|c| c as u8).collect();
            b.push(0);
            e.with_stack(b.len() as u32, |e, p| {
                e.mem.write(p.addr(), &b);
                attributes(e, p.addr(), w[2])
            })
        },
        "PathIsDirectoryA" | "PathFileExistsA" => |e, c| {
            let w = args(e, c, 1);
            let r = eng(e, "GetFileAttributesA", &w);
            (r != u32::MAX && (c.name == "PathFileExistsA" || r & 0x10 != 0)) as u32
        },
        "FindFirstFileA" => |e, c| {
            let w = args(e, c, 2);
            eng(e, "FindFirstFileA", &w)
        },
        "FindFirstFileExA" => |e, c| {
            let w = args(e, c, 3);
            eng(e, "FindFirstFileA", &[w[0], w[2]])
        },
        "FindFirstFileW" | "FindFirstFileExW" => |e, c| {
            let (n, to) = (
                c.arg(e, 0),
                c.arg(e, if c.name == "FindFirstFileW" { 1 } else { 2 }),
            );
            e.with_stack(0x140, |e, p| {
                let p = p.addr();
                let h = as_a(e, "FindFirstFileA", vec![n, p], &[0]);
                if h != u32::MAX {
                    find_w(e, p, to);
                }
                h
            })
        },
        "FindNextFileA" => |e, c| {
            let w = args(e, c, 2);
            eng(e, "FindNextFileA", &w)
        },
        "FindNextFileW" => |e, c| {
            let w = args(e, c, 2);
            e.with_stack(0x140, |e, p| {
                let p = p.addr();
                let h = eng(e, "FindNextFileA", &[w[0], p]);
                if h != 0 {
                    find_w(e, p, w[1]);
                }
                h
            })
        },
        "CreateDirectoryW" | "DeleteFileW" => |e, c| {
            let w = args(e, c, 2);
            let n = if c.name == "DeleteFileW" { 1 } else { 2 };
            let a = if n == 1 {
                "DeleteFileA"
            } else {
                "CreateDirectoryA"
            };
            as_a(e, a, w[..n].to_vec(), &[0])
        },
        "MoveFileExA" => |e, c| {
            let w = args(e, c, 3);
            move_file(e, &w)
        },
        "MoveFileExW" => |e, c| {
            let w = args(e, c, 3);
            with_a(e, w, &[0, 1], move_file)
        },
        // The engine makes names full in its own drive, by rules measured on Windows. Another
        // drive's name goes the same way under that drive's letter; its current folder is its root.
        "GetFullPathNameA" => |e, c| {
            let mut w = args(e, c, 4);
            let (room, to, part) = (w[1], w[2], w[3]);
            let mut t = e.mem.cstr(w[0]);
            t.iter_mut()
                .filter(|b| **b == b'/')
                .for_each(|b| *b = b'\\');
            if t.starts_with(br"\\") {
                let n = t.len() as u32;
                if n >= room {
                    return n + 1;
                }
                if part != 0 {
                    let text: String = t.iter().map(|&b| b as char).collect();
                    let name = refuse::name_elsewhere(&text);
                    e.mem.set_u32(part, name.map_or(0, |k| to + n - k as u32));
                }
                t.push(0);
                e.mem.write(to, &t);
                return n;
            }
            let (ours, theirs) = (
                folder(e).bytes().next().unwrap_or(0),
                t.first().copied().unwrap_or(0),
            );
            let other = theirs.is_ascii_alphabetic()
                && !theirs.eq_ignore_ascii_case(&ours)
                && t.get(1) == Some(&b':');
            let n = if other {
                t[0] = ours;
                if t.get(2) != Some(&b'\\') {
                    t.insert(2, b'\\');
                }
                t.push(0);
                e.with_stack((t.len() as u32 + 3) & !3, |e, p| {
                    w[0] = p.addr();
                    e.mem.write(w[0], &t);
                    eng(e, "GetFullPathNameA", &w)
                })
            } else {
                eng(e, "GetFullPathNameA", &w)
            };
            if n != 0 && other && n < room {
                e.mem.set_u8(to, theirs);
            }
            n
        },
        "GetFullPathNameW" => |e, c| {
            let (n, room, to, part) = (c.arg(e, 0), c.arg(e, 1), c.arg(e, 2), c.arg(e, 3));
            let t = wide(e, n).replace('/', "\\");
            if t.starts_with(r"\\") {
                let n = set_wide(e, to, room, &t);
                if n < room && part != 0 {
                    let name = refuse::name_elsewhere(&t);
                    e.mem
                        .set_u32(part, name.map_or(0, |k| to + 2 * (n - k as u32)));
                }
                return n;
            }
            let t = if t.as_bytes().get(1) == Some(&b':') {
                t
            } else {
                format!("{}\\{}", folder(e), t.trim_start_matches(".\\"))
            };
            let k = t.rfind('\\').map_or(0, |i| i + 1);
            if part != 0 {
                e.mem.set_u32(part, to + 2 * k as u32);
            }
            set_wide(e, to, room, &t)
        },
        "SetEndOfFile" | "FlushFileBuffers" => |_, _| 1,
        "GetTempPathA" => |e, c| {
            let (n, to) = (c.arg(e, 0), c.arg(e, 1));
            set_text(e, to, n, "C:\\Temp\\")
        },
        // A mapping is the file read into memory; a write to it does not go back.
        "CreateFileMappingA" | "CreateFileMappingW" => |e, c| {
            let (h, n) = (c.arg(e, 0), c.arg(e, 4));
            e.with_stack(16, |e, p| {
                let p = p.addr();
                let size = if h == u32::MAX {
                    n
                } else {
                    eng(e, "GetFileSizeEx", &[h, p]);
                    e.mem.u32(p)
                };
                if size == 0 {
                    return 0;
                }
                let at = memory::pages(size + 16);
                if at == 0 {
                    return 0;
                }
                if h != u32::MAX {
                    // Windows maps a file without moving where it stands: the game may read on.
                    // `p + 8` holds the upper half of the position.
                    e.mem.set_u32(p + 8, 0);
                    let stood = eng(e, "SetFilePointer", &[h, 0, p + 8, 1]);
                    eng(e, "SetFilePointer", &[h, 0, 0, 0]);
                    eng(e, "ReadFile", &[h, at, size, p, 0]);
                    eng(e, "SetFilePointer", &[h, stood, p + 8, 0]);
                }
                let mut maps = MAPS.lock().unwrap_or_else(PoisonError::into_inner);
                maps.push(at);
                MAPPING + 4 * (maps.len() as u32 - 1)
            })
        },
        "MapViewOfFile" => |e, c| {
            let maps = MAPS.lock().unwrap_or_else(PoisonError::into_inner);
            let n = c.arg(e, 0).wrapping_sub(MAPPING);
            let at = maps.get((n / 4) as usize).filter(|_| n % 4 == 0);
            at.map_or(0, |a| a + c.arg(e, 3))
        },
        "UnmapViewOfFile" => |_, _| 1,
        "CloseHandle" => |e, c| {
            let h = c.arg(e, 0);
            if h & 0xff00_0000 == MAPPING {
                return 1;
            }
            eng(e, "CloseHandle", &[h])
        },
        "MapAndLoad" => |e, c| {
            let (n, to) = (c.arg(e, 0), c.arg(e, 2));
            let mut t = text(e, n);
            let d = c.arg(e, 1);
            if d != 0 && !t.contains('\\') {
                t = format!("{}\\{t}", text(e, d).trim_end_matches('\\'));
            }
            let Some(b) = contents(e, &t) else {
                note(format!("MapAndLoad: no {t}"));
                return 0;
            };
            let at = memory::pages(b.len() as u32 + 16);
            if at == 0 {
                return 0;
            }
            e.mem.write(at, &b);
            let nt = at + e.mem.u32(at + 60);
            let sec = nt + 24 + e.mem.u16(nt + 20) as u32;
            for (i, v) in [
                n,
                u32::MAX,
                at,
                nt,
                sec,
                e.mem.u16(nt + 6) as u32,
                sec,
                e.mem.u16(nt + 22) as u32,
                0,
                0,
                0,
                b.len() as u32,
            ]
            .into_iter()
            .enumerate()
            {
                e.mem.set_u32(to + 4 * i as u32, v);
            }
            1
        },
        "UnMapAndLoad" => |_, _| 1,
        // --- INI files ---
        "GetPrivateProfileSectionNamesA" => |e, c| {
            let w = args(e, c, 3);
            let p = text(e, w[2]);
            let v = section(e, &p, None).unwrap_or_default();
            list(e, v, w[0], w[1])
        },
        "GetPrivateProfileSectionA" => |e, c| {
            let w = args(e, c, 4);
            let (k, p) = (text(e, w[0]), text(e, w[3]));
            let v = section(e, &p, Some(&k)).unwrap_or_default();
            list(e, v, w[1], w[2])
        },
        // --- clocks and threads not in the engine's table ---
        "GetTickCount64" => |e, _| eng(e, "GetTickCount", &[]),
        "GetSystemTimePreciseAsFileTime" => |e, c| {
            let w = args(e, c, 1);
            eng(e, "GetSystemTimeAsFileTime", &w)
        },
        "QueryPerformanceCounter" | "QueryPerformanceFrequency" => |e, c| {
            let w = args(e, c, 1);
            eng(
                e,
                if c.name.ends_with('r') {
                    "QueryPerformanceCounter"
                } else {
                    "QueryPerformanceFrequency"
                },
                &w,
            )
        },
        "WaitForSingleObjectEx" => |e, c| {
            let w = args(e, c, 2);
            eng(e, "WaitForSingleObject", &w)
        },
        "CreateEventW" => |e, c| {
            let w = args(e, c, 3);
            eng(e, "CreateEventA", &[w[0], w[1], w[2], 0])
        },
        "CreateEventExW" => |e, c| {
            let f = c.arg(e, 2);
            eng(e, "CreateEventA", &[0, f & 1, f >> 1 & 1, 0])
        },
        "CreateToolhelp32Snapshot" => |_, _| u32::MAX,
        "GetKeyboardState" => |e, c| {
            let p = c.arg(e, 0);
            e.mem.write(p, &[0; 256]);
            1
        },
        "GetKeyboardLayout" => |_, _| 0x0409_0409,
        "GetWindowLongA" => |e, c| {
            let w = args(e, c, 2);
            if w[1] as i32 == -4 {
                return WNDPROC.load(Acquire);
            }
            eng(e, "GetWindowLongA", &w)
        },
        "SetWindowLongA" => |e, c| {
            let w = args(e, c, 3);
            if w[1] as i32 != -4 {
                note(format!("SetWindowLongA({}) ignored", w[1] as i32));
                return 0;
            }
            let old = WNDPROC.swap(w[2], AcqRel);
            x86::register(e, GAME_PROC, window_message);
            old
        },
        "CallWindowProcA" => |e, c| {
            let w = args(e, c, 5);
            if w[0] == GAME_PROC {
                x86::original(GAME_PROC);
            }
            run(e, w[0], &w[1..], 0, 0).map_or_else(|m| panic!("window procedure: {m}"), |r| r.eax)
        },
        // The game's window, always: the engine tells the game nothing of a lost focus either. A
        // plugin compares it with the handle the game keeps, and one mutes the game if they differ.
        "GetForegroundWindow" => |e, _| {
            let _guard = engine_core::real_threads::kernel_guard(e);
            e.kernel.main_window
        },
        // Nothing is opened on the player's desktop: 31, no program for this kind of file.
        "ShellExecuteA" => |e, c| {
            let w = args(e, c, 6);
            if !opens_settings(e, w[1], w[2]) {
                return eng(e, "ShellExecuteA", &w);
            }
            note(format!("not opened for a plugin: {}", text(e, w[2])));
            31
        },
        "FormatMessageA" => |e, c| {
            let (f, to, n) = (c.arg(e, 0), c.arg(e, 4), c.arg(e, 5));
            let t = format!("error {}", c.arg(e, 2));
            if f & 0x100 != 0 {
                let p = put(e, format!("{t}\0").as_bytes());
                e.mem.set_u32(to, p);
                t.len() as u32
            } else {
                set_text(e, to, n, &t)
            }
        },
        "GetComputerNameA" => |e, c| {
            let (to, n) = (c.arg(e, 0), c.arg(e, 1));
            e.mem.set_u32(n, 2);
            set_text(e, to, 3, "PC");
            1
        },
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ask(e: &mut Engine, name: &str, words: &[u32]) -> u32 {
        let esp = e.mem.alloc(4 + 4 * words.len() as u32);
        for (i, &word) in words.iter().enumerate() {
            e.mem.set_u32(esp + 4 + 4 * i as u32, word);
        }
        let name = name.to_owned();
        handler(&name).expect("an answer of the bridge's own")(e, &Call { name, esp })
    }

    /// As itr-nvse asks (`100166b1`): it mutes the game while the window in front is not the handle
    /// the game keeps (`+8` of its `Main`, `011dea0c`).
    #[test]
    fn the_window_in_front_is_the_games() {
        let mut e = Engine::new();
        e.map(0x011d_e000, 0x1000);
        let main = e.mem.alloc(0x10);
        e.kernel.main_window = 0x94;
        e.mem.set_u32(main + 8, 0x94);
        e.mem.set_u32(0x011d_ea0c, main);
        assert_eq!(ask(&mut e, "GetForegroundWindow", &[]), 0x94);
    }

    /// As nvse_stewie_tweaks asks (`10074cef`): no verb, its settings file. It reads no answer.
    #[test]
    fn a_settings_file_is_not_opened_and_a_program_not_answered_for() {
        let mut e = Engine::new();
        let mut word = |t: &str| {
            let at = e.mem.alloc(t.len() as u32 + 1);
            e.mem.set_cstr(at, t.as_bytes());
            at
        };
        let (ini, program) = (word("Z:\\Plugins\\A.INI"), word("Z:\\a.exe"));
        let (open, runas) = (word("open"), word("runas"));
        assert_eq!(ask(&mut e, "ShellExecuteA", &[0, 0, ini, 0, 0, 5]), 31);
        assert!(opens_settings(&e, open, ini));
        assert!(!opens_settings(&e, runas, ini));
        assert!(!opens_settings(&e, 0, program));
    }
}
