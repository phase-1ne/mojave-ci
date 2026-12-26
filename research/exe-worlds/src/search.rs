//! The search for worlds that take a function through as much of its code as they can, on the
//! translation alone.
//!
//! Each run's accesses to memory, in order, make its features: the pairs of consecutive places it
//! touched (a field of the objects, a global, an answer; everything else is one place), with how
//! often. A world whose run has a pair no run had before joins the corpus; one with only a new count
//! of a pair joins while that pair has brought fewer than [`BUCKET_ENTRIES`]. From each world of the
//! corpus come its single-word changes: the words its run read (those the run of its parent did not
//! read first) and the call's words, each set to the words the native or the translation compares
//! with, those plus and minus 1, small numbers, an object or a word read beside it; a pointer the
//! call takes only to an object or 0. The newest and the oldest world that brought a new pair take
//! turns, those with new counts come after them; when every change is made, two of them at a time at
//! random. A world that stops on memory or a function it does not have gets it and runs again.

use crate::compare::one_line;
use crate::world::*;
use engine_core::mem::{accesses_of, Access};
use engine_core::units::crt::set_x87_control_word;
use engine_core::x87::{set_control_word, DEFAULT_CONTROL_WORD};
use engine_core::Engine;
use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::time::{Duration, Instant};

/// The executable's constants and globals (`.rdata`, `.data`, `.tls`): each word a place of its own.
const GLOBALS: Range<u32> = 0x00fd_f000..0x0127_4000;
/// How many corpus entries new counts of one pair may bring.
const BUCKET_ENTRIES: u32 = 3;
/// How often a world may grow before it is given up.
const GROWTH: usize = 120;
/// The worlds the corpus starts from.
const BASES: u32 = 4;
/// How many of a new world's words get the values around it, for the comparison.
const VARIATION_SLOTS: usize = 4;
/// How many single-word changes one turn tries.
const TURN: usize = 16;

pub fn stop_text(payload: &(dyn std::any::Any + Send)) -> String {
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|s| (*s).to_string()))
        .unwrap_or_else(|| "a stop with no message".to_string())
}

/// What a run of the translation did.
struct Run {
    /// The pairs of consecutive places it touched, each with its count's bucket.
    features: Vec<(u64, u64)>,
    /// The words of the world it read before it stored there, in order: address, bytes, value.
    reads: Vec<(u32, u8, u64)>,
}

/// The place an access touched, the same for the same field of another object; every place outside the objects, the
/// globals and the answers is one place, so that loops and stray addresses do not make features.
fn place(at: u32) -> u64 {
    if (ARENA..ARENA + OBJECTS * OBJECT_SPAN).contains(&at) {
        1 << 32 | u64::from((at - ARENA) % OBJECT_SPAN)
    } else if (ANSWERS..ANSWERS_END).contains(&at) {
        2 << 32 | u64::from(at - ANSWERS)
    } else if (TABLES..FUNCTIONS).contains(&at) {
        3 << 32 | u64::from((at - TABLES) % PAGE)
    } else if GLOBALS.contains(&at) {
        u64::from(at)
    } else {
        4 << 32
    }
}

fn bucket(n: u32) -> u64 {
    match n {
        0..=3 => u64::from(n),
        4..=7 => 4,
        8..=15 => 5,
        16..=31 => 6,
        _ => 7,
    }
}

/// Whether a run may set the word at `at` another way: one of the world's pages or answers, no constant, table or table
/// pointer.
fn changeable(w: &World, at: u32) -> bool {
    let arena = (ARENA..ARENA + OBJECTS * OBJECT_SPAN).contains(&at);
    (w.pages.contains(&(at & !(PAGE - 1))) || (ANSWERS..ANSWERS_END).contains(&at))
        && !RDATA.contains(&at)
        && !(TABLES..TABLES + OBJECTS * PAGE).contains(&at)
        && !(arena && (at - ARENA) % OBJECT_SPAN < 4)
}

fn digest(w: &World, accesses: &[Access]) -> Run {
    let mut pairs: HashMap<u64, u32> = HashMap::new();
    let mut before = 0u64;
    let mut stored = HashSet::new();
    let mut reads = Vec::new();
    for a in accesses {
        let here = place(a.at) << 5 | u64::from(a.bytes) << 1 | u64::from(a.store);
        *pairs
            .entry(before.wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ here)
            .or_default() += 1;
        before = here;
        if a.store {
            stored.extend(a.at..a.at.saturating_add(u32::from(a.bytes)));
        } else if stored.insert(a.at) && changeable(w, a.at) {
            reads.push((a.at, a.bytes, a.value));
        }
    }
    let mut features: Vec<(u64, u64)> = pairs
        .into_iter()
        .map(|(pair, n)| (pair, bucket(n)))
        .collect();
    features.sort_unstable();
    Run { features, reads }
}

