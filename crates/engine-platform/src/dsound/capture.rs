use super::{
    create_result, distortion_ok, fixed_table, format_bytes, frequency_ok, hex_string, pan_ok,
    volume_ok, Kind, Table, CAPTURE_HINT, DSBCAPS_CTRL3D, DSBCAPS_CTRLFX, DSBCAPS_CTRLPAN,
    DSBCAPS_LOCSOFTWARE, DSBCAPS_SIZE, DSERR_CONTROLUNAVAIL, DSERR_INVALIDPARAM, DSERR_NODRIVER,
    DS_OK, E_NOINTERFACE,
};

fn hex(text: &str) -> u32 {
    u32::from_str_radix(text, 16)
        .unwrap_or_else(|_| panic!("a hex word in the sound table: {text}"))
}

fn words(text: &str) -> Vec<u32> {
    text.split(' ').filter(|w| !w.is_empty()).map(hex).collect()
}

fn bytes(text: &str) -> Vec<u8> {
    (0..text.len() / 2)
        .map(|i| u8::from_str_radix(&text[2 * i..2 * i + 2], 16).expect("hex bytes"))
        .collect()
}

impl Table {
    /// Parses and checks a capture: a line this layer does not know, or a table cut short, stops
    /// the run; the lines whose answers disagree with the layer's rules are counted
    /// ([`Table::differ`], [`super::load_table`] decides).
    pub fn parse(text: &str) -> Table {
        let mut t = Table::default();
        let mut ended = false;
        for line in text.lines().filter(|l| !l.is_empty()) {
            let f: Vec<&str> = line.split('\t').collect();
            let field = |i: usize| *f.get(i).unwrap_or(&"");
            match f[0] {
                "DsCreate" => t.create = hex(field(2)),
                "DsCooperativeLevel" => {
                    t.cooperative.insert(hex(field(1)), hex(field(2)));
                }
                "DsCaps" => t.caps = (hex(field(2)), bytes(field(3))),
                "DsPrimary" => t.primary = hex(field(2)),
                "DsListener" => {
                    let r = words(field(2));
                    t.listener = (r[0], bytes(field(3)));
                }
                "DsBuffer" => t.check_buffer(line, &f),
                "DsFx" => t.check_effect(line, &f),
                "DsSet" => t.check_setting(line, &f),
                "DsCursor" => {}
                "DsEnd" => ended = true,
                other => panic!("the sound table has a line this layer does not know: {other}"),
            }
        }
        assert!(
            ended,
            "the sound table is cut short (no DsEnd): {CAPTURE_HINT}"
        );
        t
    }

    /// The captured answers no rule gives, against Windows' own (`windows`, [`super::FIXED_TABLE`]):
    /// each effect's `SetFX` result, result code and `GetObjectInPath` result for the same
    /// (effect, `DSBCAPS_CTRLFX`), and, with a device, the cooperative levels' and the listener's
    /// results. Each one that differs is a difference ([`Table::differ`]): Wine accepts the I3DL2
    /// reverb, which Windows 11 does not have (`REGDB_E_CLASSNOTREG`), and the layer provides no
    /// reverb (#957's review).
    fn differ_from_windows(&mut self, windows: &Table) {
        let effects: Vec<_> = self.effects.iter().map(|(k, v)| (k.clone(), *v)).collect();
        for ((name, fx), got) in effects {
            if let Some(&want) = windows.effects.get(&(name.clone(), fx)) {
                if got != want {
                    self.differ(
                        &format!(
                            "DsFx {name} (CTRLFX {fx}) {:x} {:x} {:x}",
                            got.0, got.1, got.2
                        ),
                        format!("SetFX answers {:x} {:x} {:x}", want.0, want.1, want.2),
                    );
                }
            }
        }
        if self.create != DS_OK {
            return;
        }
        let levels: Vec<_> = self.cooperative.iter().map(|(l, r)| (*l, *r)).collect();
        for (level, got) in levels {
            if let Some(&want) = windows.cooperative.get(&level) {
                if got != want {
                    self.differ(
                        &format!("DsCooperativeLevel {level:x} {got:x}"),
                        format!("SetCooperativeLevel answers {want:x}"),
                    );
                }
            }
        }
        if self.listener.0 != windows.listener.0 {
            let got = self.listener.0;
            self.differ(
                &format!("DsListener {got:x}"),
                format!("the listener answers {:x}", windows.listener.0),
            );
        }
    }

    /// A captured line whose answer is not the layer's rule's: counted, the first one kept for
    /// the log ([`super::load_table`]).
    fn differ(&mut self, line: &str, rule: impl std::fmt::Display) {
        self.differing += 1;
        if self.first_difference.is_none() {
            self.first_difference = Some((rule.to_string(), line.to_string()));
        }
    }

