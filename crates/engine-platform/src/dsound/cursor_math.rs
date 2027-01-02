use super::{Steps, PERIOD_US};

/// Device periods from `start` to `now` (the platform clock's 10 ms steps).
pub(super) fn periods(start: u64, now: u64) -> u64 {
    now / PERIOD_US - start / PERIOD_US
}

/// The hundredths of a frame a position `part` hundredths past a whole frame is past one after
/// `n` periods at `frequency`.
pub(super) fn part_after(part: u32, n: u64, frequency: u32) -> u32 {
    ((u64::from(part) + n * u64::from(frequency)) % 100) as u32
}

/// A buffer playing through the first converter: its write cursor `n` periods after `start`
/// (frames counted on round it): from `base`, its position `part` hundredths past a whole frame,
/// at `frequency`, rounded up, with the lead of a `first` Play ([`Steps`]). Measured: the first
/// Play (`dsound-capture` `cursors`, `replays`, `setpos`, `endphase`, `endstop`, `freqphase`), a
/// later Play after it ended, a `Stop` or a `SetCurrentPosition` (`replays`, 2026-10-30), moved
/// while it plays, stopped, ended or retuned (2026-10-31, `setpos`, `endphase`, `freqphase`): on
/// by the steps it was taking.
pub(super) fn write_after(
    base: u64,
    first: bool,
    part: u32,
    frequency: u32,
    steps: Steps,
    n: u64,
) -> u64 {
    let (f, part) = (u64::from(frequency), u64::from(part));
    let lead = if first { steps.lead(n) } else { 0 };
    base + (part + n * f).div_ceil(100) - part.div_ceil(100) + lead
}

/// The period of its `Play` in which a playing buffer that does not loop ends: the first in which
/// its write cursor reaches `end` (measured, [`super::cursors`]), at most `now_n` (where it is known to
/// have).
pub(super) fn end_period(at: impl Fn(u64) -> u64, end: u64, now_n: u64) -> u64 {
    let (mut lo, mut hi) = (0, now_n);
    while lo < hi {
        let mid = lo + (hi - lo) / 2;
        if at(mid) >= end {
            hi = mid;
        } else {
            lo = mid + 1;
        }
    }
    lo
}

#[cfg(test)]
mod cursor_tests {
    use super::*;

    #[test]
    fn periods_count_clock_boundaries() {
        assert_eq!(periods(9_999, 10_000), 1);
        assert_eq!(periods(10_000, 19_999), 0);
    }

    #[test]
    fn the_fraction_carries_into_the_next_frame() {
        assert_eq!(part_after(99, 1, 22_050), 49);
    }

    #[test]
    fn only_the_first_dmo_play_leads_after_a_period() {
        assert_eq!(write_after(7, true, 99, 22_050, Steps::Dmo, 1), 261);
        assert_eq!(write_after(7, false, 99, 22_050, Steps::Dmo, 1), 228);
        assert_eq!(write_after(7, true, 99, 22_050, Steps::Pass, 1), 228);
        assert_eq!(write_after(7, true, 99, 22_050, Steps::Dmo, 0), 7);
    }

    #[test]
    fn the_first_period_to_reach_the_end_counts() {
        let at = |n: u64| [0, 254, 474, 695][n as usize];
        assert_eq!(end_period(at, 254, 3), 1);
        assert_eq!(end_period(at, 255, 3), 2);
        let flat = |n: u64| [0, 254, 254, 695][n as usize];
        assert_eq!(end_period(flat, 254, 3), 1);
    }
}
