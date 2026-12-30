use crate::havok::contact_storage::terrain_cast_havok::stored;
use crate::havok::FAMILY;
use engine_core::prelude::*;
use engine_core::x87::x87_step;
use engine_core::{estimate, sse, typed_call};

fn reciprocal(x: f32) -> f32 {
    let r = estimate::rcp(x);
    sse::sub(r + r, sse::mul(sse::mul(r, x), r))
}

/// Whether a comparison of the two counts as true because one is a NaN. The cast of one ray compares
/// on the x87 (00d991d0, 00d991e5, 00d994f2), where its jumps take that as true. The packet of four
/// compares with SSE, where it is false.
fn unordered<const N: usize>(a: f32, b: f32) -> bool {
    N == 1 && (a.is_nan() || b.is_nan())
}

#[derive(Clone, Copy)]
struct Segment {
    start: [f32; 3],
    direction: [f32; 3],
    inverse: [f32; 3],
    length: f32,
    near: f32,
    far: f32,
    // The collector caps the distance used for hits, never the far distance saved on the stack.
    limit: f32,
    mask: u32,
}

impl Segment {
    fn interval(&mut self, axis: usize, low: f32, high: f32) -> (f32, f32) {
        let origin = self.start[axis];
        let inverse = self.inverse[axis];
        if inverse == 0. {
            self.retain(low <= origin && origin <= high);
            // Parallel axes use the limits at 0104e148 and 0104da48 in the scalar reduction.
            let bound = f32::from_bits(0x7f7f_ffee);
            return (-bound, bound);
        }
        let a = (low - origin) * inverse;
        let b = (high - origin) * inverse;
        if inverse >= 0. {
            (a, b)
        } else {
            (b, a)
        }
    }

    fn retain(&mut self, keep: bool) {
        if !keep {
            self.mask = 0;
        }
    }

    fn enabled(self) -> bool {
        self.mask >> 31 != 0
    }
}