fn named(text: &str, before: &str) -> Option<u32> {
    let at = text.split_once(before)?.1.get(..8)?;
    u32::from_str_radix(at, 16).ok()
}

/// Runs the translation in `w`, giving the world the pages and functions it stops at; or why it does not end.
fn run_world(ctx: &Ctx, w: &mut World) -> Result<Run, String> {
    for _ in 0..GROWTH {
        let mut e = Engine::new_untyped_from_kept_table();
        // A comparison starts with these, so its addresses are the ones found here.
        e.with_stack(8, |_, _| ());
        e.tls();
        set_x87_control_word(&mut e, DEFAULT_CONTROL_WORD);
        let args = build(&mut e, ctx, w);
        e.mem.limit_work(WORK);
        let (run, accesses) =
            accesses_of(|| catch_unwind(AssertUnwindSafe(|| e.call(ctx.addr, &args))));
        set_control_word(DEFAULT_CONTROL_WORD);
        let payload = match run {
            Ok(_) => return Ok(digest(w, &accesses)),
            Err(payload) => payload,
        };
        let text = stop_text(payload.as_ref());
        if let Some(at) = named(&text, "unmapped memory at ") {
            let page = at & !(PAGE - 1);
            if !may_hold(page) || !w.pages.insert(page) {
                return Err(text);
            }
        } else if let Some(at) = named(&text, "open function ") {
            if w.functions.contains(&at) || ctx.answers.contains(&at) {
                return Err(text);
            }
            w.functions.push(at);
        } else {
            return Err(text);
        }
    }
    Err(format!("still growing after {GROWTH} runs"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Arg(usize),
    Mem(u32, u8),
}

fn changed(w: &World, slot: Slot, v: u64) -> World {
    let mut w = w.clone();
    match slot {
        Slot::Arg(k) => w.args[k] = v as u32,
        Slot::Mem(at, n) => {
            w.mem.insert(at, (n, v));
        }
    }
    w
}

fn mask(bytes: u8) -> u64 {
    if bytes >= 8 {
        u64::MAX
    } else {
        (1u64 << (8 * u32::from(bytes))) - 1
    }
}

fn is_pointer(v: u64) -> bool {
    (u64::from(ARENA)..u64::from(ANSWERS_END)).contains(&v)
}

struct Entry {
    world: World,
    run: Run,
    /// The addresses its parent's run read.
    parent_reads: HashSet<u32>,
    reads_at: HashSet<u32>,
    children: Option<Vec<(Slot, u64)>>,
    next: usize,
    /// Whether it joined with a new pair, not only a pair's new count.
    new_pair: bool,
}

/// The values a word is tried with: the favoured ones, the words read beside it and objects.
fn values(
    ctx: &Ctx,
    reads: &[(u32, u8, u64)],
    bytes: u8,
    current: u64,
    k: Option<usize>,
) -> Vec<u64> {
    if bytes == 8 {
        return [0.0f64, 1.0, -1.0, 0.5]
            .iter()
            .map(|f| f.to_bits())
            .filter(|v| *v != current)
            .collect();
    }
    let near = match k {
        Some(k) => k.saturating_sub(2)..(k + 3).min(reads.len()),
        None => 0..0,
    };
    let copies = reads[near].iter().filter(|r| r.1 == bytes).map(|r| r.2);
    let objects = (0..4).map(|n| u64::from(object(n)));
    let mut out: Vec<u64> = Vec::new();
    for v in (ctx.favoured.iter().map(|v| u64::from(*v)))
        .chain(copies)
        .chain(objects)
    {
        let v = v & mask(bytes);
        if v != current && !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// A world's single-word changes: the words its run read first that its parent's did not, then the call's words, then
/// its other words.
fn singles(ctx: &Ctx, entry: &Entry) -> Vec<(Slot, u64)> {
    let reads = &entry.run.reads;
    let mut slots: Vec<(Slot, u64, Option<usize>)> = Vec::new();
    for (k, r) in reads.iter().enumerate() {
        if !entry.parent_reads.contains(&r.0) {
            slots.push((Slot::Mem(r.0, r.1), r.2, Some(k)));
        }
    }
    for (k, &a) in entry.world.args.iter().enumerate() {
        slots.push((Slot::Arg(k), u64::from(a), None));
    }
    for (k, r) in reads.iter().enumerate() {
        if entry.parent_reads.contains(&r.0) {
            slots.push((Slot::Mem(r.0, r.1), r.2, Some(k)));
        }
    }
    let mut out = Vec::new();
    for (slot, current, k) in slots {
        let choices: Vec<u64> = match slot {
            Slot::Arg(arg) if ctx.pointers.get(arg).copied().unwrap_or(false) => (0..4)
                .map(|n| u64::from(object(n)))
                .chain([0])
                .filter(|v| *v != current)
                .collect(),
            Slot::Arg(_) => values(ctx, reads, 4, current, k),
            Slot::Mem(_, n) => values(ctx, reads, n, current, k),
        };
        for v in choices {
            out.push((slot, v));
        }
    }
    out
}

/// A new world with one of its new words (then its others) at 0, -1 or 1: the values around it, for the comparison.
fn variations(w: &World, run: &Run, parent_reads: &HashSet<u32>) -> Vec<World> {
    let new = run.reads.iter().filter(|r| !parent_reads.contains(&r.0));
    let old = run.reads.iter().filter(|r| parent_reads.contains(&r.0));
    let mut out = Vec::new();
    for r in new
        .chain(old)
        .filter(|r| r.1 <= 4 && !is_pointer(r.2))
        .take(VARIATION_SLOTS)
    {
        for v in [0, u64::MAX, 1] {
            let v = v & mask(r.1);
            if v != r.2 {
                out.push(changed(w, Slot::Mem(r.0, r.1), v));
            }
        }
    }
    out
}

#[derive(Clone, Copy)]
pub struct Budget {
    pub runs: usize,
    pub time: Duration,
    pub compare: usize,
}

#[derive(Default)]
pub struct Search {
    corpus: Vec<Entry>,
    /// The pairs seen, and the pairs with each count's bucket.
    pairs: HashSet<u64>,
    buckets: HashSet<(u64, u64)>,
    /// How many corpus entries joined by a new count of each pair.
    bucket_entries: HashMap<u64, u32>,
    runs: usize,
    last_new: usize,
    stopped: usize,
    first_stop: Option<String>,
    /// Why it ended.
    end: &'static str,
}

impl Search {
    /// Whether `run` brought a new pair (`Some(true)`), only new counts of pairs that have brought few entries
    /// (`Some(false)`), or nothing new.
    fn novelty(&mut self, run: &Run) -> Option<bool> {
        let new_pair = run.features.iter().any(|(p, _)| !self.pairs.contains(p));
        let mut counted = Vec::new();
        for &(p, b) in &run.features {
            if self.buckets.insert((p, b))
                && self.pairs.contains(&p)
                && self.bucket_entries.get(&p).copied().unwrap_or(0) < BUCKET_ENTRIES
            {
                counted.push(p);
            }
        }
        self.pairs.extend(run.features.iter().map(|f| f.0));
        if new_pair {
            return Some(true);
        }
        if counted.is_empty() {
            return None;
        }
        for p in counted {
            *self.bucket_entries.entry(p).or_default() += 1;
        }
        Some(false)
    }

    /// Runs `w`; with a new pair, or a new count of a pair that has brought few entries, it joins the corpus.
    fn try_world(&mut self, ctx: &Ctx, mut w: World, parent: HashSet<u32>) {
        self.runs += 1;
        let run = match run_world(ctx, &mut w) {
            Ok(run) => run,
            Err(why) => {
                self.stopped += 1;
                self.first_stop.get_or_insert(why);
                return;
            }
        };
        let Some(new_pair) = self.novelty(&run) else {
            return;
        };
        self.last_new = self.runs;
        let reads_at = run.reads.iter().map(|r| r.0).collect();
        self.corpus.push(Entry {
            world: w,
            run,
            parent_reads: parent,
            reads_at,
            children: None,
            next: 0,
            new_pair,
        });
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        ((self.0 >> 16) % n.max(1) as u64) as usize
    }
}

/// The corpus entries of one kind with single changes left.
fn open_entries(corpus: &[Entry], new_pair: bool) -> Vec<usize> {
    (0..corpus.len())
        .filter(|&k| {
            let entry = &corpus[k];
            entry.new_pair == new_pair
                && entry.children.as_ref().is_none_or(|c| entry.next < c.len())
        })
        .collect()
}

/// Searches the translation's worlds until the run or time budget is spent; the entries that brought new pairs are
/// changed first.
pub fn search(ctx: &Ctx, budget: &Budget) -> Search {
    let started = Instant::now();
    let mut s = Search::default();
    let spent = |s: &Search| {
        if s.runs >= budget.runs {
            Some("run budget spent")
        } else if started.elapsed() >= budget.time {
            Some("time budget spent")
        } else {
            None
        }
    };
    for seed in 0..BASES {
        let w = base_world(ctx, seed);
        s.try_world(ctx, w, HashSet::new());
    }
    let mut random = Random(u64::from(mix(ctx.addr, 7)) | 1);
    let mut turn = 0usize;
    loop {
        if let Some(why) = spent(&s) {
            s.end = why;
            break;
        }
        if s.corpus.is_empty() {
            s.end = "no world ends";
            break;
        }
        turn += 1;
        let mut open = open_entries(&s.corpus, true);
        if open.is_empty() {
            open = open_entries(&s.corpus, false);
        }
        let pick = if turn % 2 == 0 {
            open.last()
        } else {
            open.first()
        };
        if let Some(&k) = pick {
            if s.corpus[k].children.is_none() {
                let children = singles(ctx, &s.corpus[k]);
                s.corpus[k].children = Some(children);
            }
            for _ in 0..TURN {
                let entry = &mut s.corpus[k];
                let Some(&(slot, v)) = entry.children.as_ref().and_then(|c| c.get(entry.next))
                else {
                    break;
                };
                entry.next += 1;
                let child = changed(&entry.world, slot, v);
                let parent = entry.reads_at.clone();
                s.try_world(ctx, child, parent);
                if spent(&s).is_some() {
                    break;
                }
            }
            continue;
        }
        // Every single change made: two at a time, at random, mostly in the entries that brought new pairs.
        if s.corpus
            .iter()
            .all(|e| e.children.as_ref().is_some_and(Vec::is_empty))
        {
            s.end = "nothing to change";
            break;
        }
        let by_pairs: Vec<usize> = (0..s.corpus.len())
            .filter(|&k| {
                s.corpus[k].new_pair && s.corpus[k].children.as_ref().is_some_and(|c| !c.is_empty())
            })
            .collect();
        let k = if !by_pairs.is_empty() && random.below(4) != 0 {
            by_pairs[random.below(by_pairs.len())]
        } else {
            random.below(s.corpus.len())
        };
        let entry = &s.corpus[k];
        let children = entry.children.as_deref().unwrap_or(&[]);
        if children.is_empty() {
            continue;
        }
        let (a, va) = children[random.below(children.len())];
        let (b, vb) = children[random.below(children.len())];
        let child = changed(&changed(&entry.world, a, va), b, vb);
        let parent = entry.reads_at.clone();
        s.try_world(ctx, child, parent);
    }
    s
}

/// Every `list.len() / n`th of `list`, at most `n`.
fn spread(list: Vec<usize>, n: usize) -> Vec<usize> {
    if list.len() <= n {
        list
    } else {
        (0..n).map(|i| list[i * list.len() / n]).collect()
    }
}

/// The worlds to compare, at most `budget.compare`: up to half of them corpus worlds, those that brought new pairs
/// first, spread over the search, then those with only new counts; the rest the values around them, in turns.
pub fn choose(ctx: &Ctx, s: &Search, budget: &Budget) -> Vec<World> {
    let limit = budget.compare.max(1);
    let half = limit.div_ceil(2);
    let by_pairs: Vec<usize> = (0..s.corpus.len())
        .filter(|&k| s.corpus[k].new_pair)
        .collect();
    let by_counts: Vec<usize> = (0..s.corpus.len())
        .filter(|&k| !s.corpus[k].new_pair)
        .collect();
    let mut picked = spread(by_pairs, half);
    let room = half - picked.len();
    picked.extend(spread(by_counts, room));
    picked.sort_unstable();
    let mut worlds: Vec<World> = picked.iter().map(|&k| s.corpus[k].world.clone()).collect();
    let mut around: Vec<VecDeque<World>> = (picked.iter())
        .map(|&k| {
            let e = &s.corpus[k];
            variations(&e.world, &e.run, &e.parent_reads).into()
        })
        .collect();
    while worlds.len() < limit && around.iter().any(|a| !a.is_empty()) {
        for list in &mut around {
            if worlds.len() >= limit {
                break;
            }
            if let Some(mut v) = list.pop_front() {
                if run_world(ctx, &mut v).is_ok() {
                    worlds.push(v);
                }
            }
        }
    }
    worlds
}

pub fn stats(s: &Search, compared: usize) -> String {
    let by_pairs = s.corpus.iter().filter(|e| e.new_pair).count();
    let mut text = format!(
        "{} runs, {} pairs, {} pair counts, corpus {} ({by_pairs} by new pairs), {compared} compared, last new at run {}, {} did not end, {}",
        s.runs,
        s.pairs.len(),
        s.buckets.len(),
        s.corpus.len(),
        s.last_new,
        s.stopped,
        s.end
    );
    if let Some(stop) = &s.first_stop {
        text += &format!(" (first stop: {})", one_line(stop, 200));
    }
    text
}
