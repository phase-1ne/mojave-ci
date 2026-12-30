//! Holds everything that [`read`] lists by itself against objdump: each opcode of one byte and of
//! two behind `0f`, with every byte after it and every prefix, and code made by chance. What `read`
//! gives up is not compared: objdump runs for it.

use super::listing::tests::{list_all, lister};
use super::listing::{read, KNOWN};
use super::x86::Facts;
use iced_x86::{Decoder, DecoderOptions, Mnemonic};
use std::collections::HashSet;

const PREFIXES: [u8; 11] = [
    0x26, 0x2e, 0x36, 0x3e, 0x64, 0x65, 0x66, 0x67, 0xf0, 0xf2, 0xf3,
];
/// Always the same numbers (splitmix64).
struct Chance(u64);
impl Chance {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ z >> 30).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ z >> 27).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ z >> 31
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn byte(&mut self) -> u8 {
        self.next() as u8
    }
}

/// The first instruction of `code` alone, with a `ret` behind it.
fn alone(code: &[u8]) -> Option<Vec<u8>> {
    let i = Decoder::new(32, code, DecoderOptions::NONE)
        .into_iter()
        .next()?;
    (!i.is_invalid()).then(|| [&code[..i.len()], &[0xc3]].concat())
}

/// Whether two lines are the same to [`Facts`], which goes through a listing line by line: in each
/// place where a line can make a difference to it.
fn alike(own: &str, theirs: &str) -> bool {
    const AROUND: [(&[&str], &[&str]); 7] = [
        (&[], &[]),
        (&[], &["jmp DWORD PTR ds:0x12345678"]),
        (&[], &["mov eax,[ecx]", "mov eax,[edx]", "ret"]),
        (&["push ecx"], &["mov eax,[esp+0x4]", "ret 0x8"]),
        (&[], &["push ecx", "mov eax,[esp+0x4]", "ret"]),
        (&["push eax"], &["jmp DWORD PTR ds:0x12345678"]),
        (&["pop eax"], &["jmp DWORD PTR ds:0x12345678"]),
    ];
    let facts = |line: &str, (before, after): (&[&str], &[&str])| {
        let lines: Vec<String> = before
            .iter()
            .chain([&line])
            .chain(after)
            .map(|l| l.to_string())
            .collect();
        Facts::of(&lines)
    };
    own == theirs || AROUND.iter().all(|&a| facts(own, a) == facts(theirs, a))
}