#[allow(clippy::too_many_arguments)] // Preserve the upstream calling convention.
pub(in crate::havok) fn walk<const N: usize>(
    e: &mut Engine,
    result: u32,
    tree: u32,
    from: u32,
    to: u32,
    listener: u32,
    half_extents: u32,
    radius: f32,
    mode: u32,
    frame: u32,
) -> u32 {
    // The box cast expands split planes by the half extents. Only leaf bounds include the radius.
    let half = if half_extents == 0 {
        [0.; 3]
    } else {
        [0, 4, 8].map(|off| e.mem.f32(half_extents + off))
    };
    let reach = half.map(|h| radius + h);
    let root = e.mem.u32(tree);
    let entries = e.mem.u32(tree + 28);
    let capacity = match e.mem.i32(tree + 12) {
        n if n > 0 => n as u32,
        _ => 128,
    };
    let axes = [0u32, 1, 2];
    let origin = axes.map(|i| e.mem.f32(tree + 48 + 4 * i));
    let span = axes.map(|i| e.mem.f32(tree + 64 + 4 * i) - origin[i as usize]);
    // A leaf's boxes take the exe's float reciprocal of 65535 (011b6de0, 011b9490).
    let leaf_scale = span.map(|s| s * f32::from_bits(0x3780_0080));
    // The root and each popped node are fetched before querying the collector.
    let mut node = root;
    let mut key = e.mem.u32(node);
    let mut data = e.mem.u32(node + 4);
    let router = typed_call!(FAMILY, 0x00c8_5750, crate::havok::agents::memory_router(e));
    let scratch = e.mem.u32(router);
    let stride = 16 * u32::try_from(N).expect("bounded index");
    e.mem
        .set_u32(router, scratch + ((capacity * stride + 127) & !127));
    let mut rays: [Segment; N] = std::array::from_fn(|lane| {
        let offset = |i: u32| {
            4 * (i * u32::try_from(N).expect("bounded index")
                + u32::try_from(lane).expect("bounded index"))
        };
        let start = axes.map(|i| e.mem.f32(from + offset(i)));
        let delta = axes.map(|i| e.mem.f32(to + offset(i)) - start[i as usize]);
        let [x, y, z] = delta;
        let squared = x * x + y * y + z * z;
        let r = estimate::rsqrt(squared);
        // Only the scalar casts mask a zero squared length. The packet keeps the NaN from
        // refining rsqrt(0) through MINPS, so its final near < limit comparison fails.
        let norm = if N == 1 && squared == 0. {
            0.
        } else {
            (3. - (squared * r) * r) * (0.5 * r)
        };
        let direction = delta.map(|d| d * norm);
        let inverse = direction.map(|d| if d == 0. { 0. } else { reciprocal(d) });
        let length = if N == 1 {
            squared * norm
        } else {
            reciprocal(norm)
        };
        let mask = if N == 1 {
            u32::MAX
        } else {
            e.mem.u32(0x0126_8460 + mode * 16 + offset(0))
        };
        Segment {
            start,
            direction,
            inverse,
            length,
            near: 0.,
            far: length,
            limit: length,
            mask,
        }
    });
    if N > 1 {
        for lane in 0..4 {
            e.mem
                .set_u32(frame + 0x170 + 4 * lane, e.mem.u32(0x0101_2068));
        }
    }
    let refresh = |e: &mut Engine, rays: &mut [Segment; N]| {
        for (i, ray) in (0u32..).zip(rays) {
            let distance = if N == 1 {
                stored(x87_mul(
                    e.vcall(listener, 12, &[]).st0,
                    f64::from(ray.length),
                ))
            } else {
                e.mem.f32(frame + 0x170 + 4 * i) * ray.length
            };
            ray.limit = sse::min(distance, ray.far);
        }
    };
    refresh(e, &mut rays);
    let mut top = scratch;
    let width = stride / 4;
    'walk: while N > 1 || rays[0].direction != [0.; 3] {
        if key & 0x8000_0000 != 0 {
            let axis = (key & 3) as usize;
            let left = node + (e.mem.u32(node) & 0x7fff_fffc);
            let right = left + 8;
            let parallel = rays.iter().any(|r| r.enabled() && r.direction[axis] == 0.);
            let forward = rays.iter().any(|r| r.enabled() && r.direction[axis] >= 0.);
            let (first, second) = if forward {
                (left, right)
            } else {
                (right, left)
            };
            // The high half caps child zero. The low half starts child one.
            let lo = data & 65535;
            let hi = data >> 16;
            let world = |word: u32| {
                let fraction = x87_step(f64::from(word)) / 65535.;
                (fraction * f64::from(span[axis]) + f64::from(origin[axis])).single()
            };
            let mut front = rays;
            let mut back = rays;
            if parallel {
                // One enabled parallel lane puts the entire packet on the position test.
                let (low, high) = if N == 1 {
                    let tolerance = e.mem.f64(0x0103_2980);
                    (
                        (x87_step(f64::from(world(lo) - half[axis])) - tolerance).single(),
                        (x87_step(f64::from(world(hi) + half[axis])) + tolerance).single(),
                    )
                } else {
                    let tolerance = e.mem.f32(0x0107_18c0);
                    (world(lo) - tolerance, world(hi) + tolerance)
                };
                for i in 0..N {
                    front[i].retain(rays[i].start[axis] <= high);
                    back[i].retain(low <= rays[i].start[axis]);
                }
            } else {
                for (i, ray) in rays.iter().enumerate() {
                    let inv = ray.inverse[axis];
                    let start = ray.start[axis];
                    let distance = |word: u32, margin: f32| {
                        if half_extents != 0 {
                            let plane = world(word) + margin;
                            let delta = x87_step(f64::from(plane)) - f64::from(start);
                            return (delta * f64::from(inv)).single();
                        }
                        let scale = span[axis] * inv * f32::from_bits(0x3780_0080);
                        let offset = (origin[axis] - start) * inv;
                        if N == 1 {
                            (x87_step(f64::from(word)) * f64::from(scale) + f64::from(offset))
                                .single()
                        } else {
                            word as f32 * scale + offset
                        }
                    };
                    let low = distance(lo, -half[axis]);
                    let high = distance(hi, half[axis]);
                    // Child order is shared, but the two distances are selected lane by lane.
                    let (enter, exit) = if ray.enabled() && ray.direction[axis] >= 0. {
                        (low, high)
                    } else {
                        (high, low)
                    };
                    front[i].retain(ray.near <= exit || unordered::<N>(ray.near, exit));
                    front[i].far = sse::min(exit, ray.far);
                    back[i].retain(enter <= ray.limit || unordered::<N>(enter, ray.limit));
                    back[i].near = sse::max(ray.near, enter);
                }
            }
            let visit_first = front.iter().any(|r| r.enabled());
            let visit_second = back.iter().any(|r| r.enabled());
            if visit_first && visit_second {
                // One pointer followed by aligned near and far distances, then the packet mask.
                e.mem.set_u32(top, second);
                for (i, ray) in (0u32..).zip(back) {
                    let p = top + 4 * i;
                    e.mem.set_f32(p + width, ray.near);
                    e.mem.set_f32(p + 2 * width, ray.far);
                    if N > 1 {
                        e.mem.set_u32(p + 3 * width, ray.mask);
                    }
                }
                top += stride;
                rays = front;
                if !parallel {
                    refresh(e, &mut rays);
                }
            }
            // With just one child the exe carries the original interval and mask into it.
            if visit_first || visit_second || !parallel {
                node = if visit_first { first } else { second };
                key = e.mem.u32(node);
                data = e.mem.u32(node + 4);
                continue;
            }
        } else if key != 0x7fff_ffff {
            for i in 0..data as i32 {
                let p = entries + 16 * (key + i as u32);
                let mut hit = false;
                for (lane, mut segment) in rays.into_iter().enumerate() {
                    let intervals = [0usize, 1, 2].map(|j| {
                        let q = p + 2 * u32::try_from(j).expect("bounded index");
                        let bound =
                            |off: u32| origin[j] + leaf_scale[j] * f32::from(e.mem.u16(q + off));
                        segment.interval(j, bound(0) - reach[j], bound(8) + reach[j])
                    });
                    if N == 1 {
                        // MINPS and MAXPS select the second operand on unordered inputs.
                        let [(x0, x1), (y0, y1), (z0, z1)] = intervals;
                        segment.near = sse::max(segment.near, sse::max(sse::max(x0, y0), z0));
                        segment.limit = sse::min(segment.limit, sse::min(sse::min(x1, y1), z1));
                    } else {
                        for (j, (enter, exit)) in intervals.into_iter().enumerate() {
                            if segment.inverse[j] != 0. {
                                segment.near = sse::max(enter, segment.near);
                                segment.limit = sse::min(exit, segment.limit);
                            }
                        }
                    }
                    segment.retain(segment.near < segment.limit);
                    if N > 1 {
                        let off = 4 * u32::try_from(lane).expect("bounded index");
                        segment.mask &= e.mem.u32(0x0126_8550 + off);
                        e.mem.set_u32(frame + 0x1e0 + off, segment.mask);
                    }
                    hit |= segment.enabled();
                }
                if hit {
                    let id = u32::from(e.mem.u16(p + 6)) | (u32::from(e.mem.u16(p + 14)) << 16);
                    if N == 1 {
                        e.vcall(listener, 4, &[frame + 63, id]);
                    } else {
                        e.vcall(listener, 4, &[id, frame + 0x1e0]);
                        e.vcall(listener, 8, &[frame + 0x170]);
                    }
                }
            }
        }
        while top != scratch {
            top -= stride;
            node = e.mem.u32(top);
            key = e.mem.u32(node);
            data = e.mem.u32(node + 4);
            for (i, ray) in (0u32..).zip(&mut rays) {
                let p = top + 4 * i;
                ray.near = e.mem.f32(p + width);
                ray.far = e.mem.f32(p + 2 * width);
                ray.mask = if N == 1 {
                    u32::MAX
                } else {
                    e.mem.u32(p + 3 * width)
                };
            }
            refresh(e, &mut rays);
            for ray in &mut rays {
                ray.retain(ray.near < ray.limit || unordered::<N>(ray.near, ray.limit));
            }
            if rays.iter().any(|r| r.enabled()) {
                continue 'walk;
            }
        }
        break;
    }
    let router = typed_call!(FAMILY, 0x00c8_5750, crate::havok::agents::memory_router(e));
    e.mem.set_u32(router, scratch);
    if N == 1 {
        e.vcall(listener, 8, &[result]);
    } else {
        e.mem.set_u8(result, 1);
    }
    result
}