    fn check_buffer(&mut self, line: &str, f: &[&str]) {
        let w = words(f[1]);
        let kind: Kind = (w[0], w[1] != 0, w[2] as u16, w[3] as u16, w[4], w[5] as u16);
        let size = w[6];
        let result = hex(f[2]);
        let want = create_result(kind, size);
        if result != want {
            self.differ(line, format!("CreateSoundBuffer answers {want:x}"));
            return;
        }
        if (result as i32) < 0 {
            return;
        }
        // The new buffer as the layer makes it.
        let caps = bytes(f[3]);
        if caps.len() < 20 {
            self.differ(line, "a new buffer's caps, format, state and interfaces");
            return;
        }
        let read = |b: &[u8], o: usize| u32::from_le_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
        let (flags, _, tag, channels, rate, bits) = kind;
        let align = u32::from(channels) * u32::from(bits) / 8;
        let format = format_bytes(tag, channels, rate, bits);
        let state = words(f[5]);
        let queries = words(f[6]);
        let three_d = if flags & DSBCAPS_CTRL3D != 0 {
            DS_OK
        } else {
            E_NOINTERFACE
        };
        let ok = read(&caps, 0) == DSBCAPS_SIZE
            && read(&caps, 4) == flags | DSBCAPS_LOCSOFTWARE
            && read(&caps, 8) == size
            && read(&caps, 12) == 0
            && read(&caps, 16) == 0
            && f[4] == format!("{} 12", hex_string(&format))
            && state == [rate, 0, 0, 0]
            && queries == [DS_OK, three_d];
        if !ok || align == 0 {
            self.differ(line, "a new buffer's caps, format, state and interfaces");
        }
    }

    fn check_effect(&mut self, line: &str, f: &[&str]) {
        let w: Vec<&str> = f[1].split(' ').collect();
        if f[2].starts_with("create") {
            return;
        }
        let flags = hex(w[1]);
        let key = (w[0].to_string(), flags & DSBCAPS_CTRLFX != 0);
        let value = (hex(f[2]), hex(f[3]), hex(f[4]));
        if let Some(old) = self.effects.insert(key.clone(), value) {
            if old != value {
                self.effects.insert(key, old);
                self.differ(line, "the same effect answers the same for every format");
            }
        }
    }

    /// Checks a `DsSet` line against the layer's rules.
    fn check_setting(&mut self, line: &str, f: &[&str]) {
        if let Some(want) = setting_rule(line, f) {
            // The 3D buffer's defaults line has two results (the query's and `GetAllParameters`').
            let result = hex(f[2].split(' ').next().unwrap_or_default());
            if result != want {
                self.differ(line, format!("answers {want:x}"));
            }
        }
    }
}

/// The answer the layer's rules give a `DsSet` line's setting; `None` for the settings no rule
/// answers (locks, the 3D buffer's and the listener's other settings, the reverb's presets).
fn setting_rule(line: &str, f: &[&str]) -> Option<u32> {
    let w: Vec<&str> = f[1].split(' ').collect();
    let ok = |good: bool| if good { DS_OK } else { DSERR_INVALIDPARAM };
    Some(match w.as_slice() {
        ["distortion", gain] => {
            let g = f32::from_bits(hex(gain));
            ok(distortion_ok([g, 0.0, 5000.0, 1135.0, 5000.0]))
        }
        [_, "volume", v] => ok(volume_ok(hex(v) as i32)),
        [flags, "pan", v] => {
            let has_pan = hex(flags) & DSBCAPS_CTRLPAN != 0;
            let v = hex(v) as i32;
            match (pan_ok(v), has_pan) {
                (false, _) => DSERR_INVALIDPARAM,
                (true, false) => DSERR_CONTROLUNAVAIL,
                (true, true) => DS_OK,
            }
        }
        [_, "frequency", v] => ok(frequency_ok(hex(v))),
        ["3dbuffer", "mindistance" | "maxdistance", v] => ok(f32::from_bits(hex(v)) > 0.0),
        [_, "lock", ..]
        | [_, "unlock"]
        | ["3dbuffer", ..]
        | ["listener", ..]
        | ["i3dl2preset", _] => return None,
        _ => panic!("the sound table has a setting this layer does not know: {line}"),
    })
}

/// The table [`super::load_table`] answers the game with: `captured`, or, when it disagrees with the
/// layer's rules, [`fixed_table`] with the capture's sound device or none (`say` gets the line).
pub(super) fn answering(mut captured: Table, say: impl FnOnce(String)) -> Table {
    captured.differ_from_windows(&Table::parse(&fixed_table(true)));
    let Some((rule, line)) = &captured.first_difference else {
        return captured;
    };
    let device = captured.create != DSERR_NODRIVER;
    say(format!(
        "sound: {} line(s) of the sound table were answered otherwise than Windows' own \
         DirectSound answers them (the first: {rule}: {}): another DirectSound answered the \
         capture on this PC; the game is answered as Windows' own DirectSound answers{}, and its \
         sound is mixed and played as always",
        captured.differing,
        line.replace('\t', " "),
        if device { "" } else { " (no sound device)" }
    ));
    let fixed = Table::parse(&fixed_table(device));
    debug_assert_eq!(fixed.differing, 0, "the fixed table follows the rules");
    fixed
}

