/// A stand-in code page for tests (other crates' too, with the feature `test-support`): its
/// conversions and the length of the character a byte starts.
#[cfg(any(test, feature = "test-support"))]
pub struct StandIn {
    pub to_wide: fn(&[u8]) -> Vec<u16>,
    pub to_ansi: fn(&[u16]) -> Vec<u8>,
    pub char_len: fn(&[u8]) -> usize,
}

#[cfg(any(test, feature = "test-support"))]
thread_local! {
    static STAND_IN: std::cell::Cell<Option<&'static StandIn>> =
        const { std::cell::Cell::new(None) };
}

/// Puts `page` in place of the system's code page on this thread (`None`: the system's).
#[cfg(any(test, feature = "test-support"))]
pub fn stand_in(page: Option<&'static StandIn>) {
    STAND_IN.with(|s| s.set(page));
}

#[cfg(any(test, feature = "test-support"))]
fn current() -> Option<&'static StandIn> {
    STAND_IN.with(std::cell::Cell::get)
}

/// Windows' measured page `number` (1251 or 1252: `crate::code_page`) as a stand-in.
#[cfg(feature = "test-support")]
pub fn measured(number: u32) -> &'static StandIn {
    fn page(number: u32) -> &'static crate::code_page::Page {
        crate::code_page::page(number).expect("a provided page")
    }
    static PAGES: [(u32, StandIn); 2] = [
        (
            1251,
            StandIn {
                to_wide: |b| page(1251).to_wide(b),
                to_ansi: |u| page(1251).to_ansi(u),
                char_len: |_| 1,
            },
        ),
        (
            1252,
            StandIn {
                to_wide: |b| page(1252).to_wide(b),
                to_ansi: |u| page(1252).to_ansi(u),
                char_len: |_| 1,
            },
        ),
    ];
    PAGES
        .iter()
        .find(|(n, _)| *n == number)
        .map(|(_, page)| page)
        .unwrap_or_else(|| panic!("code page {number} is not provided"))
}

/// Bytes of the code page as UTF-16 (`MultiByteToWideChar(CP_ACP, 0, ...)`).
pub fn to_wide(bytes: &[u8]) -> Vec<u16> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(page) = current() {
        return (page.to_wide)(bytes);
    }
    if bytes.is_ascii() {
        return bytes.iter().map(|&b| u16::from(b)).collect();
    }
    system::to_wide(bytes)
}

/// UTF-16 as the code page's bytes, as Windows' `...A` calls hand a name back
/// (`WideCharToMultiByte(CP_ACP, 0, ...)`: best fit where the page has a near character,
/// `?` where it has none; measured: `łodz.txt` is `lodz.txt`, `Жuk.txt` `?uk.txt`,
/// `日本.txt` `??.txt` on code page 1252). Every byte is given: a caller that has a field
/// of fixed size cuts it ([`super::write_names`]).
pub fn to_ansi(units: &[u16]) -> Vec<u8> {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(page) = current() {
        return (page.to_ansi)(units);
    }
    if units.iter().all(|&u| u < 0x80) {
        return units.iter().map(|&u| u as u8).collect();
    }
    system::to_ansi(units)
}

/// The length in bytes of the character `bytes` starts with: 2 for a lead byte of a
/// double-byte page followed by a byte, a UTF-8 sequence's length on the UTF-8 page, else 1.
pub fn char_len(bytes: &[u8]) -> usize {
    #[cfg(any(test, feature = "test-support"))]
    if let Some(page) = current() {
        return (page.char_len)(bytes).clamp(1, bytes.len().max(1));
    }
    match bytes.first() {
        Some(&b) if b >= 0x80 => system::char_len(bytes).clamp(1, bytes.len()),
        _ => 1,
    }
}

#[cfg(windows)]
mod system {
    extern "system" {
        fn MultiByteToWideChar(
            page: u32,
            flags: u32,
            text: *const u8,
            len: i32,
            out: *mut u16,
            cap: i32,
        ) -> i32;
        fn WideCharToMultiByte(
            page: u32,
            flags: u32,
            text: *const u16,
            len: i32,
            out: *mut u8,
            cap: i32,
            default: *const u8,
            used: *mut i32,
        ) -> i32;
        fn IsDBCSLeadByte(byte: u8) -> i32;
        fn GetACP() -> u32;
    }

