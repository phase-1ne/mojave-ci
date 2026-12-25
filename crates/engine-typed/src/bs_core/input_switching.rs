//! Automatic switching between the controller and the keyboard and mouse (the fixes row "automatic
//! input switching", `bAutoInputSwitching` in Fallout.ini's `[nv-rs Fixes]` or `[Controls]`,
//! `NV_AUTO_INPUT_SWITCHING`; on in the fixes preset, off in vanilla).
//!
//! **The original.** With a pad connected and the Settings menu's "360 Controller" on
//! (`bDisable360Controller` off), the game reads only the pad: `Controls::Poll` (`00a23010`,
//! [`controls_poll`](super::xcontrols::controls_poll)) sets the "pad connected" byte (`011f35c8`),
//! and the platform swap (`004b71d0`, [`platform_swap`](crate::game_update::readers::platform_swap))
//! answers true, from which the menus show the pad's prompts and selection. The keyboard and mouse
//! come back only when the pad is unplugged or the setting turned off.
//!
//! **The row.** A fresh keyboard or mouse action (a new press, a cursor or wheel move: the host's
//! [`keyboard_mouse_activity`] each frame there is one) selects the keyboard and mouse: the poll
//! leaves the pad unconnected and the platform swap answers false. The pad is still read each
//! poll, and a fresh pad action (a new button, a stick past XInput's dead zone, a trigger past its
//! threshold: [`pad_action`]) selects it again in the same poll. Held inputs and stick drift
//! select nothing. The game's setting is never written, so a save keeps the player's own.
//!
//! **The prompts.** The menus' button prompts (the interface's `&xenon;`, `&xbox;` and
//! `_Has360Controller` values, each open menu's `DoControllerSwitch`, the start menu's) are set
//! by `00719630`, which the exe calls on a pad plugged in or out (`InterfaceManager::Idle`) and on
//! the 360 setting's change. When the row's selection has changed the platform swap's answer since
//! the prompts were last set, `Idle` calls it the same way ([`prompts_stale`]): at most once an
//! `Idle`, and only for a change of the answer (none for a player without a pad).
//!
//! The selection sits in the two typed functions, so nothing is registered over them (which would
//! send their whole families by address for the run). With a family off (`NV_TYPED`) its
//! translated function runs as the exe's: with `game_update` off the menus keep the pad's prompts,
//! with `bs_core` off the pad is never selected again by a pad action, with `interface` off the
//! prompts are set again only as the exe sets them.
//!
//! With the row off, the platform swap, a poll with the pad connected, `00719630` and `Idle` each
//! read one word.

use crate::run_flag::RunFlag;
use engine_core::prelude::*;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// The game's pad state (`XINPUT_STATE`, 16 bytes) and last poll's copy.
const PAD_STATE: u32 = 0x011f_35a8;
const PAD_LAST: u32 = 0x011f_35b8;
/// XInput's left and right stick dead zones and its trigger threshold.
const LEFT_DEAD_ZONE: i16 = 7849;
const RIGHT_DEAD_ZONE: i16 = 8689;
const TRIGGER_THRESHOLD: u8 = 30;

/// The row's switch.
pub static ROW: RunFlag = RunFlag::new();

/// The run that has had the keyboard and mouse selected (its kernel's id, the low two bits free)
/// with [`KEYBOARD_MOUSE`] and [`SHOWN`]; 0 for none. Only a run with the row on sets it, so with
/// the row off every read finds 0, and the hot readers take no lock.
static STATE: AtomicUsize = AtomicUsize::new(0);
/// The keyboard and mouse are selected.
const KEYBOARD_MOUSE: usize = 1;
/// The platform swap's answer when the prompts were last set (`00719630`).
const SHOWN: usize = 2;
const FLAGS: usize = KEYBOARD_MOUSE | SHOWN;

/// The state's flags when it is `e`'s run's, else `None`.
fn flags(e: &Engine) -> Option<usize> {
    let state = STATE.load(Relaxed);
    (state & !FLAGS == e.kernel.id()).then_some(state & FLAGS)
}

fn set_flags(e: &Engine, flags: usize) {
    STATE.store(e.kernel.id() | flags, Relaxed);
}

