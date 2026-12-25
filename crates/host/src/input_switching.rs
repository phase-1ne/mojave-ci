//! The fixes row "automatic input switching": its switch, which the typed `Controls::Poll` and
//! platform swap read (`engine_typed::bs_core::input_switching`), and the window's fresh keyboard
//! and mouse actions handed to it each frame ([`crate::Host::mouse`]). Nothing is registered: a
//! registration over either function would send its whole family by address for the run.

use engine::prelude::*;

pub const FIX: crate::fixes::Fix = crate::fixes::Fix {
    name: "automatic input switching",
    env: "NV_AUTO_INPUT_SWITCHING",
    addresses: &[],
    summary: "new keyboard, mouse or controller input selects those controls",
    install,
};

fn install(e: &mut Engine) {
    engine::engine_typed::bs_core::input_switching::install(e);
}
