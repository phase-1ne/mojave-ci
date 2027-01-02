use super::{Layout, Record, Which};

/// One stream's WAV file, whose sizes are written again every second, so a run that is killed
/// leaves a readable file.
pub(super) struct Wav {
    file: std::fs::File,
    frames: u64,
    rate: u32,
    layout: Layout,
    since_header: u64,
}

impl Wav {
    fn create(path: &std::path::Path, rate: u32, layout: Layout) -> std::io::Result<Wav> {
        let mut w = Wav {
            file: std::fs::File::create(path)?,
            frames: 0,
            rate,
            layout,
            since_header: 0,
        };
        w.header()?;
        Ok(w)
    }

    /// The WAV header: 32-bit float; on a layout other than two channels a
    /// `WAVE_FORMAT_EXTENSIBLE` one that names the speakers.
    fn header(&mut self) -> std::io::Result<()> {
        use std::io::{Seek, SeekFrom, Write};
        let block = 4 * u32::from(self.layout.channels);
        let data = (self.frames * u64::from(block)).min(u64::from(u32::MAX - 128)) as u32;
        let extensible = self.layout != Layout::STEREO;
        let mut h = Vec::with_capacity(68);
        h.extend_from_slice(b"RIFF");
        if extensible {
            let f = crate::sound_out::float_format(self.rate, self.layout);
            h.extend_from_slice(&(60 + data).to_le_bytes());
            h.extend_from_slice(b"WAVEfmt ");
            h.extend_from_slice(&40u32.to_le_bytes());
            h.extend_from_slice(&f);
        } else {
            h.extend_from_slice(&(36 + data).to_le_bytes());
            h.extend_from_slice(b"WAVEfmt ");
            h.extend_from_slice(&16u32.to_le_bytes());
            h.extend_from_slice(&3u16.to_le_bytes());
            h.extend_from_slice(&self.layout.channels.to_le_bytes());
            h.extend_from_slice(&self.rate.to_le_bytes());
            h.extend_from_slice(&(self.rate * block).to_le_bytes());
            h.extend_from_slice(&(block as u16).to_le_bytes());
            h.extend_from_slice(&32u16.to_le_bytes());
        }
        h.extend_from_slice(b"data");
        h.extend_from_slice(&data.to_le_bytes());
        let end = self.file.stream_position()?.max(h.len() as u64);
        self.file.seek(SeekFrom::Start(0))?;
        self.file.write_all(&h)?;
        self.file.seek(SeekFrom::Start(end))?;
        Ok(())
    }

    fn write(&mut self, out: &[f32]) {
        use std::io::Write;
        let bytes: Vec<u8> = out.iter().flat_map(|s| s.to_le_bytes()).collect();
        let _ = self.file.write_all(&bytes);
        let n = (out.len() / usize::from(self.layout.channels).max(1)) as u64;
        self.frames += n;
        self.since_header += n;
        if self.since_header >= u64::from(self.rate) {
            self.since_header = 0;
            let _ = self.header();
        }
    }
}

impl Record {
    /// `path` for the game's device's stream (every voice's on a two-channel endpoint) in
    /// `game`, and `FILE.own.wav` beside it for the platform layers' stream in `own`.
    pub(super) fn create(
        path: &std::path::Path,
        rate: u32,
        game: Layout,
        own: Option<Layout>,
    ) -> std::io::Result<Record> {
        let own = match own {
            Some(l) => Some(Wav::create(&path.with_extension("own.wav"), rate, l)?),
            None => None,
        };
        Ok(Record {
            log: std::fs::File::create(path.with_extension("log"))?,
            started: std::time::Instant::now(),
            path: path.to_path_buf(),
            game: Wav::create(path, rate, game)?,
            own,
            repeatable: false,
        })
    }

