//! The settings and pointers the game reads through a small function. The game calls that function for
//! each read, and plugins replace it, so each of these makes the call: a Rust call while the function's
//! family is direct, the replacement otherwise.

use engine_core::typed::leaf;
use engine_core::{typed_call, Engine, Ptr};

use crate::game_update::readers;
use crate::multibound::getters;

/// Where an integer setting's value is (`0043d4d0`).
#[inline]
pub(crate) fn integer_at(e: &mut Engine, setting: u32) -> u32 {
    typed_call!(
        crate::multibound::FAMILY,
        0x0043_d4d0,
        getters::setting_value(e, Ptr::new(setting))
    )
}

/// Where a float setting's value is (`00403e20`).
#[inline]
pub(crate) fn float_at(e: &mut Engine, setting: u32) -> u32 {
    typed_call!(
        crate::game_update::FAMILY,
        0x0040_3e20,
        readers::setting_float(e, setting)
    )
}

/// Where a byte setting's value is (`00408d60`).
#[inline]
pub(crate) fn byte_at(e: &mut Engine, setting: u32) -> u32 {
    typed_call!(
        crate::game_update::FAMILY,
        0x0040_8d60,
        readers::setting_byte(e, setting)
    )
}

/// An integer setting's value.
#[inline]
pub(crate) fn integer(e: &mut Engine, setting: u32) -> u32 {
    let at = integer_at(e, setting);
    e.mem.u32(at)
}

/// A float setting's value, as its bits.
#[inline]
pub(crate) fn float_bits(e: &mut Engine, setting: u32) -> u32 {
    let at = float_at(e, setting);
    e.mem.u32(at)
}

/// A float setting's value.
#[inline]
pub(crate) fn float(e: &mut Engine, setting: u32) -> f32 {
    let at = float_at(e, setting);
    e.mem.f32(at)
}

/// A byte setting's value.
#[inline]
pub(crate) fn byte(e: &mut Engine, setting: u32) -> u8 {
    let at = byte_at(e, setting);
    e.mem.u8(at)
}

/// The word at `at` (`00559450`): the pointer a smart pointer or a list node holds.
#[inline]
pub(crate) fn first_word(e: &mut Engine, at: u32) -> u32 {
    typed_call!(leaf::FAMILY, 0x0055_9450, leaf::word_at_0(e, at))
}