// Typed from 00d98ca0
pub fn cast(e: &mut Engine, result: u32, query: u32, from: u32, to: u32, collector: u32) -> u32 {
    e.with_stack(0x400, |e, f| {
        walk::<1>(
            e,
            result,
            query,
            from,
            to,
            collector,
            0,
            0.,
            0,
            f.addr() + 0x220,
        )
    })
}

// Typed from 00d99570
pub fn packet(
    e: &mut Engine,
    done: u32,
    query: u32,
    from: u32,
    to: u32,
    collector: u32,
    mode: u32,
) -> u32 {
    e.with_stack(0x400, |e, f| {
        walk::<4>(
            e,
            done,
            query,
            from,
            to,
            collector,
            0,
            0.,
            mode,
            f.addr() + 0xb0,
        )
    })
}

#[test]
fn packet_visits_overlapping_children_and_limits_only_on_pop() {
    let mut e = Engine::new_untyped_for_test();
    e.map(0x0101_2068, 4);
    e.mem.set_f32(0x0101_2068, 1.);
    e.map(0x0107_18c0, 4);
    e.mem.set_f32(0x0107_18c0, 0.00001);
    e.map(0x0103_2980, 8);
    e.mem.set_f64(0x0103_2980, f64::from(0.0001f32));
    e.map(0x0126_8550, 16);
    let router = e.mem.alloc(8);
    let stack = e.mem.alloc(128);
    e.mem.set_u32(router, stack);
    e.register_double(0x00c8_5750, move |_, _| router.into_ret());
    let tree = e.mem.alloc(80);
    let root = e.mem.alloc(24);
    let entries = e.mem.alloc(96);
    e.mem.set_u32(tree, root);
    e.mem.set_u32(tree + 12, 2);
    e.mem.set_u32(tree + 28, entries);
    for k in [64, 68, 72] {
        e.mem.set_f32(tree + k, 10.);
    }
    e.mem.set_u32(root, 0x8000_0008);
    e.mem.set_u32(root + 4, (39321 << 16) | 26214);
    e.mem.set_u32(root + 12, 3);
    e.mem.set_u32(root + 16, 3);
    e.mem.set_u32(root + 20, 3);
    for i in 0..6u16 {
        let p = entries + 16 * u32::from(i);
        e.mem.set_u16(p, if i < 3 { 0 } else { 26214 });
        e.mem.set_u16(p + 6, 1 + i);
        e.mem.set_u16(p + 8, if i < 3 { 39321 } else { 65535 });
        e.mem.set_u16(p + 10, 65535);
        e.mem
            .set_u16(p + 12, if i % 3 == 0 { 65535 } else { 10000 });
    }
    let from = e.mem.alloc(48);
    let to = e.mem.alloc(48);
    for off in [0, 4, 8, 12] {
        e.mem.set_u32(0x0126_8550 + off, u32::MAX);
        for (k, a, b) in [(0, 5., 5.), (16, 1., 9.), (32, 5., 5.)] {
            e.mem.set_f32(from + k + off, a);
            e.mem.set_f32(to + k + off, b);
        }
    }
    let done = e.mem.alloc(4);
    let collector = e.mem.alloc(8);
    e.put_vtable(0x0900_0000, &[0, 0x0900_0010, 0x0900_0020]);
    e.mem.set_u32(collector, 0x0900_0000);
    e.register(0x0900_0010, |e, a| {
        assert_eq!([0, 4, 8, 12].map(|k| e.mem.u32(a[2] + k)), [u32::MAX; 4]);
        Ret::default()
    });
    e.register(0x0900_0020, |e, a| {
        for k in [0, 4, 8, 12] {
            e.mem.set_f32(a[1] + k, e.mem.f32(a[0] + 4));
        }
        Ret::default()
    });
    let run = |e: &mut Engine, fraction| {
        e.mem.set_f32(collector + 4, fraction);
        e.call_log = Some(vec![]);
        packet(e, done, tree, from, to, collector, 15);
        assert_eq!(e.mem.u32(router), stack);
        assert_eq!(e.mem.u8(done), 1);
        e.call_log
            .take()
            .unwrap()
            .into_iter()
            .filter_map(|(addr, args)| match addr {
                0x0900_0010 => Some(args[1]),
                0x0900_0020 => Some(0),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    // x = 5 lies in both [0,6] and [4,10]. Only IDs 1 and 4 reach z = 5.
    assert_eq!(run(&mut e, 1.), [1, 0, 4, 0]);
    assert_eq!(e.mem.u32(stack), root + 16);
    for off in [0, 4, 8, 12] {
        assert_eq!(e.mem.f32(stack + 16 + off), 0.);
        assert!((e.mem.f32(stack + 32 + off) - 8.).abs() < 1e-5);
        assert_eq!(e.mem.u32(stack + 48 + off), u32::MAX);
    }
    // With a y split, the second child begins at 4, past the new endpoint y = 3.
    e.mem.set_u32(root, 0x8000_0009);
    e.mem.set_u16(entries + 10, 39321);
    e.mem.set_u16(entries + 48 + 2, 26214);
    assert_eq!(run(&mut e, 0.25), [1, 0]);
    // The same limit cannot hide the second box in a single leaf.
    e.mem.set_u32(root, 0);
    e.mem.set_u32(root + 4, 2);
    e.mem.set_u16(entries + 2, 13107);
    e.mem.set_u16(entries + 10, 19661);
    e.mem.set_u16(entries + 18, 45875);
    e.mem.set_u16(entries + 26, 52428);
    e.mem.set_u16(entries + 28, 65535);
    assert_eq!(run(&mut e, 0.25), [1, 0, 2, 0]);

    // The scalar casts use the same split halves, with one xyz vector per endpoint.
    e.mem.set_u32(root, 0x8000_0008);
    e.mem.set_u32(root + 4, (39321 << 16) | 26214);
    e.mem.set_u32(root + 12, 1);
    e.mem.set_u32(root + 20, 1);
    e.mem.set_f32(from + 4, 1.);
    e.mem.set_f32(to + 4, 9.);
    e.put_vtable(0x0900_0000, &[0, 0x0900_0010, 0x0900_0020, 0x0900_0030]);
    e.register(0x0900_0010, |_, _| Ret::default());
    e.register(0x0900_0020, |_, _| Ret::default());
    // D98CFD and D994AC load the node words before the fraction callback can change them.
    let mut first = true;
    e.register_double(0x0900_0030, move |e, _| {
        if first {
            e.mem.set_u32(root + 4, 0);
            first = false;
        } else {
            e.mem.set_u32(root + 20, 0);
        }
        1.0f64.into_ret()
    });
    e.call_log = Some(vec![]);
    cast(&mut e, done, tree, from, to, collector);
    let ids: Vec<_> = e
        .call_log
        .take()
        .unwrap()
        .into_iter()
        .filter(|(addr, _)| *addr == 0x0900_0010)
        .map(|(_, args)| args[2])
        .collect();
    assert_eq!(ids, [1, 4]);
}