    /// The game's device's stream was opened again in `layout`: its frames go on in
    /// `FILE.Nch.wav`.
    pub(super) fn reopened(&mut self, layout: Layout) {
        let _ = self.game.header();
        let path = self
            .path
            .with_extension(format!("{}ch.wav", layout.channels));
        match Wav::create(&path, self.game.rate, layout) {
            Ok(w) => {
                self.note(&format!("recording on in {}", path.display()));
                self.game = w;
            }
            Err(err) => self.note(&format!("cannot record to {}: {err}", path.display())),
        }
    }

    /// Every stream's header rewritten with the frames written so far.
    pub(super) fn finish(&mut self) {
        let _ = self.game.header();
        if let Some(w) = &mut self.own {
            let _ = w.header();
        }
    }

    pub(super) fn write(&mut self, which: Which, out: &[f32]) {
        match which {
            Which::Game => self.game.write(out),
            Which::Own => {
                if let Some(w) = &mut self.own {
                    w.write(out);
                }
            }
        }
    }

    /// One line of the log: the time since the output started (ms), the frames of the game's
    /// device's stream recorded so far, and `what`.
    pub(super) fn note(&mut self, what: &str) {
        use std::io::Write;
        let ms = if self.repeatable {
            0
        } else {
            self.started.elapsed().as_millis()
        };
        let _ = writeln!(self.log, "{ms}\t{}\t{what}", self.game.frames);
    }
}

#[cfg(test)]
mod recording_tests {
    use super::{Layout, Record, Which};
    use std::fs;

    fn directory(name: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("nv-rs-record-{name}-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        dir
    }

    #[test]
    fn reopening_starts_the_game_frame_count_again_in_a_new_wav() {
        let dir = directory("reopen");
        let path = dir.join("game.wav");
        let next = dir.join("game.8ch.wav");
        let game = [0.25, -0.5];
        let own = [-0.75, 0.125, 0.5, -1.0];
        let surround = [1.0, -0.25, 0.75, -0.125, 0.5, -0.75, 0.25, -0.5];
        let mut r = Record::create(&path, 48_000, Layout::STEREO, Some(Layout::STEREO)).unwrap();
        r.repeatable = true;
        r.write(Which::Game, &game);
        r.write(Which::Own, &own);
        r.reopened(Layout {
            channels: 8,
            mask: 0x63f,
        });
        r.note("next");
        r.write(Which::Game, &surround);
        r.finish();
        drop(r);

        let first = fs::read(&path).unwrap();
        let other = fs::read(dir.join("game.own.wav")).unwrap();
        let last = fs::read(&next).unwrap();
        let log = fs::read_to_string(dir.join("game.log")).unwrap();
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(&first[40..44], &8u32.to_le_bytes());
        assert_eq!(&first[44..], game.map(f32::to_le_bytes).concat());
        assert_eq!(&other[40..44], &16u32.to_le_bytes());
        assert_eq!(&other[44..], own.map(f32::to_le_bytes).concat());
        assert_eq!(&last[40..44], &0x63fu32.to_le_bytes());
        assert_eq!(&last[64..68], &32u32.to_le_bytes());
        assert_eq!(&last[68..], surround.map(f32::to_le_bytes).concat());
        assert_eq!(
            log,
            format!("0\t1\trecording on in {}\n0\t0\tnext\n", next.display())
        );
    }

    #[test]
    fn the_wav_size_is_rewritten_at_one_second_before_finish() {
        let dir = directory("size");
        let path = dir.join("game.wav");
        let mut r = Record::create(&path, 48_000, Layout::STEREO, None).unwrap();
        r.write(Which::Game, &vec![0.0; 47_999 * 2]);
        let before = fs::read(&path).unwrap();
        r.write(Which::Game, &[0.0, 0.0]);
        let at = fs::read(&path).unwrap();
        drop(r);
        fs::remove_dir_all(dir).unwrap();

        assert_eq!(&before[40..44], &0u32.to_le_bytes());
        assert_eq!(&at[40..44], &384_000u32.to_le_bytes());
    }
}
