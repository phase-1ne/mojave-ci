use super::{ansi_bytes, code_page, ntfs_key};

/// Whether `name` matches the wildcard `pattern` as Windows' file search matches a long name
/// (both compared without case): `*` any run of characters, `?` one character or, at the end
/// of the name or before a dot, none (`*.ES?` finds `e.es`, measured).
///
/// Both are the ANSI calls' bytes, matched on their Unicode form ([`code_page::to_wide`]) as
/// Windows matches a pattern: `?` takes one character (a double-byte character is one), and
/// case is folded as NTFS folds it ([`ntfs_key`]). For ASCII this is the byte match it was.
pub(super) fn wild_match(pattern: &[u8], name: &[u8]) -> bool {
    let wide = |b: &[u8]| -> Vec<u16> {
        if b.is_ascii() {
            b.iter().map(|&c| u16::from(c)).collect()
        } else {
            code_page::to_wide(b)
        }
    };
    wild_units(&ntfs_key(&wide(pattern)), &ntfs_key(&wide(name)))
}

/// [`wild_match`] on upper-cased UTF-16 units.
fn wild_units(pattern: &[u16], name: &[u16]) -> bool {
    const STAR: u16 = b'*' as u16;
    const ANY: u16 = b'?' as u16;
    const DOT: u16 = b'.' as u16;
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(&STAR), _) => {
            wild_units(&pattern[1..], name) || (!name.is_empty() && wild_units(pattern, &name[1..]))
        }
        (Some(&ANY), None) => wild_units(&pattern[1..], name),
        (Some(&ANY), Some(&DOT)) => {
            wild_units(&pattern[1..], name) || wild_units(&pattern[1..], &name[1..])
        }
        (Some(&ANY), Some(_)) => wild_units(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) => p == n && wild_units(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// Whether `name` needs an 8.3 short name (more than 8 characters before the extension or 3
/// after it, more than one dot, or a character a short name cannot hold) and, when it does,
/// the extension of that short name: the first three characters of its last extension, upper
/// case, with spaces left out (`d.esmx` is `D6104~1.ESM`, measured). The rest of a short name is
/// a hash Windows makes (for a name made in this run: [`super::short_name`]).
#[cfg(any(windows, test))]
pub(super) fn short_extension(name: &str) -> Option<String> {
    let dots = name.matches('.').count();
    let (base, extension) = match name.rfind('.') {
        Some(at) => (&name[..at], &name[at + 1..]),
        None => (name, ""),
    };
    let unusual = |c: char| c == ' ' || "+,;=[]".contains(c) || !c.is_ascii();
    let needs = base.len() > 8 || extension.len() > 3 || dots > 1 || name.chars().any(unusual);
    if !needs {
        return None;
    }
    Some(
        extension
            .chars()
            .filter(|&c| c != ' ')
            .take(3)
            .collect::<String>()
            .to_ascii_uppercase(),
    )
}

/// Whether a search pattern finds `name`. On Windows the measured matcher of a volume that keeps
/// 8.3 short names ([`search_finds_with_short_names`]: the default for a Windows system drive).
/// Elsewhere its long name only ([`search_finds_long_names`]): a Linux or macOS file system
/// keeps no short names, so a search answers as Windows answers one on a volume where 8.3 name
/// creation is turned off (`fsutil 8dot3name set`, an ordinary Windows setting per volume), where
/// only long names are matched. This
/// never stops the run off Windows (the first Linux start stopped on `ClassicPack*.bsa` over
/// `CaravanPack - Main.bsa`, 2026-11-17).
pub(super) fn search_finds(pattern: &[u8], name: &str, shown: &str) -> bool {
    #[cfg(windows)]
    {
        search_finds_with_short_names(pattern, name, shown)
    }
    #[cfg(not(windows))]
    {
        let _ = shown;
        search_finds_long_names(pattern, name)
    }
}

/// Whether a search pattern finds `name` by its long name alone ([`wild_match`], the measured
/// matcher), as on a volume without 8.3 short names ([`search_finds`]), with the two rewrites
/// Windows' search makes of a pattern before matching (kernelbase turns them into its DOS
/// wildcards; on Windows the port's listing is Windows' own, so this is for other systems): a
/// pattern of exactly `*.*` is `*` (it also finds a name with no dot), and a pattern ending in a
/// dot finds a name with no extension (`readme.` finds `readme`; `*.` finds only names with no
/// dot).
#[cfg(any(not(windows), test))]
pub(super) fn search_finds_long_names(pattern: &[u8], name: &str) -> bool {
    let bytes = ansi_bytes(name);
    if pattern == b"*.*" {
        return wild_match(b"*", &bytes);
    }
    match pattern.strip_suffix(b".") {
        Some(stem) if !stem.is_empty() && !stem.iter().all(|&b| b == b'.') => {
            let no_dot = !bytes.contains(&b'.');
            (wild_match(stem, &bytes) && (no_dot || !stem.contains(&b'*')))
                || wild_match(pattern, &bytes)
        }
        _ => wild_match(pattern, &bytes),
    }
}

/// Whether a search pattern finds `name` on a volume that keeps 8.3 short names: its long name,
/// or its short name where the parts of it that are known decide (measured on Windows: `*.esm`
/// finds `d.esmx` through `D6104~1.ESM`, not `c.esm.bak`; `?.esm` does not find `a b.esm`,
/// `ABE286~1.ESM`). A short name is its extension ([`short_extension`]), then a base of at least
/// three characters (`X~1`) whose first character is the long name's first one other than a
/// space or a dot, upper case (the rest may be a hash Windows makes: `D6104~1`). A pattern the
/// known parts cannot decide stops the run as not provided: on Windows only the game's own files
/// of this run reach it (the player's files are listed by Windows' own search, [`super::listing`]).
#[cfg(any(windows, test))]
pub(super) fn search_finds_with_short_names(pattern: &[u8], name: &str, shown: &str) -> bool {
    if wild_match(pattern, &ansi_bytes(name)) {
        return true;
    }
    if name == "." || name == ".." {
        return false;
    }
    let Some(extension) = short_extension(name) else {
        return false;
    };
    let (base_pattern, extension_pattern): (&[u8], &[u8]) =
        match pattern.iter().rposition(|&b| b == b'.') {
            Some(at) => (&pattern[..at], &pattern[at + 1..]),
            None => (pattern, b""),
        };
    if !wild_match(extension_pattern, extension.as_bytes()) {
        return false;
    }
    if base_pattern == b"*" {
        return true;
    }
    let known: Vec<u8> = name
        .bytes()
        .filter(|&b| b != b' ' && b != b'.')
        .take(1)
        .map(|b| b.to_ascii_uppercase())
        .collect();
    let literal: Vec<u8> = base_pattern
        .iter()
        .take_while(|&&b| b != b'*' && b != b'?')
        .map(|b| b.to_ascii_uppercase())
        .collect();
    if literal.iter().zip(&known).any(|(a, b)| a != b) {
        return false;
    }
    if !base_pattern.contains(&b'*') && base_pattern.len() < 3 {
        return false;
    }
    panic!("FindFirstFileA(\"{shown}\"): matching the short name of \"{name}\" is not provided")
}

#[cfg(test)]
mod wildcard_tests {
    use super::{search_finds_long_names, search_finds_with_short_names, short_extension};
    use crate::files::{tests_changed_directories::scratch, INVALID_HANDLE_VALUE};
    use crate::Engine;

    #[test]
    fn a_question_mark_can_skip_or_consume_a_dot() {
        for (pattern, name, found) in [
            (&b"A?.TXT"[..], "A.TXT", true),
            (b"A?TXT", "A.TXT", true),
            (b"A?TXT", "A12.TXT", false),
        ] {
            assert_eq!(search_finds_long_names(pattern, name), found);
            assert_eq!(search_finds_with_short_names(pattern, name, "test"), found);
        }
    }

    #[test]
    fn only_the_short_extension_omits_spaces_and_stops_at_three_letters() {
        let name = "long name.e s m x";
        assert_eq!(short_extension(name).as_deref(), Some("ESM"));
        assert!(search_finds_with_short_names(b"*.esm", name, "test"));
        assert!(!search_finds_long_names(b"*.esm", name));
    }

    #[test]
    fn a_question_mark_before_a_dot_through_the_search_slots() {
        const FIND_FIRST_FILE: u32 = 0x00fd_f070;
        const FIND_NEXT_FILE: u32 = 0x00fd_f068;
        const FIND_CLOSE: u32 = 0x00fd_f064;
        crate::imports();
        let mut e = Engine::new();
        let imports = [
            (FIND_FIRST_FILE, "FindFirstFileA"),
            (FIND_NEXT_FILE, "FindNextFileA"),
            (FIND_CLOSE, "FindClose"),
        ]
        .map(|(slot, name)| engine_core::exe::Import {
            slot,
            dll: "KERNEL32.dll".into(),
            name: name.into(),
        });
        assert_eq!(e.register_imports(&imports), imports.len());
        let dir = scratch("wildcard", &[("A.TXT", 0), ("A12.TXT", 0)]);
        e.kernel.current_directory = dir.as_bytes().to_vec();
        let path = e.mem.alloc(16);
        let data = e.mem.alloc(0x140);
        e.mem.set_cstr(path, b"A?.TXT");
        e.kernel.last_error = 203;
        let search = e.call(FIND_FIRST_FILE, &[path, data]).u32();
        assert_ne!(search, INVALID_HANDLE_VALUE);
        assert_eq!(e.mem.cstr(data + 0x2c), b"A.TXT");
        assert_eq!(e.kernel.last_error, 203);
        assert_eq!(e.call(FIND_NEXT_FILE, &[search, data]).u32(), 0);
        assert_eq!(e.kernel.last_error, 18);
        assert_eq!(e.call(FIND_CLOSE, &[search]).u32(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
