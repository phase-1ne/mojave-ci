//! What a plugin registers over a game function runs, also where typed code does the function's work
//! in place when it finds the address in a vtable, a table or an argument ([`crate::unhooked`]).
use crate::{ai, anim_keys, culling, dispatch, draw, facegen, lights, slot_target, unhooked};
use engine_core::abi::{Ret, RetVal};
use engine_core::typed::leaf;
use engine_core::{args, Engine};

const SLOT: u32 = 0x10;

fn engine() -> Engine {
    let mut e = Engine::new_untyped_for_test();
    e.typed_apply_for_test(
        &[
            &leaf::LEAVES,
            &ai::AI,
            &anim_keys::ANIM_KEYS,
            &culling::CULLING,
            &dispatch::DISPATCH,
            &draw::DRAW,
            &facegen::FACEGEN,
            &lights::LIGHTS,
        ],
        "",
    );
    e
}

/// An object whose vtable holds `target` in `slot`.
fn object(e: &mut Engine, slot: u32, target: u32) -> u32 {
    let vtable = e.mem.alloc(slot + 4);
    e.mem.set_u32(vtable + slot, target);
    let object = e.mem.alloc(0x200);
    e.mem.set_u32(object, vtable);
    object
}

#[test]
fn a_replaced_target_is_no_known_function() {
    // The second is in no family that is on here.
    for target in [0x00ac_bb70, 0x0066_bf50] {
        let mut e = engine();
        let this = object(&mut e, SLOT, target);
        assert_eq!(slot_target(&e, this, SLOT), target);
        assert_eq!(unhooked(&e, target), target);
        e.register(target, |_, _| Ret::default());
        assert_eq!(slot_target(&e, this, SLOT), 0);
        assert_eq!(unhooked(&e, target), 0);
        assert_eq!(unhooked(&e, target + 0x10), target + 0x10);
    }
}

#[test]
fn a_replaced_constant_answer_is_asked_for() {
    let mut e = engine();
    let node = object(&mut e, SLOT, 0x00ac_bb70);
    let shader = object(&mut e, SLOT, 0x0047_c850);
    assert_eq!(lights::walk::slot_word(&mut e, node, SLOT), 0);
    assert!(!draw::shapes::asks(&mut e, shader, SLOT));
    e.register(0x00ac_bb70, |_, a| a[0].into_ret());
    e.register(0x0047_c850, |_, a| (a[0] != 0).into_ret());
    assert_eq!(lights::walk::slot_word(&mut e, node, SLOT), node);
    assert!(draw::shapes::asks(&mut e, shader, SLOT));
}

#[test]
fn a_replaced_empty_body_runs() {
    let mut e = engine();
    let process = object(&mut e, 0x244, 0x0048_3710);
    let data = e.mem.alloc(0x10);
    let run = |e: &mut Engine| e.call(0x0091_2960, &args![process, 0u32, data]);
    run(&mut e);
    assert_eq!(e.mem.u32(process + 0x20), 0);
    e.register(0x0048_3710, |e, a| {
        e.mem.set_u32(a[0] + 0x20, 7);
        Ret::default()
    });
    run(&mut e);
    assert_eq!(e.mem.u32(process + 0x20), 7);
}

#[test]
fn a_replaced_compare_decides_an_array_search() {
    const WORDS_EQUAL: u32 = 0x009a_3830;
    let mut e = engine();
    let words = e.mem.alloc(8);
    e.mem.set_u32(words, 5);
    e.mem.set_u32(words + 4, 9);
    let array = e.mem.alloc(0x10);
    e.mem.set_u32(array + 4, words);
    e.mem.set_u32(array + 8, 2);
    let wanted = words + 4;
    let find = |e: &mut Engine| {
        e.call(0x0071_9b20, &args![array, wanted, 0u32, WORDS_EQUAL])
            .u32()
    };
    assert_eq!(find(&mut e), 1);
    e.register(WORDS_EQUAL, |e, a| {
        (e.mem.u32(a[0]) != e.mem.u32(a[1])).into_ret()
    });
    assert_eq!(find(&mut e), 0);
}

/// Two float keys, 0.0 at time 0 and 8.0 at time 1, the table holding the linear blend.
#[test]
fn a_replaced_interpolation_gives_the_key_s_value() {
    const LINEAR: u32 = 0x00a2_a560;
    let mut e = engine();
    e.map(0x011f_0000, 0x1_0000);
    for address in (0x011f_3c00..0x011f_3f00).step_by(4) {
        e.mem.set_u32(address, LINEAR);
    }
    let keys = e.mem.alloc(0x40);
    e.mem.set_u32(keys + 8, 1.0f32.to_bits());
    e.mem.set_u32(keys + 0xc, 8.0f32.to_bits());
    let last = e.mem.alloc(4);
    let value = |e: &mut Engine| {
        e.call(0x00a2_6b40, &args![0.5f32, keys, 1u32, 2u32, last, 8u32])
            .f64()
    };
    assert_eq!(value(&mut e), 4.0);
    e.register(LINEAR, |e, a| {
        e.mem.set_u32(a[3], 3.0f32.to_bits());
        Ret::default()
    });
    assert_eq!(value(&mut e), 3.0);
}