/// Turns the row on for `e`'s run, with the pad selected.
pub fn install(e: &Engine) {
    debug_assert_eq!(e.kernel.id() & FLAGS, 0);
    ROW.set(e, true);
    if flags(e).is_some() {
        STATE.store(0, Relaxed);
    }
}

/// A fresh keyboard or mouse action in `e`'s run: with the row on, the keyboard and mouse are
/// selected. On the first, the prompts are as the exe's own answer set them.
pub fn keyboard_mouse_activity(e: &Engine) {
    if !ROW.on(e) {
        return;
    }
    let shown = flags(e).map_or_else(
        || {
            if crate::game_update::readers::platform_swap_unswitched(e) {
                SHOWN
            } else {
                0
            }
        },
        |flags| flags & SHOWN,
    );
    set_flags(e, KEYBOARD_MOUSE | shown);
}

/// Whether the keyboard and mouse are selected in `e`'s run.
pub fn keyboard_mouse_selected(e: &Engine) -> bool {
    flags(e).is_some_and(|flags| flags & KEYBOARD_MOUSE != 0)
}

/// `00719630` set the prompts for the platform swap's answer `answer`.
pub(crate) fn prompts_refreshed(e: &Engine, answer: bool) {
    if let Some(flags) = flags(e) {
        set_flags(e, (flags & KEYBOARD_MOUSE) | if answer { SHOWN } else { 0 });
    }
}

/// `InterfaceManager::Idle`, after its own refresh on a pad plugged in or out: whether the
/// platform swap's answer now differs from the one the prompts were set for, so it sets them again
/// (`00719630`). The answer is taken as set, so a second ask in the same `Idle` gives false.
pub(crate) fn prompts_stale(e: &Engine) -> bool {
    let Some(flags) = flags(e) else {
        return false;
    };
    let answer =
        flags & KEYBOARD_MOUSE == 0 && crate::game_update::readers::platform_swap_unswitched(e);
    if answer == (flags & SHOWN != 0) {
        return false;
    }
    prompts_refreshed(e, answer);
    true
}

/// Whether the poll keeps the connected pad: always, unless the keyboard and mouse are selected;
/// then only on a fresh pad action since the last poll, which selects the pad again.
pub(crate) fn pad_selected(e: &Engine) -> bool {
    if !keyboard_mouse_selected(e) {
        return true;
    }
    if !pad_action(pad(e, PAD_LAST), pad(e, PAD_STATE)) {
        return false;
    }
    if let Some(flags) = flags(e) {
        set_flags(e, flags & SHOWN);
    }
    true
}

/// A pad's `XINPUT_GAMEPAD` (after the packet number): buttons, triggers, sticks.
#[derive(Clone, Copy, Default, Debug)]
pub struct Pad {
    pub buttons: u16,
    pub left_trigger: u8,
    pub right_trigger: u8,
    pub thumbs: [i16; 4],
}

fn pad(e: &Engine, at: u32) -> Pad {
    Pad {
        buttons: e.mem.u16(at + 4),
        left_trigger: e.mem.u8(at + 6),
        right_trigger: e.mem.u8(at + 7),
        thumbs: [0, 1, 2, 3].map(|i| e.mem.i16(at + 8 + 2 * i)),
    }
}

/// Whether `now` holds a fresh action over `before`: a newly pressed button, a stick crossing into
/// its dead zone's outside, or a trigger crossing its threshold. A new packet alone is none (stick
/// drift makes one every poll).
pub fn pad_action(before: Pad, now: Pad) -> bool {
    let crossed = |old: i16, new: i16, dead: i16| {
        (old <= dead && new > dead) || (old >= -dead && new < -dead)
    };
    let pulled = |old: u8, new: u8| old <= TRIGGER_THRESHOLD && new > TRIGGER_THRESHOLD;
    let dead = [
        LEFT_DEAD_ZONE,
        LEFT_DEAD_ZONE,
        RIGHT_DEAD_ZONE,
        RIGHT_DEAD_ZONE,
    ];
    now.buttons & !before.buttons != 0
        || (0..4).any(|i| crossed(before.thumbs[i], now.thumbs[i], dead[i]))
        || pulled(before.left_trigger, now.left_trigger)
        || pulled(before.right_trigger, now.right_trigger)
}
