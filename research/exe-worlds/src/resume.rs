//! What a run that was cut short leaves in its files, taken out before the next one adds to them.

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead as _, BufReader, BufWriter, ErrorKind, Write as _};
use std::path::Path;

fn open(path: &Path) -> Option<File> {
    match File::open(path) {
        Ok(file) => Some(file),
        Err(why) if why.kind() == ErrorKind::NotFound => None,
        Err(why) => panic!("{}: {why}", path.display()),
    }
}

/// Keeps the whole lines of the file that `keep` wants.
fn keep_lines(path: &Path, keep: impl Fn(&[u8]) -> bool) {
    let Some(file) = open(path) else { return };
    let kept = path.with_extension("tmp");
    let copy = || -> std::io::Result<()> {
        let (mut from, mut to) = (BufReader::new(file), BufWriter::new(File::create(&kept)?));
        let mut line = Vec::new();
        while from.read_until(b'\n', &mut line)? > 0 {
            if line.ends_with(b"\n") && keep(&line) {
                to.write_all(&line)?;
            }
            line.clear();
        }
        to.into_inner()?.sync_all()?;
        std::fs::rename(&kept, path)
    };
    copy().unwrap_or_else(|why| panic!("{}: {why}", path.display()));
}

/// Takes out a last line that was not written to its end.
pub fn drop_half_line(path: &Path) {
    keep_lines(path, |_| true);
}

/// Keeps the lines that start with the address of one of `functions`.
pub fn keep_functions(path: &Path, functions: &HashSet<u32>) {
    keep_lines(path, |line| {
        (line.get(..8))
            .and_then(|at| u32::from_str_radix(std::str::from_utf8(at).ok()?, 16).ok())
            .is_some_and(|at| functions.contains(&at))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(name: &str, text: &str, change: impl Fn(&Path)) -> String {
        let path = std::env::temp_dir().join(format!("exe-worlds-{}-{name}", std::process::id()));
        std::fs::write(&path, text).unwrap();
        change(&path);
        let left = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        left
    }

    #[test]
    fn worlds_of_an_attempt_cut_short_go() {
        // 00401000 was under way beside 00402000, which finished; its last line is half written.
        let text = "00401000\tseed 1\n00401000\tseed 2\n00402000\tseed 1\n00401000\tse";
        let done = HashSet::from([0x0040_2000]);
        let left = after("worlds.tsv", text, |path| keep_functions(path, &done));
        assert_eq!(left, "00402000\tseed 1\n");
    }

    #[test]
    fn a_half_written_line_goes() {
        let text = "00401000\tequal\n00402000\teq";
        assert_eq!(
            after("functions.tsv", text, drop_half_line),
            "00401000\tequal\n"
        );
    }

    #[test]
    fn a_first_run_has_no_files() {
        drop_half_line(Path::new("no such folder/functions.tsv"));
    }
}
