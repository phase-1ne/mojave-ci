use super::shared::get;
use super::shared::put;
use crate::havok::FAMILY;
use engine_core::prelude::*;
use engine_core::typed_call;
use engine_core::x87::x87_step;
type V = [f32; 4];

fn sum(v: V) -> f32 {
    v[2] + (v[1] + v[0])
}

fn arm(e: &Engine, point: V, body: u32, axis: V, sign: f32) -> V {
    let center = get(e, body + 64);
    let [x, y, z, _] = [0, 1, 2, 3].map(|i| point[i] - center[i]);
    let [a, b, c, _] = axis;
    let sub = |p: f32, q: f32| if sign > 0. { p - q } else { q - p };
    let r = [sub(y * c, z * b), sub(z * a, x * c), sub(x * b, y * a)];
    [0, 4, 8, 12].map(|k| {
        (r[1] * e.mem.f32(body + 96 + k) + r[0] * e.mem.f32(body + 80 + k))
            + r[2] * e.mem.f32(body + 112 + k)
    })
}

fn projection(e: &Engine, row: u32, a: u32, b: u32) -> f32 {
    sum([0, 4, 8, 12].map(|k| {
        let delta = e.mem.f32(a + 16 + k) - e.mem.f32(b + 16 + k);
        e.mem.f32(row + 32 + k) * e.mem.f32(b + 32 + k)
            + e.mem.f32(row + 16 + k) * e.mem.f32(a + 32 + k)
            + delta * e.mem.f32(row + k)
    }))
}

fn apply(e: &mut Engine, row: u32, a: u32, b: u32, impulse: f32) {
    for (body, sign, angular) in [(a, 1., 16), (b, -1., 32)] {
        let linear = sign * impulse * e.mem.f32(body + 60);
        for k in [0, 4, 8, 12] {
            let change = impulse * e.mem.f32(body + 48 + k) * e.mem.f32(row + angular + k);
            e.mem.set_f32(
                body + 16 + k,
                e.mem.f32(body + 16 + k) + linear * e.mem.f32(row + k),
            );
            e.mem
                .set_f32(body + 32 + k, e.mem.f32(body + 32 + k) + change);
        }
    }
}

fn root(e: &mut Engine, value: f32) -> f32 {
    f32::from_bits(engine_core::x87::x87_store32(engine_core::typed_call!(
        crate::crt::FAMILY,
        0x00ec_6040,
        crate::crt::math::ci_sqrt(e, f64::from(value))
    )))
}

