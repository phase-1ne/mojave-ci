//! exe-worlds: makes up worlds for the game's functions, and writes down what the translation does
//! in them, for run.py beside it to run the original program in the same ones.
//!
//! ```text
//! exe-worlds <out> (--families <name,...> | --only <address,...>) [--shard i/n]
//!            [--seconds S] [--worlds N] [--jobs N] [--timeout S]
//! ```
//!
//! It needs no copy of the game. A world is a seed (every word of memory that nobody set is a
//! function of it and the word's address: mostly 0, a small number, an object, sometimes a float or
//! any bits), the call's words, and the words set on top of that. The objects start with a table of
//! made-up functions; those and the callees the hand-written function's source names answer made-up
//! words, one per call. Leaves and shared helpers run as themselves.
//!
//! For each function the search (`search.rs`) runs the translation alone, for `--seconds` (20). Of
//! the worlds it finds, up to `--worlds` (32) go into `<out>/worlds.tsv`, and the hand-written
//! function is compared with the translation in the same ones. `<out>/functions.tsv` gets a line per
//! function: address, family, name, `equal`, `differs` or `unusable`, how its callees ran, seconds,
//! what the search came to and the first difference or the reason.
//!
//! A run that is ended goes on where it was when it starts again with the same `<out>`. A function
//! that never comes back makes the comparison's watchdog end the process: the program runs itself
//! again then, and writes a function down as unusable when it did that alone.

mod compare;
mod resume;
mod search;
mod source;
mod world;

use compare::{compare_worlds, judge, one_line, Outcome, KEEP_TEXT};
use engine as _;
use engine_core::abi::AbiFn;
use engine_typed::FAMILIES;
use resume::{drop_half_line, keep_functions};
use search::{choose, search, stats, stop_text, Budget};
use source::{source_of, INDEX};
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::io::Write as _;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::rc::Rc;
use std::sync::{mpsc, Mutex};
use std::time::{Duration, Instant};
use world::{ctx_of, record, Ctx};

/// The status the comparison's watchdog ends the process with.
const WATCHDOG_STATUS: i32 = 101;
/// Set in the process that does the work.
const WORKER: &str = "EXE_WORLDS_WORKER";

struct Options {
    out: PathBuf,
    families: Vec<String>,
    only: Vec<u32>,
    shard: (usize, usize),
    budget: Budget,
    jobs: usize,
    timeout: Duration,
}

fn usage(why: &str) -> ! {
    let families: Vec<&str> = FAMILIES.iter().map(|family| family.name).collect();
    eprintln!(
        "{why}\nusage: exe-worlds <out> (--families <name,...> | --only <address,...>) [--shard i/n] \
         [--seconds S] [--worlds N] [--jobs N] [--timeout S]\nfamilies: {}",
        families.join(",")
    );
    std::process::exit(2)
}

fn options() -> Options {
    let mut out = None;
    let mut o = Options {
        out: PathBuf::new(),
        families: Vec::new(),
        only: Vec::new(),
        shard: (0, 1),
        budget: Budget {
            runs: 100_000,
            time: Duration::from_secs(20),
            compare: 32,
        },
        jobs: std::thread::available_parallelism().map_or(2, usize::from),
        timeout: Duration::from_secs(240),
    };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        if !arg.starts_with("--") {
            if out.replace(PathBuf::from(arg)).is_some() {
                usage("more than one <out>");
            }
            continue;
        }
        let value = args
            .next()
            .unwrap_or_else(|| usage(&format!("{arg} needs a value")));
        let bad = || -> ! { usage(&format!("{arg} {value}: not understood")) };
        let number = || value.parse::<usize>().unwrap_or_else(|_| bad());
        let list = || value.split(',').map(|v| v.trim().to_string());
        match arg.as_str() {
            "--families" => o.families = list().collect(),
            "--only" => {
                o.only = list()
                    .map(|v| u32::from_str_radix(v.trim_start_matches("0x"), 16))
                    .collect::<Result<_, _>>()
                    .unwrap_or_else(|_| bad());
            }
            "--shard" => {
                o.shard = (value.split_once('/'))
                    .and_then(|(i, n)| Some((i.parse().ok()?, n.parse().ok()?)))
                    .filter(|(i, n)| i < n)
                    .unwrap_or_else(|| bad());
            }
            "--seconds" => o.budget.time = Duration::from_secs(number() as u64),
            "--worlds" => o.budget.compare = number().max(1),
            "--jobs" => o.jobs = number().max(1),
            "--timeout" => o.timeout = Duration::from_secs(number() as u64),
            _ => usage(&format!("{arg}: no such option")),
        }
    }
    if let Some(name) = (o.families.iter()).find(|name| FAMILIES.iter().all(|f| f.name != **name)) {
        usage(&format!("no family {name}"));
    }
    if o.families.is_empty() == o.only.is_empty() {
        usage("name --families or --only");
    }
    o.out = out.unwrap_or_else(|| usage("no <out>"));
    o
}

