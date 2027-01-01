//! The small game functions that plugins replace most often (a null check added or changed in the word,
//! setting and grid getters) are reached from typed code: a stand-in registered over each, as a plugin's
//! code cave is, gets the words that the original's caller hands it, as often and in the order the
//! original calls it, and its answer is what the caller goes on with. Each caller also runs untouched,
//! so the direct path answers as before.
use crate::{ai, animation, crt, dispatch, forms, game_update, multibound, scene};
use engine_core::abi::{Ret, RetVal};
use engine_core::typed::leaf;
use engine_core::{args, Engine};

/// Where the stand-in keeps what it is called with: how often, the answer it gives, then each `this`.
const SEEN: u32 = 0x0200_0000;
const ANSWER: u32 = SEEN + 4;
const WORDS: u32 = SEEN + 8;

fn engine(globals: &[u32]) -> Engine {
    let mut e = Engine::new_untyped_for_test();
    e.typed_apply_for_test(
        &[
            &leaf::LEAVES,
            &ai::AI,
            &animation::ANIMATION,
            &crt::CRT,
            &dispatch::DISPATCH,
            &forms::FORMS,
            &game_update::GAME_UPDATE,
            &multibound::MULTIBOUND,
            &scene::SCENE,
        ],
        "",
    );
    e.map(SEEN, 0x1000);
    for global in globals {
        let page = global & !0xfff;
        if !e.mem.is_mapped(page) {
            e.map(page, 0x1000);
        }
    }
    e
}

/// Puts the stand-in over `callee`; it answers `answer`.
fn replace(e: &mut Engine, callee: u32, answer: u32) {
    e.mem.set_u32(ANSWER, answer);
    e.register(callee, |e, a| {
        let calls = e.mem.u32(SEEN);
        e.mem.set_u32(SEEN, calls + 1);
        e.mem.set_u32(WORDS + 4 * calls, a[0]);
        e.mem.u32(ANSWER).into_ret()
    });
}

/// What the stand-in was called with since the last time this was asked.
fn seen(e: &mut Engine) -> Vec<u32> {
    let calls = e.mem.u32(SEEN);
    e.mem.set_u32(SEEN, 0);
    (0..calls).map(|i| e.mem.u32(WORDS + 4 * i)).collect()
}

/// A word that holds `value`.
fn cell(e: &mut Engine, value: u32) -> u32 {
    let at = e.mem.alloc(4);
    e.mem.set_u32(at, value);
    at
}

#[test]
fn a_replaced_integer_setting_getter_is_reached() {
    const LOADED_CELLS: u32 = 0x011c_3c90;
    let mut e = engine(&[LOADED_CELLS]);
    e.mem.set_u32(LOADED_CELLS + 4, 5);
    let count = |e: &mut Engine| e.call(0x0045_3980, &args![0u32]).u32();
    assert_eq!(count(&mut e), 5);
    let nine = cell(&mut e, 9);
    replace(&mut e, 0x0043_d4d0, nine);
    assert_eq!(count(&mut e), 9);
    assert_eq!(seen(&mut e), [LOADED_CELLS]);
}

/// Two of the four karma thresholds are asked for, the second by the first's answer.
#[test]
fn a_replaced_float_setting_getter_is_reached() {
    const EVIL: u32 = 0x011c_5144;
    const VERY_EVIL: u32 = 0x011c_4f64;
    const GOOD: u32 = 0x011c_4e54;
    const VERY_GOOD: u32 = 0x011c_5090;
    let mut e = engine(&[EVIL, VERY_EVIL, GOOD]);
    for (setting, value) in [
        (EVIL, -250.0f32),
        (VERY_EVIL, -750.0),
        (GOOD, 250.0),
        (VERY_GOOD, 750.0),
    ] {
        e.mem.set_u32(setting + 4, value.to_bits());
    }
    let alignment = |e: &mut Engine| e.call(0x0047_e040, &args![-500.0f32]).i32();
    assert_eq!(alignment(&mut e), 2);
    let low = cell(&mut e, (-1000.0f32).to_bits());
    replace(&mut e, 0x0040_3e20, low);
    assert_eq!(alignment(&mut e), 3);
    assert_eq!(seen(&mut e), [EVIL, GOOD, VERY_GOOD]);
}

/// The address that the getter answers is read in one caller and written in the other.
#[test]
fn a_replaced_byte_setting_getter_is_reached() {
    const TREES: u32 = 0x011d_5ce8;
    const RAGDOLL: u32 = 0x0126_7c24;
    let mut e = engine(&[TREES, RAGDOLL]);
    e.mem.set_u8(TREES + 4, 1);
    let trees = |e: &mut Engine| e.call(0x0051_d740, &args![]).u32() & 0xff;
    assert_eq!(trees(&mut e), 1);
    e.call(0x0045_6c90, &args![6u32]);
    assert_eq!(e.mem.u8(RAGDOLL + 4), 6);
    let other = cell(&mut e, 0);
    replace(&mut e, 0x0040_8d60, other);
    assert_eq!(trees(&mut e), 0);
    e.call(0x0045_6c90, &args![7u32]);
    assert_eq!((e.mem.u8(other), e.mem.u8(RAGDOLL + 4)), (7, 6));
    assert_eq!(seen(&mut e), [TREES, RAGDOLL]);
}

