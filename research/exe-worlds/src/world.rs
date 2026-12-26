//! A world: a made-up state of memory, the same for the engine here and for run.py's emulator. A
//! change of what a word holds ([`word`], [`held`], the answers of [`build`]) goes to both.

use crate::source::{source_of, Source, INDEX};
use engine_core::abi::Ret;
use engine_core::mem::accesses_of;
use engine_core::typed::leaf::LEAVES;
use engine_core::typed::moved::{SLAB_RANGE, TOKEN_RANGE};
use engine_core::typed::shared::SHARED;
use engine_core::units::crt::set_x87_control_word;
use engine_core::x87::{set_control_word, DEFAULT_CONTROL_WORD};
use engine_core::Engine;
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::Write as _;
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::rc::Rc;
use std::sync::LazyLock;

pub const PAGE: u32 = 0x1000;

/// The arena's objects, [`OBJECT_SPAN`] bytes each, mapped a page at a time as runs ask.
pub const ARENA: u32 = 0x0600_0000;

pub const OBJECT_SPAN: u32 = 0x8000;

pub const OBJECTS: u32 = 16;

/// The objects' tables, a page each, and the made-up functions they hold.
pub const TABLES: u32 = 0x0610_0000;

pub const FUNCTIONS: u32 = 0x0620_0000;

/// What the made-up callees answer, [`LOOPS`] words each.
pub const ANSWERS: u32 = 0x0630_0000;

pub const ANSWERS_END: u32 = 0x0640_0000;

const LOOPS: u32 = 32;
const CALLS: u32 = 4000;
pub const CODE: Range<u32> = 0x0040_1000..0x00fd_f000;

pub const RDATA: Range<u32> = 0x00fd_f000..0x0118_3000;

/// The loads and stores one run may make.
pub const WORK: u64 = 20_000;

/// The addresses of the functions that run as themselves.
static HELPERS: LazyLock<HashSet<u32>> = LazyLock::new(|| {
    [&LEAVES, &SHARED]
        .iter()
        .flat_map(|family| (family.funcs)())
        .map(|(at, _)| at)
        .collect()
});

pub fn mix(seed: u32, at: u32) -> u32 {
    let mut h = seed.wrapping_mul(0x9e37_79b9) ^ at.wrapping_mul(0x85eb_ca6b);
    h = (h ^ (h >> 15)).wrapping_mul(0x2c1b_3c6d);
    h = (h ^ (h >> 12)).wrapping_mul(0x297a_2d39);
    h ^ (h >> 15)
}

fn float_bits(h: u32) -> u32 {
    let whole = f32::from(((h >> 8) & 0xfff) as u16) - 1900.0;
    (whole / 7.3).to_bits()
}

pub fn object(n: u32) -> u32 {
    ARENA + (n % OBJECTS) * OBJECT_SPAN
}

fn word(seed: u32, at: u32) -> u32 {
    let h = mix(seed, at);
    let rest = h & 0x0fff_ffff;
    match h >> 28 {
        0..=5 => 0,
        6..=8 => object(rest),
        9 => 1,
        10 | 11 => 2 + rest % 14,
        12 => float_bits(rest),
        13 => u32::MAX,
        14 => rest % 0x100,
        _ => mix(rest, seed),
    }
}

fn held(seed: u32, at: u32) -> u32 {
    if (TABLES..TABLES + OBJECTS * PAGE).contains(&at) {
        FUNCTIONS + (at - TABLES)
    } else if (ARENA..ARENA + OBJECTS * OBJECT_SPAN).contains(&at)
        && (at - ARENA) % OBJECT_SPAN == 0
    {
        TABLES + (at - ARENA) / OBJECT_SPAN * PAGE
    } else {
        word(seed, at)
    }
}

/// Whether a world may hold this page: not where the engine keeps handles (`typed::moved`), its own routines or the end
/// of the address space.
pub fn may_hold(page: u32) -> bool {
    !(SLAB_RANGE.start..TOKEN_RANGE.end).contains(&page)
        && !(0x7e00_0000..0x8000_0000).contains(&page)
        && page < 0xf000_0000
}