// Typed from 00e59a40
pub fn solve(e: &mut Engine, factor: u32, settings: u32, state: u32, out: u32) {
    let flag = 0x0126_efb9;
    if e.mem.u8(flag) == 0 {
        engine_core::typed_call!(crate::havok::FAMILY, 0x00df_22f0, crate::havok::island_solver::hkpsolvercheck_dispatch::hkp_process_flying_colors(e,crate::word_as(Ptr::<()>::new(flag))); registers Ptr::<()>::new(flag)).u32();
        if e.mem.u8(flag) == 0 {
            return;
        }
    }
    e.with_stack(0x400, |e, frame| {
        let f = frame.addr() + 0x200;
        let rows = [f + 112, f + 272];
        let bodies = [e.mem.u32(state + 48), e.mem.u32(state + 144)];
        let a = state + 208;
        let ma = get(e, a + 48);
        let eps = f32::from_bits(engine_core::x87::x87_store32(e.mem.f64(0x010c_9300)));
        let st = |v: f32| x87_step(f64::from(v));
        let mul = |l: f32, r: f32| f32::from_bits(x87_mul_store32(l.to_bits(), r.to_bits()));
        for i in 0..2 {
            let row = rows[i];
            let p = state + u32::try_from(i).expect("bounded index") * 96;
            let dst = out + u32::try_from(i).expect("bounded index") * 36;
            let b = bodies[i];
            let mb = get(e, b + 48);
            let point = get(e, p);
            for (off, src, slot) in [(0, 32, 24), (48, 16, 20)] {
                let axis = get(e, p + src);
                let u = arm(e, point, a, axis, 1.);
                let v = arm(e, point, b, axis, -1.);
                put(e, row + off, axis);
                put(e, row + off + 16, u);
                put(e, row + off + 32, v);
                let w = [0, 1, 2].map(|k| u[k] * u[k] * ma[k] + v[k] * v[k] * mb[k]);
                let mass = (st((ma[3] + mb[3] + w[1]) + (w[2] + w[0])) + st(eps)).single();
                let inverse_mass = (x87_step(1.0) / st(mass)).single();
                e.mem.set_f32(row + off + 44, mass);
                e.mem.set_f32(row + off + 28, inverse_mass);
                if off == 0 {
                    let index = u32::try_from(i).expect("bounded index");
                    let adjusted = (st(mass) + st(e.mem.f32(settings + 84 + index * 100))).single();
                    e.mem
                        .set_f32(row + 120, (x87_step(1.0) / st(adjusted)).single());
                    e.mem.set_f32(row + 124, adjusted);
                } else {
                    e.mem.set_f32(row + 112, inverse_mass);
                    e.mem.set_f32(row + 116, mass);
                }
                let speed = projection(e, row + off, state + 336, e.mem.u32(p + 52));
                let slip = (st(e.mem.f32(dst + slot)) + st(speed)).single();
                e.mem.set_f32(dst + slot, slip);
            }
        }
        let shared = bodies[0] == bodies[1];
        let mb = get(e, bodies[0] + 48);
        let cross = sum([0, 1, 2, 3].map(|k| {
            let pair = |off: u32| {
                e.mem
                    .f32(rows[0] + off + 4 * u32::try_from(k).expect("bounded index"))
                    * e.mem
                        .f32(rows[1] + off + 4 * u32::try_from(k).expect("bounded index"))
            };
            let u = pair(48) * ma[3];
            let v = pair(64) * ma[k];
            if shared {
                (u + pair(48) * mb[3]) + (pair(80) * mb[k] + v)
            } else {
                u + v
            }
        }));
        let load = (st(e.mem.f32(state + 164)) + st(e.mem.f32(state + 68))).single();
        let dt = e.mem.f32(factor);
        for i in 0..2 {
            let row = rows[i];
            let dst = out + u32::try_from(i).expect("bounded index") * 36;
            let impulse = e.mem.f32(dst + 16);
            if impulse != 0. {
                apply(e, row, a, bodies[i], impulse);
            }
            let p = state + 96 * u32::try_from(i).expect("bounded index");
            let s = settings + 100 * u32::try_from(i).expect("bounded index");
            let force = (st(e.mem.f32(p + 68)) * st(e.mem.f32(s + 100))
                + st(load) * st(e.mem.f32(s + 104)))
            .single();
            e.mem.set_f32(row + 108, force);
            e.mem.set_f32(dst + 8, 0.);
        }
        for i in 0..2 {
            let row = rows[i];
            let dst = out + 36 * u32::try_from(i).expect("bounded index");
            let p = state + 96 * u32::try_from(i).expect("bounded index");
            let lateral = projection(e, row, a, bodies[i]);
            let forward = (st(e.mem.f32(dst + 20)) * e.mem.f64(0x0102_90b0)
                + st(projection(e, row + 48, a, bodies[i])))
            .single();
            let pressure = mul(e.mem.f32(row + 108).abs(), dt);
            // `moved` and `push` are the factors of the impulse at row + 128 (00e5a270..00e5a27c).
            let (speed, moved, push) = if e.mem.u8(p + 80) != 0 {
                let stick = mul(e.mem.f32(row + 112), e.mem.f32(row + 124));
                let half = e.mem.f64(0x0101_1588);
                let mut held = ((x87_step(f64::from(e.mem.f32(dst + 24))) * half
                    + f64::from(lateral))
                    * f64::from(stick)
                    * half)
                    .single();
                let most = (x87_step(f64::from(e.mem.f32(p + 56)))
                    * f64::from(pressure)
                    * f64::from(e.mem.f32(row + 124)))
                .single();
                if most < held.abs() {
                    held = if held > 0. { most } else { -most };
                }
                (-lateral, (-st(lateral) - st(held)).single(), 0.)
            } else {
                e.mem.set_f32(dst + 24, 0.);
                let speed = e.mem.f32(dst);
                (speed, speed, e.mem.f32(p + 72))
            };
            e.mem.set_f32(row + 96, lateral);
            e.mem.set_f32(row + 100, moved);
            e.mem.set_f32(row + 104, forward);
            let slope = e.mem.f32(p + 60);
            let mut friction = e.mem.f32(p + 56);
            if slope != 0. {
                let norm = root(
                    e,
                    (st(forward) * st(forward) + st(speed) * st(speed)).single(),
                );
                let raw = (st(norm) * st(slope) + st(friction)).single();
                let cap = e.mem.f32(p + 64);
                friction = if cap > raw { raw } else { cap };
                if friction < 0. {
                    friction = 0.;
                }
            }
            let limit = mul(friction, pressure);
            let inv_limit = (x87_step(1.0) / (st(limit) + st(eps))).single();
            for k in [136, 140] {
                e.mem.set_f32(row + k, limit);
                e.mem.set_f32(row + k + 8, inv_limit);
            }
            let impulse = x87_step(f64::from(e.mem.f32(row + 120))) * f64::from(moved)
                + x87_step(f64::from(dt)) * f64::from(push);
            e.mem.set_f32(row + 128, impulse.single());
        }
        let matrix = f + 80;
        let inverse = f + 48;
        put(
            e,
            matrix,
            [
                e.mem.f32(rows[0] + 116),
                cross,
                cross,
                e.mem.f32(rows[1] + 116),
            ],
        );
        let axle = [e.mem.f32(state + 76), e.mem.f32(state + 172)];
        if (st(axle[1]) + st(axle[0])).value() > 0. {
            let total =
                (st(e.mem.f32(state + 68).abs()) + st(e.mem.f32(state + 164).abs())).single();
            let threshold = mul(dt, mul(total, e.mem.f32(settings + 4)));
            let [u, v] = axle.map(|value| {
                let d = if value > 0. { value } else { 0. };
                let ratio = if d <= threshold {
                    1.
                } else {
                    (st(threshold) / st(d)).single()
                };
                if f64::from(ratio) < e.mem.f64(0x0103_2980) {
                    e.mem.f32(0x0101_41cc)
                } else {
                    ratio
                }
            });
            // 00e5a3c7..00e5a410 scales the two columns differently.
            e.mem.set_f32(matrix, mul(u, e.mem.f32(matrix)));
            e.mem.set_f32(matrix + 8, mul(v, cross));
            let g = root(e, mul(u, v));
            e.mem.set_f32(matrix + 4, mul(g, cross));
            e.mem.set_f32(matrix + 12, mul(g, e.mem.f32(matrix + 12)));
            for (row, scale) in [(rows[0], u), (rows[1], v)] {
                e.mem.set_f32(row + 112, mul(scale, e.mem.f32(row + 112)));
                let mass = (st(e.mem.f32(row + 116)) / st(scale)).single();
                e.mem.set_f32(row + 116, mass);
            }
        }
        put(e, inverse, [1., 0., 0., 1.]);
        typed_call!(
            FAMILY,
            0x00e5_9340,
            crate::havok::geometry_support::matrix_inverse::invert_two_by_two(
                e,
                f + 79,
                matrix,
                inverse,
                0.0f32
            )
        );
        let mut squared = [0.; 2];
        let mut ratios = [[0.; 2]; 2];
        for (i, j) in [(0usize, 0u32), (1, 8)] {
            let row = rows[i];
            let impulse = (-(st(e.mem.f32(inverse + j)) * st(e.mem.f32(rows[0] + 104))
                + st(e.mem.f32(inverse + j + 4)) * st(e.mem.f32(rows[1] + 104))))
            .single();
            e.mem.set_f32(row + 132, impulse);
            let x = mul(e.mem.f32(row + 128), e.mem.f32(row + 144));
            let y = if i == 0 {
                mul(e.mem.f32(row + 148), impulse)
            } else {
                mul(impulse, e.mem.f32(row + 148))
            };
            squared[i] = (st(y) * st(y) + st(x) * st(x)).single();
            ratios[i] = [y, x];
        }
        if e.mem.f32(state + 192) <= e.mem.f32(rows[0] + 96).abs() {
            for k in [20, 24, 56, 60] {
                e.mem.set_f32(out + k, 0.);
            }
        }
        let saturated = squared[0] > 1. || squared[1] > 1.;
        for (i, dst) in [(0usize, out), (1, out + 36)] {
            if !saturated {
                e.mem.set_f32(dst + 28, ratios[i][0]);
                e.mem.set_f32(dst + 32, ratios[i][1]);
            } else if squared[i] > 1. {
                let scale = (x87_step(1.0) / st(squared[i])).single();
                for k in [20, 24] {
                    e.mem.set_f32(dst + k, mul(scale, e.mem.f32(dst + k)));
                }
            }
        }
        if saturated {
            let first = if squared[1] < squared[0] { 0usize } else { 1 };
            // 00e5a674 saves this address once. Both impulses update the same row.
            let next = rows[1 - first] + 104;
            for i in [first, 1 - first] {
                let row = rows[i];
                let dst = out + u32::try_from(i).expect("bounded index") * 36;
                let impulse = mul(-e.mem.f32(row + 104), e.mem.f32(row + 112));
                e.mem.set_f32(row + 132, impulse);
                typed_call!(
                    FAMILY,
                    0x00e5_9700,
                    crate::havok::geometry_support::constraint_step::advance_constraint(
                        e,
                        settings + 8 + 100 * u32::try_from(i).expect("bounded index"),
                        row,
                        dst
                    )
                );
                let updated = (st(e.mem.f32(row + 132)) * st(e.mem.f32(matrix + 4))
                    + st(e.mem.f32(next)))
                .single();
                e.mem.set_f32(next, updated);
            }
        }
        for i in 0..2 {
            let dst = out + 36 * u32::try_from(i).expect("bounded index");
            let row = rows[i];
            let impulse = e.mem.f32(row + 132);
            e.mem.set_f32(
                dst,
                if saturated {
                    mul(e.mem.f32(row + 124), e.mem.f32(row + 152))
                } else {
                    0.
                },
            );
            e.mem
                .set_f32(dst + 4, if saturated { e.mem.f32(row + 104) } else { 0. });
            e.mem.set_f32(dst + 16, e.mem.f32(row + 128));
            e.mem.set_f32(dst + 12, mul(e.mem.f32(factor + 4), impulse));
            apply(e, row + 48, a, bodies[i], impulse);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_axles_scale_the_matrix_and_correct_slip() {
        use engine_core::x87::{control_word, set_control_word};

        let mut e = Engine::new_untyped_for_test();
        e.map(0x0100_0000, 0x0030_0000);
        e.mem.set_u8(0x0126_efb9, 1);
        e.mem.set_f64(0x010c_9300, f64::from(f32::EPSILON));
        e.mem.set_f64(0x0102_90b0, 0.25);
        e.mem.set_f64(0x0103_2980, f64::from(1e-4f32));
        e.mem.set_f32(0x0101_41cc, 1e-4);
        e.register(0x00ec_6040, |_, a| {
            f64::from_bits(u64::from(a[0]) | (u64::from(a[1]) << 32))
                .sqrt()
                .into_ret()
        });
        let mut first = true;
        e.register_double(0x00e5_9340, move |e, a| {
            if first {
                assert_eq!(get(e, a[1]), [0.25, 0., 0., 0.5]);
                first = false;
            }
            assert_eq!(get(e, a[2]), [1., 0., 0., 1.]);
            crate::havok::geometry_support::matrix_inverse::invert_two_by_two(
                e,
                a[0],
                a[1],
                a[2],
                f32::from_bits(a[3]),
            );
            Ret::default()
        });
        let factor = e.mem.alloc(16);
        let settings = e.mem.alloc(208);
        let state = e.mem.alloc(512);
        let out = e.mem.alloc(80);
        let bodies = [e.mem.alloc(128), e.mem.alloc(128)];
        put(&mut e, factor, [0.25, 4., 0., 0.]);
        e.mem.set_f32(settings + 4, 1.);
        for (i, body) in [0u32, 1].into_iter().zip(bodies) {
            let p = state + i * 96;
            e.mem.set_u32(p + 48, body);
            e.mem.set_u32(p + 52, body);
            e.mem.set_f32(p + 16 + 4 * i, 1.);
            e.mem.set_f32(p + 40, 1.);
            e.mem.set_f32(p + 56, 1.);
            e.mem.set_f32(settings + 100 * (i + 1), 1.);
            for k in 0..18 {
                e.mem.set_f32(settings + 8 + 100 * i + 4 * k, 1.);
            }
        }
        let run = |e: &mut Engine, setup: fn(&mut Engine, u32, u32)| {
            e.mem.zero(out, 80);
            e.mem.zero(state + 208, 304);
            put(e, state + 256, [1., 1., 1., 0.5]);
            for body in bodies {
                e.mem.zero(body, 128);
                put(e, body + 48, [1., 1., 1., 0.5 - f32::EPSILON]);
            }
            for body in [state + 208, bodies[0], bodies[1]] {
                for k in [80, 100, 120] {
                    e.mem.set_f32(body + k, 1.);
                }
            }
            e.mem.set_f32(state + 192, 4.);
            for p in [state, state + 96] {
                e.mem.set_f32(p + 68, 4. * (1. - f32::EPSILON));
                e.mem.set_f32(p + 76, 0.);
            }
            setup(e, state, out);
            solve(e, factor, settings, state, out);
        };
        let saved = control_word();
        set_control_word(0x007f);
        run(&mut e, |e, state, out| {
            e.mem.set_f32(state + 68, 4.);
            e.mem.set_f32(state + 164, 4.);
            e.mem.set_f32(state + 76, 8.);
            e.mem.set_f32(state + 172, 2.);
            e.mem.set_f32(out + 20, 0.5);
        });
        // T = 2 gives scales 1/4 and 1, so the first force is -4 * (0.5 / 4) / 0.25.
        assert_eq!(e.mem.f32(out + 12), -2.);
        run(&mut e, |e, state, out| {
            e.mem.set_f32(state + 192, 0.);
            e.mem.set_f32(out + 20, 1.);
        });
        assert_eq!(e.mem.f32(out + 20), 0.);
        e.call_log = Some(vec![]);
        e.register(0x00e5_9700, |_, _| Ret::default());
        run(&mut e, |e, _, out| {
            e.mem.set_f32(out + 20, 8.);
            e.mem.set_f32(out + 56, 8.);
        });
        // Both squared ratios are 4, so slip falls to 2 and the second axle goes first.
        assert_eq!(e.mem.f32(out + 20), 2.);
        let tables: Vec<_> = e
            .call_log
            .as_ref()
            .unwrap()
            .iter()
            .filter(|(addr, _)| *addr == 0x00e5_9700)
            .map(|(_, args)| args[0])
            .collect();
        assert_eq!(tables, [settings + 108, settings + 8]);
        run(&mut e, |e, state, out| {
            put(e, state + 112, [1., 0., 0., 0.]);
            e.mem.set_f32(out, 2.);
            e.mem.set_f32(out + 56, 2.);
        });
        // Both impulses feed row 1, leaving 0.5 + 0.5 * (-0.5) there.
        assert_eq!([e.mem.f32(out + 4), e.mem.f32(out + 40)], [0., 0.25]);
        put(&mut e, state + 112, [0., 1., 0., 0.]);
        run(&mut e, |e, state, out| {
            e.mem.set_f32(out + 20, -1.);
            e.mem.set_f32(e.mem.u32(state + 48) + 32, -0.);
        });
        // The reversed subtraction gives a positive zero arm before the transform.
        assert_eq!(e.mem.u32(bodies[0] + 32), 0);
        run(&mut e, |e, state, out| {
            e.mem.set_f32(state + 60, 1.);
            e.mem.set_f32(state + 64, f32::NAN);
            e.mem.set_f32(out + 20, 1.);
            e.mem.set_f32(out + 28, 7.);
        });
        assert!(e.mem.f32(out + 28).is_nan());
        e.mem.set_f32(state + 60, 0.);
        set_control_word(0x027f);
        run(&mut e, |e, state, out| {
            e.mem.set_f32(state + 68, 8.);
            e.mem.set_f32(out, 1.);
        });
        set_control_word(saved);
        // At 53-bit precision the divisor retains 2 + 2^-23.
        assert_eq!(e.mem.u32(out + 32), 0x3eff_ffff);
    }
}
