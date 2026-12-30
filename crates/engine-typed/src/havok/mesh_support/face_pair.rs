use crate::havok::contact_storage::terrain_cast_havok::stored;
use crate::havok::linear_casting::hkplimitedhingeconstraintdata_scene::normalised_sse;
use crate::havok::maths::{load, store};
use engine_core::prelude::*;
use engine_core::sse::{addps, mulps};
use engine_core::x87::x87_step;
use std::cmp::Ordering;

// Typed from 00e2d6c0
pub fn closest_pair(e: &mut Engine, a: u32, b: u32, out: u32, first: u32, second: u32) {
    let mut best = e.mem.f32(0x0104_da48);
    let eps = e.mem.f32(0x0104_da4c);
    let mut weights = [0.; 2];
    for i in (0..e.mem.i32(a + 16)).rev() {
        let p = a + 0xf70 + i as u32 * 80;
        let x = f64::from(e.mem.f32(p + 64));
        if (x87_step(x) * x).value() > f64::from(best) {
            continue;
        }
        for j in (1..e.mem.i32(b + 16)).rev() {
            let q = b + 0xf70 + j as u32 * 80;
            let y = f64::from(e.mem.f32(q + 64));
            if (x87_step(y) * y).value() > f64::from(best) {
                continue;
            }
            let product = |k: u32| e.mem.f32(p + k) * e.mem.f32(q + k);
            let dot = product(8) + (product(4) + product(0));
            if dot < e.mem.f32(0x0102_295c) {
                continue;
            }
            let cos = f64::from(dot);
            let u = stored((x87_step(x) - x87_step(cos) * y).value());
            let v = stored((x87_step(y) - x87_step(cos) * x).value());
            let (w, score) = if u > eps && v > eps {
                // The larger of the two starts; a tie or a NaN takes the second.
                let second = v.partial_cmp(&u) != Some(Ordering::Less);
                let (near, short, long) = if second { (y, u, v) } else { (x, v, u) };
                let ratio = x87_step(f64::from(short)) / f64::from(long);
                let ratio = f64::from(stored(ratio.value()));
                let den = (x87_step(cos) * ratio + 1.).value();
                let big = stored((x87_step(1.) / den).value());
                let small = stored((x87_step(ratio) * f64::from(big)).value());
                let along = f64::from(stored((x87_step(near) / den).value()));
                let across = f64::from(stored((x87_step(along) * ratio).value()));
                let (w, kept, other) = if second {
                    ([small, big], along, across)
                } else {
                    ([big, small], across, along)
                };
                let sum = f64::from(stored((x87_step(cos) * kept + other).value()));
                let rest = (x87_step(1.) - x87_step(cos) * cos) * kept * kept;
                (w, stored((rest + x87_step(sum) * sum).value()))
            } else if u > eps && y > 0. {
                ([1., 0.], stored((x87_step(x) * x).value()))
            } else if u.partial_cmp(&eps) != Some(Ordering::Greater) && x > f64::from(eps) {
                ([0., 1.], stored((x87_step(y) * y).value()))
            } else {
                ([0.5, 0.5], stored((-x87_step(cos) * cos).value()))
            };
            if score < best {
                best = score;
                weights = w;
                e.mem.set_u32(first, p);
                e.mem.set_u32(second, q);
            }
        }
    }
    let weighted = mulps([weights[0]; 4], load(e, e.mem.u32(first)));
    store(e, out, weighted);
    let other = mulps([weights[1]; 4], load(e, e.mem.u32(second)));
    let normal = normalised_sse(e, addps(other, weighted));
    store(e, out, normal);
    let dist = engine_core::typed_call!(crate::crt::FAMILY, 0x00ec_6040, crate::crt::math::ci_sqrt(e,f64::from(best.max(0.))); registers f64::from(best.max(0.))).f64();
    e.mem.set_f32(out + 12, stored(dist));
}

#[cfg(test)]
#[test]
fn closest_pair_stores_both_vectors_before_sqrt() {
    let mut e = Engine::new_untyped_for_test();
    e.map(0x0101_0000, 0x40000);
    e.mem.set_u32(0x0104_da48, 0x7f7f_ffee);
    e.mem.set_u32(0x0104_da4c, 0x3400_0000);
    e.mem.set_f32(0x0102_295c, -0.5);
    e.mem.set_f32(0x0101_6248, 0.5);
    e.mem.set_f32(0x0101_7718, 3.);
    let a = e.mem.alloc(0x1100);
    let b = e.mem.alloc(0x1100);
    let faces = e.mem.alloc(8);
    e.mem.set_u32(a + 16, 1);
    e.mem.set_u32(b + 16, 2);
    store(&mut e, a + 0xf70, [1., 0., 0., 0.5]);
    e.mem.set_f32(a + 0xfb0, 1.);
    let q = b + 0xfc0;
    for out in [e.mem.alloc(16), q] {
        if out == q {
            store(&mut e, q, [0., 1., 0., 0.25]);
            e.mem.set_f32(q + 64, 1.);
        } else {
            store(&mut e, q, [1., 0., 0., 0.25]);
            e.mem.set_f32(q + 64, 0.5);
        }
        // Weights (1, 0) give A. With (1, 1) the first store replaces B, so 2A normalises to A.
        e.register_double(0x00ec_6040, move |e, args| {
            let [x, y, z, w] = load(e, out);
            assert!((x - 1.).abs() < 1e-6 && y == 0. && z == 0. && (w - 0.5).abs() < 1e-6);
            let bits = u64::from(args[0]) | (u64::from(args[1]) << 32);
            Ret {
                st0: f64::from_bits(bits).sqrt(),
                ..Ret::default()
            }
        });
        closest_pair(&mut e, a, b, out, faces, faces + 4);
        assert_eq!(e.mem.f32(out + 12), if out == q { 2f32.sqrt() } else { 1. });
    }
}