    pub fn to_wide(bytes: &[u8]) -> Vec<u16> {
        if bytes.is_empty() {
            return Vec::new();
        }
        let mut out = vec![0u16; bytes.len() * 2];
        // SAFETY: `bytes` is read for its length; `out` has room for `cap` units (a code
        // page byte is at most one UTF-16 unit, two for a UTF-8 sequence's surrogates).
        let n = unsafe {
            MultiByteToWideChar(
                0,
                0,
                bytes.as_ptr(),
                bytes.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        out.truncate(n.max(0) as usize);
        out
    }

    pub fn to_ansi(units: &[u16]) -> Vec<u8> {
        if units.is_empty() {
            return Vec::new();
        }
        let mut out = vec![0u8; units.len() * 4];
        // SAFETY: `units` is read for its length; `out` has room for `cap` bytes (a UTF-16
        // unit is at most three code page bytes, UTF-8's); no default character or flag.
        let n = unsafe {
            WideCharToMultiByte(
                0,
                0,
                units.as_ptr(),
                units.len() as i32,
                out.as_mut_ptr(),
                out.len() as i32,
                std::ptr::null(),
                std::ptr::null_mut(),
            )
        };
        out.truncate(n.max(0) as usize);
        out
    }

    /// What the system's code page is, read once: UTF-8, or which bytes lead a double-byte
    /// character (none on a single-byte page such as 1252).
    fn lead_bytes() -> &'static (bool, [bool; 256]) {
        static LEAD: std::sync::OnceLock<(bool, [bool; 256])> = std::sync::OnceLock::new();
        LEAD.get_or_init(|| {
            // SAFETY: no arguments.
            let utf8 = unsafe { GetACP() } == 65001;
            let mut lead = [false; 256];
            for (b, l) in lead.iter_mut().enumerate() {
                // SAFETY: one byte, by value.
                *l = !utf8 && unsafe { IsDBCSLeadByte(b as u8) } != 0;
            }
            (utf8, lead)
        })
    }

    pub fn char_len(bytes: &[u8]) -> usize {
        let (utf8, lead) = lead_bytes();
        if *utf8 {
            super::utf8_len(bytes[0])
        } else if lead[usize::from(bytes[0])] {
            2
        } else {
            1
        }
    }
}

/// Off Windows the game's code page is 1252, Windows' Western page: Wine's for a Unix locale
/// of English or none (Wine 11.22, `dlls/ntdll/unix/env.c` `unix_to_win_locale`, lines
/// 638-660: `C` and `POSIX` are `en-US`, whose ANSI page is 1252), unless `NV_CODE_PAGE`
/// names 1250 or 1251 (`crate::code_page`, measured the same way). Both directions are Windows' own, measured (`cp1252_measured.tsv`: every byte
/// above 0x7F as `MultiByteToWideChar` turns it, and every character `WideCharToMultiByte`
/// gives a byte for, its best fit included; any other is `?`), so a name the listing gives
/// opens by the same bytes, as on Windows.
#[cfg(not(windows))]
mod system {
    /// The game's page (`crate::code_page::game_page`: 1252 unless `NV_CODE_PAGE` names 1250
    /// or 1251), by the same measured tables.
    pub fn to_wide(bytes: &[u8]) -> Vec<u16> {
        crate::code_page::game_page().to_wide(bytes)
    }

    pub fn to_ansi(units: &[u16]) -> Vec<u8> {
        crate::code_page::game_page().to_ansi(units)
    }

    /// The provided pages are single-byte pages.
    pub fn char_len(_: &[u8]) -> usize {
        1
    }
}

/// The length of the UTF-8 sequence a byte starts (1 for a byte that starts none).
#[cfg(any(windows, test))]
pub fn utf8_len(b: u8) -> usize {
    match b {
        0xc0..=0xdf => 2,
        0xe0..=0xef => 3,
        0xf0..=0xf7 => 4,
        _ => 1,
    }
}

/// Code page 1252 by Windows' measured tables (`crate::code_page`), for the tests that hold
/// it against Windows' own conversion and against names off Windows.
#[cfg(test)]
pub mod cp1252 {
    fn page() -> &'static crate::code_page::Page {
        crate::code_page::page(1252).expect("provided")
    }

    pub fn to_wide(bytes: &[u8]) -> Vec<u16> {
        page().to_wide(bytes)
    }

    pub fn to_ansi(units: &[u16]) -> Vec<u8> {
        page().to_ansi(units)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::tests_code_pages::{Page, CP1252, CP65001};
    use std::sync::mpsc::channel;

    #[test]
    fn character_lengths_follow_the_page_on_each_thread() {
        const BYTES: &[u8] = &[0xf0, 0x9f, 0x98, 0x80];
        let _utf8 = Page::new(&CP65001);
        let (send_length, length) = channel();
        let (done, wait) = channel();
        let other = std::thread::spawn(move || {
            let _western = Page::new(&CP1252);
            send_length.send(char_len(BYTES)).unwrap();
            wait.recv().unwrap();
        });

        // Keep both pages installed until both reads finish, then check the results.
        let western = length.recv().unwrap();
        let prefixes = [1, 2, 3, 4].map(|n| char_len(&BYTES[..n]));
        done.send(()).unwrap();
        other.join().unwrap();
        assert_eq!(western, 1);
        assert_eq!(prefixes, [1, 2, 3, 4]);
    }

    #[test]
    fn a_stand_in_precedes_ascii_and_its_lengths_stay_in_bounds() {
        static PAGE: StandIn = StandIn {
            to_wide: |bytes| {
                assert_eq!(bytes, b"A");
                vec![u16::from(b'B')]
            },
            to_ansi: |units| {
                assert_eq!(units, [u16::from(b'A')]);
                vec![b'B']
            },
            char_len: |bytes| if bytes == b"A" { 0 } else { 9 },
        };
        {
            let _page = Page::new(&PAGE);
            assert_eq!(to_wide(b"A"), [u16::from(b'B')]);
            assert_eq!(to_ansi(&[u16::from(b'A')]), b"B");
            assert_eq!(char_len(b"A"), 1);
            assert_eq!(char_len(b"AB"), 2);
        }
        assert!(current().is_none());
    }
}