/// The pointer getters: one word of an object, of a global, and the ones that ask twice.
#[test]
fn a_replaced_word_getter_is_reached() {
    const WORLD_ROOT: u32 = 0x011d_eb7c;
    let mut e = engine(&[WORLD_ROOT]);
    let object = e.mem.alloc(0x700);
    for at in (0..0x700).step_by(4) {
        e.mem.set_u32(object + at, 0);
    }
    e.mem.set_u32(WORLD_ROOT, 0x0aaa_0000);
    e.mem.set_u32(object + 0xe4, 0x0aaa_0001);
    e.mem.set_u32(object + 0x138, 0x0aaa_0002);
    e.mem.set_u32(object + 0x434, 0x0aaa_0003);
    e.mem.set_u32(object + 0x694, 0x0aaa_0004);
    let cases = [
        (0x0045_c670, 0x0aaa_0000, vec![WORLD_ROOT]),
        (0x008d_83e0, 0x0aaa_0001, vec![object + 0xe4]),
        (0x008d_8480, 0x0aaa_0002, vec![object + 0x138]),
        (0x0093_1580, 0x0aaa_0003, vec![object + 0x434]),
        (
            0x0095_0b60,
            0x0aaa_0004,
            vec![object + 0x694, object + 0x694],
        ),
    ];
    for (caller, original, _) in &cases {
        assert_eq!(e.call(*caller, &args![object]).u32(), *original);
    }
    replace(&mut e, 0x0055_9450, 0x0bbb_0000);
    for (caller, _, words) in cases {
        assert_eq!(
            e.call(caller, &args![object]).u32(),
            0x0bbb_0000,
            "{caller:08x}"
        );
        assert_eq!(seen(&mut e), words, "{caller:08x}");
    }
}

/// The rotation keys of an interpolator without data: the replacement gives it some.
#[test]
fn a_replaced_word_getter_gives_an_interpolator_its_data() {
    let mut e = engine(&[]);
    let [interpolator, data, out] = [0x40, 0x40, 0xc].map(|size| e.mem.alloc(size));
    for at in (0..0x40).step_by(4) {
        e.mem.set_u32(interpolator + at, 0);
        e.mem.set_u32(data + at, 0);
    }
    e.mem.set_u16(data + 8, 3);
    e.mem.set_u32(data + 0x20, 0x0ccc_0000);
    let keys = |e: &mut Engine| {
        e.call(0x0058_cb00, &args![interpolator, out, out + 4, out + 8])
            .u32()
    };
    assert_eq!(keys(&mut e), 0);
    replace(&mut e, 0x0055_9450, data);
    assert_eq!(keys(&mut e), 0x0ccc_0000);
    assert_eq!(e.mem.u32(out), 3);
    assert_eq!(seen(&mut e), [interpolator + 0x2c; 2]);
}

/// The grid coordinates of an interior cell, which has none, by a getter that answers a pair.
#[test]
fn a_replaced_exterior_data_getter_is_reached() {
    let mut e = engine(&[]);
    let cell_form = e.mem.alloc(0x80);
    e.mem.set_u32(cell_form + 0x24, 1);
    let pair = e.mem.alloc(8);
    e.mem.set_u32(pair, 12);
    e.mem.set_u32(pair + 4, 34);
    e.mem.set_u32(cell_form + 0x48, pair);
    let grid =
        |e: &mut Engine| [0x0054_4c30, 0x0054_4c60].map(|at| e.call(at, &args![cell_form]).u32());
    assert_eq!(grid(&mut e), [0, 0]);
    replace(&mut e, 0x0054_45d0, pair);
    assert_eq!(grid(&mut e), [12, 34]);
    assert_eq!(seen(&mut e), [cell_form; 2]);
}

/// An answer of null is passed on as the original does: no coordinate is read.
#[test]
fn a_replaced_exterior_data_getter_may_answer_null() {
    let mut e = engine(&[]);
    let cell_form = e.mem.alloc(0x80);
    let pair = cell(&mut e, 12);
    e.mem.set_u32(cell_form + 0x24, 0);
    e.mem.set_u32(cell_form + 0x48, pair);
    e.register(0x0054_45d0, |_, _| Ret::default());
    assert_eq!(e.call(0x0054_4c30, &args![cell_form]).u32(), 0);
}

/// A cell that its flags call exterior: a stand-in that calls it interior takes its data away.
#[test]
fn a_replaced_interior_test_is_reached() {
    let mut e = engine(&[]);
    let cell_form = e.mem.alloc(0x80);
    e.mem.set_u32(cell_form + 0x24, 0);
    e.mem.set_u32(cell_form + 0x48, 0x0ddd_0000);
    let data = |e: &mut Engine| e.call(0x0054_45d0, &args![cell_form]).u32();
    assert_eq!(data(&mut e), 0x0ddd_0000);
    replace(&mut e, 0x0042_5fd0, 1);
    assert_eq!(data(&mut e), 0);
    assert_eq!(seen(&mut e), [cell_form]);
}

/// An actor last seen 100 before: the setting asks for more than 150, the stand-in for more than 50.
/// It has no encounter zone, by a stand-in for `00567d20`. The call in the actor's frame
/// (`00886360`) is checked by the comparison with the translation (`typed_ai_actor_frame`).
#[test]
fn a_replaced_reset_time_is_reached() {
    const RESET_TIME: u32 = 0x011c_a160;
    let mut e = engine(&[RESET_TIME]);
    e.mem.set_u32(RESET_TIME + 4, 150);
    e.register(0x0056_7d20, |_, _| 0u32.into_ret());
    let actor = e.mem.alloc(0x200);
    e.mem.set_u32(actor + 0x120, 1000);
    let again = |e: &mut Engine| e.call(0x0088_1c90, &args![actor, 1100u32]).u32() & 0xff;
    assert_eq!(again(&mut e), 0);
    e.register(0x0052_6100, |_, _| 50u32.into_ret());
    assert_eq!(again(&mut e), 1);
}