fn put_page(e: &mut Engine, seed: u32, page: u32) {
    e.map(page, PAGE);
    let mut bytes = Vec::with_capacity(PAGE as usize);
    for at in (page..page + PAGE).step_by(4) {
        bytes.extend(held(seed, at).to_le_bytes());
    }
    e.mem.write(page, &bytes);
}

/// What one function's worlds share.
pub struct Ctx {
    pub addr: u32,
    /// The callees that answer made-up words.
    pub answers: Vec<u32>,
    /// The words a changed word is set to, the likeliest first.
    pub favoured: Vec<u32>,
    /// Whether each of the call's words is a pointer: an object, or 0.
    pub pointers: Vec<bool>,
}

pub fn ctx_of(addr: u32, native: &Source, translation: &Source, stand_ins: bool) -> Ctx {
    let mut favoured: Vec<u32> = vec![0, 1, u32::MAX, 2, 3, 4];
    let mut add = |v: u32| {
        if !favoured.contains(&v) {
            favoured.push(v);
        }
    };
    for &v in native.compared.iter().chain(&translation.compared) {
        for w in [v, v.wrapping_sub(1), v.wrapping_add(1)] {
            add(w);
        }
    }
    for w in [
        5,
        6,
        7,
        8,
        10,
        16,
        0x64,
        0x8000_0000,
        0x7fff_ffff,
        0x3f80_0000,
        0xbf80_0000,
        0x3f00_0000,
    ] {
        add(w);
    }
    favoured.truncate(96);
    let answers = if stand_ins {
        (native.callees.iter().copied())
            .filter(|at| *at != addr && !HELPERS.contains(at))
            .collect()
    } else {
        Vec::new()
    };
    Ctx {
        addr,
        answers,
        favoured,
        pointers: native.params.clone().unwrap_or_else(|| {
            let mut words = vec![false; 8];
            words[0] = true;
            words
        }),
    }
}

#[derive(Clone, Default, Debug)]
pub struct World {
    pub seed: u32,
    pub args: Vec<u32>,
    pub pages: BTreeSet<u32>,
    /// Made-up functions a run reached, in the order they were found (their answers' place).
    pub functions: Vec<u32>,
    /// The words set on top of the seed's: address, bytes, value.
    pub mem: BTreeMap<u32, (u8, u64)>,
}

pub fn base_world(ctx: &Ctx, seed: u32) -> World {
    let plain = ctx.favoured.len().min(6);
    let args = (ctx.pointers.iter().enumerate())
        .map(|(k, &pointer)| {
            if pointer {
                object(k as u32)
            } else {
                ctx.favoured[mix(seed ^ 0xa5a5, k as u32) as usize % plain]
            }
        })
        .collect();
    World {
        seed,
        args,
        ..World::default()
    }
}

/// Makes the world in `e`: its pages, the answers and doubles of the made-up callees, the words set; answers the call's
/// words.
pub fn build(e: &mut Engine, ctx: &Ctx, w: &World) -> Vec<u32> {
    let mut pages = w.pages.clone();
    pages.extend(
        (w.mem.keys())
            .filter(|at| !(ANSWERS..ANSWERS_END).contains(*at))
            .map(|at| at & !(PAGE - 1)),
    );
    for &page in &pages {
        put_page(e, w.seed, page);
    }
    let callees: Vec<u32> = ctx.answers.iter().chain(&w.functions).copied().collect();
    let size = (callees.len() as u32 * LOOPS * 4)
        .next_multiple_of(PAGE)
        .max(PAGE);
    e.map(ANSWERS, size);
    let mut bytes = Vec::with_capacity(size as usize);
    for &at in &callees {
        for ran in 1..=LOOPS {
            let key = at.wrapping_add(ran.wrapping_mul(0x0011_0003));
            bytes.extend(word(w.seed ^ 0x5bd1, key).to_le_bytes());
        }
    }
    e.mem.write(ANSWERS, &bytes);
    for (&at, &(n, value)) in &w.mem {
        e.mem.write(at, &value.to_le_bytes()[..usize::from(n)]);
    }
    let count: Rc<RefCell<BTreeMap<u32, u32>>> = Rc::default();
    for (k, &at) in callees.iter().enumerate() {
        let slots = ANSWERS + k as u32 * LOOPS * 4;
        let count = Rc::clone(&count);
        e.register_double(at, move |e: &mut Engine, words: &[u32]| {
            CALLED.with(|log| {
                if let Some(log) = log.borrow_mut().as_mut() {
                    log.push((at, words.to_vec()));
                }
            });
            let mut count = count.borrow_mut();
            let ran = count.entry(at).or_default();
            *ran += 1;
            assert!(*ran < CALLS, "made-up {at:08x} ran {CALLS} times");
            // A loop up to a callee's answer of 0, or of 1, ends in the end.
            let eax = match *ran {
                r if r <= LOOPS => e.mem.u32(slots + 4 * (r - 1)),
                r if r % (4 * LOOPS) < 2 * LOOPS => 0,
                _ => 1,
            };
            Ret {
                eax,
                edx: !eax,
                st0: f64::from(f32::from_bits(float_bits(eax))),
            }
        });
    }
    w.args.clone()
}

