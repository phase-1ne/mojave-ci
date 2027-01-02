use super::Voices;
use crate::mixer::Voice;

/// How far a playing voice goes in `us` microseconds: its own frequency's frames (the device's
/// rate `rate` for a voice at the device's rate), round its loop, or to its end (then it has
/// ended, as the mixer ends it).
pub(super) fn move_past(voice: &mut Voice, us: u64, rate: u32) {
    let step = frames_in(us, hz_of(voice, rate));
    move_frames(voice, step);
}

/// A voice's frequency: its own, or the device's `rate` for a voice at the device's rate.
fn hz_of(voice: &Voice, rate: u32) -> u32 {
    if voice.rate != 0 {
        voice.rate
    } else {
        rate
    }
}

/// Whole frames at `hz` in `us` microseconds (rounded down).
fn frames_in(us: u64, hz: u32) -> usize {
    (u128::from(us) * u128::from(hz) / 1_000_000) as usize
}

/// A playing voice moved on `step` frames, round its loop or to its end ([`move_past`]).
fn move_frames(voice: &mut Voice, step: usize) {
    let Some(at) = voice.position else {
        return;
    };
    if step == 0 {
        return;
    }
    let width = usize::from(voice.channels) * usize::from(voice.bits) / 8;
    let frames = voice.data.len().checked_div(width).unwrap_or(0);
    let next = at.saturating_add(step);
    let next = if next < frames {
        next
    } else if voice.looping && frames > 0 {
        next % frames
    } else {
        voice.position = None;
        return;
    };
    // As `SetCurrentPosition` moves a playing voice.
    if let Some(fx) = voice.fx.as_mut() {
        fx.start(&mut voice.data, next);
    }
    voice.move_to(next);
}

/// While the outs are parked: each playing voice moved on by the game's clock since the last
/// move (`Voices::parked_clock`) at its own frequency ([`move_past`]), so a voice plays through
/// the gap only for the time it was playing: one started, sought, stopped or played again during
/// the gap moves from then on, as it would have been heard. At every sound call ([`super::tick`]) and
/// once more when the new streams are put in place.
pub(super) fn move_parked(v: &mut Voices, clock: u64, rate: u32) {
    let Some((origin, last)) = v.parked_clock else {
        return;
    };
    // Whole frames counted from the park's origin, so calls microseconds apart lose nothing:
    // the frames between `last` and `clock` are those from the origin to `clock` less those to
    // `last`, however often this runs.
    let (now_us, last_us) = (clock.saturating_sub(origin), last.saturating_sub(origin));
    for at in v.playing.iter() {
        if let Some(voice) = v.all.get_mut(at) {
            let hz = hz_of(voice, rate);
            let step = frames_in(now_us, hz).saturating_sub(frames_in(last_us, hz));
            move_frames(voice, step);
        }
    }
    v.parked_clock = Some((origin, clock.max(last)));
}

#[cfg(test)]
mod voice_gap_tests {
    use super::*;

    #[test]
    fn sixty_milliseconds_at_22050_hz_move_a_voice_1323_frames() {
        let mut voice = Voice::new(vec![0; 2 * 22_050], 1, 16);
        voice.rate = 22_050;
        voice.start(0);
        move_past(&mut voice, 60_000, 48_000);
        assert_eq!(voice.position, Some(1_323));
    }

    fn one_second_at_1000_hz(at: usize) -> Voice {
        let mut voice = Voice::new(vec![0; 2 * 1_000], 1, 16);
        voice.rate = 1_000;
        voice.start(at);
        voice
    }

    #[test]
    fn only_listed_voices_advance_and_only_past_the_last_parked_clock() {
        let mut v = Voices::default();
        v.all.insert(1, one_second_at_1000_hz(0));
        v.all.insert(2, one_second_at_1000_hz(0));
        v.playing.push(1);
        v.parked_clock = Some((1_000, 1_000));
        for (clock, frame, last) in [
            (2_000, 1, 2_000),
            (1_500, 1, 2_000),
            (2_000, 1, 2_000),
            (3_000, 2, 3_000),
        ] {
            move_parked(&mut v, clock, 48_000);
            assert_eq!(v.all[&1].position, Some(frame));
            assert_eq!(v.all[&2].position, Some(0));
            assert_eq!(v.parked_clock, Some((1_000, last)));
        }
    }

    #[test]
    fn one_frame_past_the_last_wraps_or_ends_the_voice() {
        for (looping, want) in [(true, Some(0)), (false, None)] {
            let mut voice = one_second_at_1000_hz(999);
            voice.looping = looping;
            move_past(&mut voice, 1_000, 48_000);
            assert_eq!(voice.position, want);
        }
    }

    /// Parked voices lose nothing to many sound calls microseconds apart: 20,000 calls 3 us apart
    /// move a voice exactly as far as one call after the same 60 ms (whole frames counted from
    /// the park's origin).
    #[test]
    fn parked_voices_lose_nothing_to_many_small_calls() {
        let make = || {
            let mut v = Voices::default();
            let mut voice = Voice::new(vec![0; 2 * 48000], 1, 16);
            voice.rate = 22050;
            voice.start(0);
            v.all.insert(1, voice);
            v.playing.push(1);
            v.parked_clock = Some((1000, 1000));
            v
        };
        let (mut many, mut one) = (make(), make());
        let mut clock = 1000;
        for _ in 0..20_000 {
            clock += 3;
            move_parked(&mut many, clock, 48000);
        }
        move_parked(&mut one, clock, 48000);
        let want = frames_in(60_000, 22050);
        assert_eq!(one.all[&1].position, Some(want));
        assert_eq!(many.all[&1].position, Some(want));
    }

    /// A playing voice moved past a gap: round its loop, or to its end and stopped there; a voice
    /// at the device's rate moves by that rate.
    #[test]
    fn a_voice_moves_past_a_gap() {
        let mut v = Voice::new(vec![0; 2 * 1000], 1, 16);
        v.rate = 1000;
        v.looping = true;
        v.start(100);
        move_past(&mut v, 2_500_000, 48000);
        assert_eq!(v.position, Some(600));
        v.looping = false;
        move_past(&mut v, 300_000, 48000);
        assert_eq!(v.position, Some(900));
        move_past(&mut v, 200_000, 48000);
        assert_eq!(v.position, None, "ended");
        let mut w = Voice::new(vec![0; 2 * 48000], 1, 16);
        w.start(0);
        move_past(&mut w, 500_000, 48000);
        assert_eq!(w.position, Some(24000));
    }
}
