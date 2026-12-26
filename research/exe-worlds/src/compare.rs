//! The hand-written function against its translation, in the worlds that go to the emulator: with
//! both comparisons equal, the hand-written function did what the original did.

use crate::world::{build, Ctx, World};
use engine_core::abi::AbiFn;
use engine_core::typed::diff::{Diff, Difference, Found, Input, Report};
use engine_core::typed::leaf::LEAVES;
use engine_core::typed::shared::SHARED;
use engine_typed::FAMILIES;
use std::rc::Rc;

pub const KEEP_TEXT: usize = 900;

pub fn one_line(text: &str, keep: usize) -> String {
    let flat: String = text
        .chars()
        .map(|c| if c == '\n' || c == '\t' { ' ' } else { c })
        .collect();
    flat.chars().take(keep).collect()
}

fn describe(w: &World) -> String {
    let set: Vec<String> = (w.mem.iter())
        .map(|(at, (n, v))| format!("[{at:08x}]={v:0width$x}", width = 2 * usize::from(*n)))
        .collect();
    format!(
        "seed {}, words {:08x?}, set {}",
        w.seed,
        w.args,
        set.join(" ")
    )
}

pub enum Outcome {
    Equal(String),
    Differs(String),
    Unusable(String),
}

pub fn judge(report: &Report, worlds: &[World]) -> Outcome {
    if report.runs == 0 {
        return Outcome::Unusable("nothing ran".into());
    }
    if report.found == 0 {
        return Outcome::Equal(format!("{} runs", report.runs));
    }
    let real = report
        .first
        .iter()
        .find(|d| !matches!(d.what, Found::StoppedAlike { .. }));
    let world = |d: &Difference| {
        worlds
            .get(d.case.word(0) as usize)
            .map_or_else(String::new, describe)
    };
    match real {
        None if report.found <= report.stopped => Outcome::Equal(format!(
            "{} runs, {} stopped alike",
            report.runs, report.stopped
        )),
        None => Outcome::Differs(format!(
            "{} of {} runs differ, the kept ones stopped alike: {}",
            report.found,
            report.runs,
            one_line(&report.first[0].to_string(), KEEP_TEXT)
        )),
        Some(d) => Outcome::Differs(format!(
            "{} of {} runs differ: {} | world {}",
            report.found,
            report.runs,
            one_line(&d.to_string(), KEEP_TEXT),
            world(d)
        )),
    }
}

/// The diff harness's inputs are `'static`, as its tests' rows are; a run makes one list per function and ends.
fn leak<T>(v: Vec<T>) -> &'static [T] {
    Vec::leak(v)
}

/// The native against its translation in each of `worlds`.
pub fn compare_worlds(native: (u32, AbiFn), ctx: Rc<Ctx>, worlds: Rc<Vec<World>>) -> Report {
    let indices = leak((0..worlds.len() as u32).collect());
    FAMILIES
        .iter()
        .copied()
        .chain([&LEAVES, &SHARED])
        .fold(Diff::new(native), |diff, family| {
            diff.family_with_doubles(family)
        })
        .compares_calls_to_stand_ins()
        .max_calls(100_000)
        .inputs(&[Input::Of(indices)])
        .setup(move |e, case| build(e, &ctx, &worlds[case.word(0) as usize]))
        .run()
}
