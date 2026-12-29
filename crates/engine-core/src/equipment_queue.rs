//! Scope a queue traversal to the engine running it. EquipObject can call back
//! into the same process (e.g. through a Pip-Boy refresh) before the current
//! entry is removed. Only the outer traversal should consume that queue.

use crate::Engine;
use std::cell::RefCell;
use std::rc::Rc;

#[derive(Default)]
struct Enabled;

/// Share the setting with worker engines, not the active call stack.
pub fn enable(e: &mut Engine) {
    e.ext_free::<Enabled>();
}

#[derive(Default, Clone)]
struct Active(Rc<RefCell<Vec<u32>>>);

/// Own the stack handle, not a borrow across calls into the game.
pub struct Resolution(Option<Active>);

impl Drop for Resolution {
    fn drop(&mut self) {
        if let Some(active) = &self.0 {
            active.0.borrow_mut().pop();
        }
    }
}

/// `None` means this process already has a traversal on the call stack.
pub fn enter(e: &mut Engine, process: u32) -> Option<Resolution> {
    if e.ext_get::<Enabled>().is_none() {
        return Some(Resolution(None));
    }
    let active = e.ext::<Active>();
    let mut stack = active.0.borrow_mut();
    if stack.contains(&process) {
        return None;
    }
    stack.push(process);
    Some(Resolution(Some(active.clone())))
}