struct Job {
    addr: u32,
    native: AbiFn,
    family: &'static str,
}

/// The functions asked for, by address.
fn selected(o: &Options) -> Vec<Job> {
    let mut jobs = Vec::new();
    for family in FAMILIES.iter() {
        for (addr, native) in (family.funcs)() {
            if o.only.contains(&addr) || o.families.iter().any(|name| name == family.name) {
                jobs.push(Job {
                    addr,
                    native,
                    family: family.name,
                });
            }
        }
    }
    jobs.sort_by_key(|job| job.addr);
    jobs.dedup_by_key(|job| job.addr);
    let (i, n) = o.shard;
    jobs.into_iter().skip(i).step_by(n).collect()
}

/// On a thread of its own with a deep stack (a made-up tree can send a function a few thousand calls
/// deep into itself), within `timeout`.
fn in_thread<T: Send + 'static>(
    timeout: Duration,
    f: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    let (send, receive) = mpsc::channel();
    let spawned = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || {
            let run = catch_unwind(AssertUnwindSafe(f));
            let _ = send.send(run.map_err(|stop| stop_text(stop.as_ref())));
        });
    if let Err(why) = spawned {
        return Err(format!("no thread: {why}"));
    }
    match receive.recv_timeout(timeout) {
        Ok(result) => result,
        Err(_) => Err(format!("still running after {}s", timeout.as_secs())),
    }
}

/// What one way of running the callees came to: the lines for the worlds file, how the hand-written
/// function compares (None when no world ends), and the search's numbers.
struct Found {
    worlds: String,
    outcome: Option<Outcome>,
    stats: String,
}

fn find(addr: u32, native: AbiFn, ctx: Ctx, budget: Budget) -> Found {
    let s = search(&ctx, &budget);
    let worlds = choose(&ctx, &s, &budget);
    let stats = stats(&s, worlds.len());
    if worlds.is_empty() {
        return Found {
            worlds: String::new(),
            outcome: None,
            stats,
        };
    }
    let text = record(&ctx, &worlds);
    let worlds = Rc::new(worlds);
    let report = compare_worlds((addr, native), Rc::new(ctx), Rc::clone(&worlds));
    Found {
        worlds: text,
        outcome: Some(judge(&report, &worlds)),
        stats,
    }
}

/// The lines of one function for the worlds file and for the functions file: its callees made up
/// first, then running as themselves when no world ends that way.
fn run_function(job: &Job, budget: Budget, timeout: Duration) -> (String, String) {
    let started = Instant::now();
    let (addr, native) = (job.addr, job.native);
    let source = source_of(&INDEX.native, addr);
    let translation = source_of(&INDEX.translation, addr);
    let mut tried = Vec::new();
    let mut found = None;
    for (stand_ins, mode) in [(true, "stand-ins"), (false, "real-callees")] {
        let ctx = ctx_of(addr, &source, &translation, stand_ins);
        match in_thread(timeout, move || find(addr, native, ctx, budget)) {
            Ok(Found {
                worlds,
                outcome: Some(outcome),
                stats,
            }) => {
                found = Some((worlds, outcome, mode, stats));
                break;
            }
            Ok(Found { stats, .. }) => tried.push(format!("{mode}: {stats}")),
            Err(why) => {
                tried.push(format!("{mode}: {}", one_line(&why, 300)));
                if why.starts_with("still running") {
                    break;
                }
            }
        }
    }
    let (worlds, status, mode, detail) = match found {
        Some((worlds, outcome, mode, stats)) => {
            let (status, detail) = match outcome {
                Outcome::Equal(d) => ("equal", d),
                Outcome::Differs(d) => ("differs", d),
                Outcome::Unusable(d) => ("unusable", d),
            };
            (worlds, status, mode, format!("{stats}; {detail}"))
        }
        None => (String::new(), "unusable", "-", tried.join(" | ")),
    };
    let line = format!(
        "{addr:08x}\t{}\t{}\t{status}\t{mode}\t{:.1}\t{}\n",
        job.family,
        source.name,
        started.elapsed().as_secs_f64(),
        one_line(&detail, 2 * KEEP_TEXT)
    );
    (worlds, line)
}

