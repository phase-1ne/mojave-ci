//! A switch kept by run (the kernel table's address, `KernelRef::id`), the same in every thread's
//! engine context: how a fixes row reaches a typed function without a registration over it.

use engine_core::Engine;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Mutex;

/// A fixes row's switch, off in every run until it is set.
pub struct RunFlag {
    /// Whether any run has the row on: the one check while none has.
    any: AtomicBool,
    /// The runs with the row on.
    runs: Mutex<Vec<usize>>,
}

impl RunFlag {
    #[allow(clippy::new_without_default)]
    pub const fn new() -> RunFlag {
        RunFlag {
            any: AtomicBool::new(false),
            runs: Mutex::new(Vec::new()),
        }
    }

    /// Turns the row on or off for `e`'s run.
    pub fn set(&self, e: &Engine, on: bool) {
        let id = e.kernel.id();
        let mut runs = self.runs.lock().unwrap_or_else(|p| p.into_inner());
        runs.retain(|r| *r != id);
        if on {
            runs.push(id);
        }
        self.any.store(!runs.is_empty(), Relaxed);
    }

    /// Whether any run has the row on.
    pub fn any(&self) -> bool {
        self.any.load(Relaxed)
    }

    /// Whether the row is on for `e`'s run.
    pub fn on(&self, e: &Engine) -> bool {
        self.any()
            && self
                .runs
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .contains(&e.kernel.id())
    }
}