/// Calls in order: the function, and its words.
type Calls = Vec<(u32, Vec<u32>)>;

thread_local! {
    /// The calls to made-up callees with their words, while a world is recorded.
    static CALLED: RefCell<Option<Calls>> = const { RefCell::new(None) };
}

/// What the translation does in each world, a line each: address, return types (native|translation),
/// seed, words, made-up callees in order, words set, eax, edx, st0's bits, a stack address, calls,
/// stores.
pub fn record(ctx: &Ctx, worlds: &[World]) -> String {
    let hex = |words: &[u32]| {
        (words.iter())
            .map(|v| format!("{v:x}"))
            .collect::<Vec<_>>()
            .join(",")
    };
    let native = source_of(&INDEX.native, ctx.addr).ret;
    let translation = source_of(&INDEX.translation, ctx.addr).ret;
    let mut text = String::new();
    for w in worlds {
        let mut e = Engine::new_untyped_from_kept_table();
        let stack = e.with_stack(8, |_, p| p.addr());
        e.tls();
        set_x87_control_word(&mut e, DEFAULT_CONTROL_WORD);
        let args = build(&mut e, ctx, w);
        e.mem.limit_work(WORK);
        CALLED.with(|log| *log.borrow_mut() = Some(Vec::new()));
        let (run, accesses) =
            accesses_of(|| catch_unwind(AssertUnwindSafe(|| e.call(ctx.addr, &args))));
        let calls = CALLED
            .with(|log| log.borrow_mut().take())
            .unwrap_or_default();
        set_control_word(DEFAULT_CONTROL_WORD);
        let Ok(ret) = run else {
            continue;
        };
        let stored: BTreeSet<u32> = (accesses.iter())
            .filter(|a| a.store)
            .flat_map(|a| a.at..a.at.saturating_add(u32::from(a.bytes)))
            .collect();
        if stored.len() > 4096 || calls.len() > 400 {
            continue;
        }
        let Ok(stores) = catch_unwind(AssertUnwindSafe(|| {
            (stored.iter())
                .map(|&at| format!("{at:x}={:x}", e.mem.u8(at)))
                .collect::<Vec<_>>()
                .join(",")
        })) else {
            continue;
        };
        let callees: Vec<u32> = ctx.answers.iter().chain(&w.functions).copied().collect();
        let set: Vec<String> = (w.mem.iter())
            .map(|(at, (n, v))| format!("{at:x}:{n}:{v:x}"))
            .collect();
        let calls: Vec<String> = (calls.iter())
            .map(|(at, words)| format!("{at:x}({})", hex(words)))
            .collect();
        let _ = writeln!(
            text,
            "{:08x}\t{native}|{translation}\t{:x}\t{}\t{}\t{}\t{:x}\t{:x}\t{:x}\t{stack:x}\t{}\t{stores}",
            ctx.addr,
            w.seed,
            hex(&w.args),
            hex(&callees),
            set.join(","),
            ret.eax,
            ret.edx,
            ret.st0.to_bits(),
            calls.join(";"),
        );
    }
    text
}