#[cfg(test)]
mod capture_tests {
    use super::answering;
    use crate::abi::RetVal;
    use crate::dsound::{fixed_table, load_table, Table};
    use crate::Engine;

    #[test]
    #[should_panic(expected = "the sound table is cut short (no DsEnd)")]
    fn a_cursor_line_does_not_end_the_table() {
        Table::parse("DsCursor\n");
    }

    #[test]
    #[should_panic(expected = "the sound table has a line this layer does not know: DsOther")]
    fn an_unknown_line_before_the_end_stops() {
        Table::parse("DsOther\nDsEnd\n");
    }

    #[test]
    #[should_panic(expected = "the sound table has a line this layer does not know: DsOther")]
    fn an_unknown_line_after_the_end_stops() {
        Table::parse("DsEnd\nDsOther\n");
    }

    /// Without pan control, 10001 is out of range and 10000 lacks the control.
    #[test]
    fn pan_checks_the_range_before_the_control() {
        let right = Table::parse(
            "DsSet\t302b0 pan 2711\t80070057\t0\n\
             DsSet\t302b0 pan 2710\t8878001e\t0\nDsEnd\n",
        );
        assert_eq!(right.differing, 0);
        let first = "DsSet\t302b0 pan 2711\t0\t0";
        let wrong = Table::parse(&format!("{first}\nDsSet\t302b0 pan 2710\t0\t0\nDsEnd\n"));
        assert_eq!(wrong.differing, 2);
        let (rule, line) = wrong.first_difference.as_ref().unwrap();
        assert_eq!(rule, "answers 80070057");
        assert_eq!(line, first);

        let mut warnings = Vec::new();
        let fixed = answering(wrong, |line| warnings.push(line));
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("2 line(s)"));
        assert!(warnings[0].contains("answers 80070057"));
        assert!(!warnings[0].contains('\t'));
        assert_eq!(fixed.differing, 0);
        assert_eq!(fixed.create, 0);
        assert_eq!(fixed.effect("distortion", true), (0, 2, 0));
    }

    const CREATE: u32 = 0x00fd_f034;

    fn with_device(present: bool) -> Engine {
        let mut e = Engine::new();
        let import = crate::exe::Import {
            slot: CREATE,
            dll: "DSOUND.dll".into(),
            name: "#11".into(),
        };
        assert_eq!(e.register_imports(&[import]), 1);
        load_table(&mut e, &fixed_table(present));
        e
    }

    #[test]
    fn the_import_clears_the_output_without_a_device() {
        let mut e = with_device(false);
        let out = e.mem.alloc(4);
        e.mem.set_u32(out, 0x55);
        assert_eq!(e.call(CREATE, &[0, out, 0]).u32(), 0x8878_0078);
        assert_eq!(e.mem.u32(out), 0);
    }

    /// Every slot has a word, even where a call would stop.
    fn slots(e: &Engine, table: u32, base: u32, count: u32, provided: &[u32]) {
        for slot in 0..count {
            let code = base + 4 * slot;
            assert_eq!(e.mem.u32(table + 4 * slot), code, "slot {slot} of {base:x}");
            assert_eq!(e.is_registered(code), provided.contains(&slot), "{code:x}");
        }
    }

    #[test]
    fn the_import_registers_the_sound_slots_only_once() {
        let mut e = with_device(true);
        let out = e.mem.alloc(4);
        assert_eq!(e.call(CREATE, &[0, out, 0]).u32(), 0);
        let device = e.mem.u32(out);
        assert_ne!(device, 0);
        let table = e.mem.u32(device);
        assert_eq!(e.mem.u32(table + 12), 0x7e00_040c);
        let sound = &state_ref!(e).sound;
        assert_eq!(table, sound.sound_vtable);
        slots(&e, table, 0x7e00_0400, 12, &[0, 1, 2, 3, 4, 6, 8]);
        slots(
            &e,
            sound.buffer_vtable,
            0x7e00_0500,
            24,
            &[
                0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 11, 12, 13, 15, 16, 17, 18, 19, 21, 23,
            ],
        );
        slots(
            &e,
            sound.listener_vtable,
            0x7e00_0600,
            18,
            &[0, 1, 2, 3, 7, 10, 11, 12, 13, 14, 15, 16, 17],
        );
        slots(
            &e,
            sound.buffer3d_vtable,
            0x7e00_0700,
            21,
            &[0, 1, 2, 16, 17, 19, 20],
        );
        slots(&e, sound.distortion_vtable, 0x7e00_0780, 5, &[0, 1, 2, 3]);

        e.register(0x7e00_0410, |_, _| 0x1234u32.into_ret());
        assert_eq!(e.call(CREATE, &[0, out, 0]).u32(), 0);
        let second = e.mem.u32(out);
        assert_ne!(second, device);
        let caps = e.mem.alloc(0x60);
        e.mem.set_u32(caps, 0x60);
        assert_eq!(e.vcall(second, 0x10, &[caps]).u32(), 0x1234);
    }
}