/// Compares every code that [`read`] lists with objdump; answers their first instructions. Each code
/// ends in a `ret`.
fn compare(codes: &[Vec<u8>]) -> HashSet<Mnemonic> {
    let all = codes.len();
    let codes: Vec<&[u8]> = std::thread::scope(|s| {
        let threads: Vec<_> = codes
            .chunks(all.div_ceil(4))
            .map(|part| {
                let listed = part.iter().map(|c| &c[..]).filter(|c| read(c, 0).is_some());
                s.spawn(move || listed.collect::<Vec<_>>())
            })
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    let lister = lister();
    let compare = |part: &[&[u8]]| -> Vec<String> {
        let mut wrong = vec![];
        for (code, (from, mut theirs)) in part.iter().zip(list_all(&lister, part)) {
            let own = read(code, from).unwrap();
            let end = theirs.iter().position(|l| l.starts_with("ret"));
            theirs.truncate(end.map_or(theirs.len(), |i| i + 1));
            let same = own.len() == theirs.len()
                && own.iter().zip(&theirs).all(|(a, b)| alike(a, b))
                && Facts::of(&own) == Facts::of(&theirs);
            if !same {
                wrong.push(format!("{code:02x?}: {own:?}, objdump {theirs:?}"));
            }
        }
        wrong
    };
    let wrong: Vec<String> = std::thread::scope(|s| {
        let threads: Vec<_> = codes
            .chunks(codes.len().div_ceil(4))
            .map(|part| s.spawn(move || part.chunks(20_000).flat_map(compare).collect::<Vec<_>>()))
            .collect();
        threads
            .into_iter()
            .flat_map(|t| t.join().unwrap())
            .collect()
    });
    assert!(
        wrong.is_empty(),
        "{} of {} differ: {:#?}",
        wrong.len(),
        codes.len(),
        &wrong[..wrong.len().min(20)]
    );
    println!("{} of {all} read and the same", codes.len());
    let first = |c: &&[u8]| {
        Decoder::new(32, c, DecoderOptions::NONE)
            .decode()
            .mnemonic()
    };
    codes.iter().map(first).collect()
}

/// Each opcode behind these prefixes, with every `step`th byte after it.
fn opcodes(prefixes: &[u8], step: usize, chance: &mut Chance, codes: &mut HashSet<Vec<u8>>) {
    let one = (0..=255).map(|o| vec![o]);
    for opcode in one.chain((0..=255).map(|o| vec![0x0f, o])) {
        let start = [prefixes, &opcode].concat();
        'next: for next in (0..=255).step_by(step) {
            // Behind it an index of none, any, and a distance of 0 without and with an index.
            let any = [chance.byte()];
            for behind in [&[0x24][..], &[0x65], &any, &[0; 4], &[0x21, 0, 0, 0, 0]] {
                let mut code = [&start[..], &[next], behind].concat();
                code.extend(chance.next().to_le_bytes().map(|b| b | 1));
                let Some(code) = alone(&code) else { continue };
                // Without the `ret`: what is not part of it needs no other byte.
                let length = code.len() - 1;
                codes.insert(code);
                if length <= start.len() {
                    break 'next;
                }
                if length == start.len() + 1 {
                    break;
                }
            }
        }
    }
}

#[test]
fn every_opcode_is_written_alike_or_left_out() {
    let (mut chance, mut codes) = (Chance(1), HashSet::new());
    opcodes(&[], 1, &mut chance, &mut codes);
    for prefix in PREFIXES {
        opcodes(&[prefix], 1, &mut chance, &mut codes);
    }
    // Every way to name a place in memory.
    for (opcode, prefix) in [(0x8b, None), (0x89, Some(0x64))] {
        for (next, index) in (0..=255).flat_map(|n| (0..=255).map(move |i| (n, i))) {
            let code = [opcode, next, index, 0x08, 0x01, 0x02, 0x03, 0x05];
            codes.extend(alone(&[prefix.as_slice(), &code].concat()));
        }
    }
    let codes: Vec<Vec<u8>> = codes.into_iter().collect();
    // Each instruction of the list was among them, in a form that is read.
    let read_here = compare(&codes);
    let missing: Vec<_> = KNOWN.iter().filter(|m| !read_here.contains(m)).collect();
    assert!(missing.is_empty(), "never read: {missing:?}");
}

#[test]
fn opcodes_with_two_prefixes_are_written_alike_or_left_out() {
    let (mut chance, mut codes) = (Chance(3), HashSet::new());
    for (first, second) in PREFIXES.iter().flat_map(|&p| PREFIXES.map(|q| (p, q))) {
        // The one pair that is read, the compilers' filler `cs nop`, with every byte.
        let step = if [first, second] == [0x66, 0x2e] {
            1
        } else {
            15
        };
        opcodes(&[first, second], step, &mut chance, &mut codes);
    }
    let codes: Vec<Vec<u8>> = codes.into_iter().collect();
    compare(&codes);
}

#[test]
fn code_made_by_chance_is_written_alike_or_left_out() {
    let mut chance = Chance(2);
    let mut codes = vec![];
    for n in 0..200_000 {
        let mut code = vec![];
        // Any bytes, or up to six instructions with prefixes that are likely to be read.
        let pieces = if n % 4 == 0 { 0 } else { 1 + chance.below(6) };
        for _ in 0..pieces {
            for _ in 0..40 {
                let mut piece = vec![];
                for _ in 0..chance.below(8).saturating_sub(5) {
                    piece.push(PREFIXES[chance.below(PREFIXES.len())]);
                }
                if chance.below(3) == 0 {
                    piece.push(0x0f);
                }
                piece.extend((0..12).map(|_| chance.byte()));
                let Some(piece) = alone(&piece).filter(|p| read(p, 0).is_some()) else {
                    continue;
                };
                code.extend(&piece[..piece.len() - 1]);
                break;
            }
        }
        if pieces == 0 {
            code.extend((0..1 + chance.below(12)).map(|_| chance.byte()));
        }
        code.push(0xc3);
        codes.push(code);
    }
    compare(&codes);
}