fn append(path: &Path, text: &str) {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .and_then(|mut file| file.write_all(text.as_bytes()))
        .unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

/// How often each address starts a line of the file.
fn addresses_in(path: &Path) -> BTreeMap<u32, u32> {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let mut out = BTreeMap::new();
    for at in (text.lines()).filter_map(|l| u32::from_str_radix(l.get(..8)?, 16).ok()) {
        *out.entry(at).or_default() += 1;
    }
    out
}

/// Runs the functions that `<out>` has no line of: those never started first, then one at a time
/// those that were under way when a process ended.
fn work(o: &Options) {
    std::panic::set_hook(Box::new(|_| {})); // a world that stops is no news
    let functions = o.out.join("functions.tsv");
    let worlds = o.out.join("worlds.tsv");
    let started = o.out.join("started.tsv");
    drop_half_line(&functions);
    drop_half_line(&started);
    let starts = addresses_in(&started);
    let mut done: HashSet<u32> = addresses_in(&functions).into_keys().collect();
    // A function's worlds are written before its line here: without one, the attempt was cut short.
    keep_functions(&worlds, &done);
    for (at, _) in starts.iter().filter(|(_, n)| **n >= 2) {
        if done.insert(*at) {
            let why = "the process ended twice while it ran (a loop past the watchdog)";
            append(
                &functions,
                &format!("{at:08x}\t-\t-\tunusable\t-\t0\t{why}\n"),
            );
        }
    }
    let (again, new): (VecDeque<Job>, VecDeque<Job>) = (selected(o).into_iter())
        .filter(|job| !done.contains(&job.addr))
        .partition(|job| starts.contains_key(&job.addr));
    eprintln!("{} functions to run", new.len() + again.len());
    let files = Mutex::new(());
    for (jobs, todo) in [(o.jobs, new), (1, again)] {
        let todo = Mutex::new(todo);
        std::thread::scope(|scope| {
            for _ in 0..jobs {
                scope.spawn(|| loop {
                    let Some(job) = todo.lock().unwrap().pop_front() else {
                        break;
                    };
                    {
                        let _one = files.lock().unwrap();
                        append(&started, &format!("{:08x}\n", job.addr));
                    }
                    let (text, line) = run_function(&job, o.budget, o.timeout);
                    let _one = files.lock().unwrap();
                    append(&worlds, &text);
                    append(&functions, &line);
                });
            }
        });
    }
}

fn main() {
    let o = options();
    if std::env::var_os(WORKER).is_some() {
        work(&o);
        // Not past a thread that never came back.
        std::process::exit(0);
    }
    std::fs::create_dir_all(&o.out).unwrap_or_else(|why| panic!("{}: {why}", o.out.display()));
    let program = std::env::current_exe().expect("this program has a path");
    let started = || {
        addresses_in(&o.out.join("started.tsv"))
            .into_values()
            .sum::<u32>()
    };
    loop {
        let before = started();
        let status = Command::new(&program)
            .args(std::env::args_os().skip(1))
            .env(WORKER, "1")
            .status()
            .expect("this program runs again");
        // A panic has the same status, but one before any function starts would only come again.
        if status.code() != Some(WATCHDOG_STATUS) || started() == before {
            std::process::exit(status.code().unwrap_or(1));
        }
    }
}
