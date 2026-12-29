//! EquipObject can refresh the Pip-Boy, which calls process slot 0x170 before
//! the outer traversal has removed its current entry. Only the outer call should
//! consume that queue. Leave other processes and the refresh itself alone.

use crate::fixes::Fix;

pub const FIX: Fix = Fix {
    name: "equipment queue reentrancy",
    env: "NV_EQUIPMENT_QUEUE_REENTRANCY",
    addresses: &[],
    summary: "prevent callbacks from processing the same equipment queue recursively",
    install: engine_core::equipment_queue::enable,
};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixes::{tests::no_env, Choice};
    use engine::engine_typed::ai;
    use engine::prelude::*;
    use engine::units::fallout_ai::middlehighprocess as translated;

    const RESOLVE: u32 = 0x0091_54b0;
    const QUEUE: u32 = 0x230;

    #[test]
    fn equipment_queue_follows_the_preset() {
        assert!(!Choice::vanilla().is_on(&FIX));
        assert!(Choice::from_parts(None, no_env).unwrap().is_on(&FIX));
        let off = Choice::from_parts(None, |key| (key == FIX.env).then(|| "0".into())).unwrap();
        assert!(!off.is_on(&FIX));
    }

    const EQUIP: u32 = 0x0088_c830;

    fn enqueue(e: &mut Engine, p: u32, object: u32) {
        let node = e.mem.alloc(8);
        let item = e.mem.alloc(0x18);
        e.mem.set_u32(item, object);
        e.mem.set_u32(item + 8, 1);
        e.mem.set_u8(item + 0xc, 1);
        e.mem.set_u32(node, item);
        let next = e.mem.u32(p + QUEUE);
        e.mem.set_u32(node + 4, next);
        e.mem.set_u32(p + QUEUE, node);
    }

    fn setup(typed: bool, fixed: bool) -> Engine {
        let mut e = Engine::new_untyped_for_test();
        if typed {
            e.typed_apply_for_test(&[&ai::AI], "ai");
        } else {
            let (at, f) = engine::entry!(
                0x0091_54b0,
                translated::middle_high_process_resolve_equipment_queue(
                    Ptr<translated::MiddleHighProcess>,
                    u32,
                )
            );
            e.register(at, f);
        }
        if fixed {
            (FIX.install)(&mut e);
        }
        e.register(0x0068_15c0, |_, a| a[0].into_ret());
        for at in [
            0x0055_9450,
            0x008a_7570,
            0x0040_1170,
            0x0091_5790,
            0x0047_0470,
            0x0047_02f0,
        ] {
            e.register(at, |_, _| Ret::default());
        }
        e.register(0x0063_f7b0, |e, a| {
            let next = e.mem.u32(a[0] + 4);
            let (item, tail) = if next == 0 {
                (0, 0)
            } else {
                (e.mem.u32(next), e.mem.u32(next + 4))
            };
            e.mem.set_u32(a[0], item);
            e.mem.set_u32(a[0] + 4, tail);
            Ret::default()
        });
        e
    }

    #[test]
    fn equipment_queue_vanilla_revisits_the_same_entry() {
        for typed in [false, true] {
            let mut e = setup(typed, false);
            let p = e.mem.alloc(0x25c);
            enqueue(&mut e, p, 42);
            // Stop the second equip before it can recurse or free the outer entry.
            e.register(EQUIP, |e, a| {
                assert_eq!(a[1], 42);
                let actor = a[0];
                let calls = e.mem.u32(actor) + 1;
                e.mem.set_u32(actor, calls);
                if calls == 2 {
                    panic!("second equip");
                }
                e.call(RESOLVE, &[actor, actor]);
                Ret::default()
            });
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                e.call(RESOLVE, &[p, p]);
            }));
            assert!(result.is_err());
            assert_eq!(e.mem.u32(p), 2);
        }
    }

    #[test]
    fn equipment_queue_outer_traversal_finishes_in_order() {
        for typed in [false, true] {
            let mut e = setup(typed, true);
            let p = e.mem.alloc(0x25c);
            enqueue(&mut e, p, 2);
            enqueue(&mut e, p, 1);
            e.register(EQUIP, |e, a| {
                let actor = a[0];
                assert_eq!(a[1], e.mem.u32(actor) + 1);
                e.mem.set_u32(actor, a[1]);
                e.call(RESOLVE, &[actor, actor]);
                Ret::default()
            });
            e.call(RESOLVE, &[p, p]);
            assert_eq!(e.mem.u32(p), 2);
            assert_eq!(e.mem.u32(p + QUEUE), 0);
        }
    }

    #[test]
    fn equipment_queue_reentry_preserves_other_processes_and_later_calls() {
        for typed in [false, true] {
            let mut e = setup(typed, true);
            // The test actor points to its process. The first object identifies
            // a second actor to resolve synchronously, the second has none.
            let p = e.mem.alloc(0x25c);
            let q = e.mem.alloc(0x25c);
            enqueue(&mut e, p, q);
            enqueue(&mut e, q, 0);
            e.register(EQUIP, |e, a| {
                let actor = a[0];
                assert_eq!(e.mem.u32(actor), 0, "equipped the same entry twice");
                e.mem.set_u32(actor, 1);
                e.call(RESOLVE, &[actor, actor]);
                if a[1] != 0 {
                    e.call(RESOLVE, &[a[1], a[1]]);
                }
                Ret::default()
            });
            e.call(RESOLVE, &[p, p]);
            for process in [p, q] {
                assert_eq!(e.mem.u32(process), 1);
                assert_eq!(e.mem.u32(process + QUEUE), 0);
            }
            enqueue(&mut e, p, q);
            e.register(EQUIP, |_, _| panic!("guest exception"));
            assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                e.call(RESOLVE, &[p, p]);
            }))
            .is_err());
            e.register(EQUIP, |_, _| Ret::default());
            e.call(RESOLVE, &[p, p]);
            assert_eq!(e.mem.u32(p + QUEUE), 0);
        }
    }
}
