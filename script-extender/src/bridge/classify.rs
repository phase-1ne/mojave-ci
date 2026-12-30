//! What a plugin's change to a game function means for the engine's native version of it.
//!
//! Many plugins replace small functions with faster code that does the same. The native version is
//! faster still, so such a function stays native ([`Patch::EquivalentOptimization`]). Everything else is
//! a [`Patch::BehavioralHook`], which has to run: also a change that only drops or adds a null check, and
//! any code this file cannot read.
//!
//! Both versions are followed on symbolic values up to their `ret`, and what a caller can notice is
//! compared: the answers, the stack, and each read and write of the game's memory in order (a read
//! may fault). Only straight code is followed. A branch, a jump, a call, a prefix or an instruction not
//! listed in [`Run::step`] ends it without an answer. Code behind the `ret` is not looked at.
use iced_x86::{Code, Decoder, DecoderOptions, Instruction, Mnemonic, OpKind, Register};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Patch {
    EquivalentOptimization,
    BehavioralHook,
}

/// `original` and `now`: the bytes of one whole function, before any plugin and as they stand.
pub fn classify(original: &[u8], now: &[u8]) -> Patch {
    let same = original == now
        || match (Run::of(original), Run::of(now)) {
            (Some(was), Some(is)) => {
                // EDX is a caller's only where the original answers in it.
                (was.edx.is_none() || was.edx == is.edx)
                    && (was.eax, was.st0, was.pops, was.touched)
                        == (is.eax, is.st0, is.pops, is.touched)
            }
            _ => false,
        };
    if same {
        Patch::EquivalentOptimization
    } else {
        Patch::BehavioralHook
    }
}

/// A 32-bit value: the sum of what is not known, each so many times, and a number.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Word {
    of: BTreeMap<Unknown, u32>,
    plus: u32,
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Unknown {
    /// The register as the function was entered with it.
    Entry(Register),
    /// The word so many bytes above the return address.
    Argument(i32),
    /// What the numbered access of [`Answer::touched`] read.
    Read(usize),
    /// A word whose low byte was set alone.
    LowByte(Box<Word>, Byte),
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Byte {
    Number(u8),
    Read(usize),
}
/// An access of memory outside the function's own frame.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Access {
    Read(Word, u8),
    Write(Word, Word),
    WriteByte(Word, Byte),
}
/// What a caller can notice.
#[derive(Debug)]
struct Answer {
    eax: Word,
    /// `None`: not written.
    edx: Option<Word>,
    /// The number read into the FPU: by which access.
    st0: Option<usize>,
    pops: u16,
    touched: Vec<Access>,
}

impl Word {
    fn number(plus: u32) -> Word {
        Word {
            of: BTreeMap::new(),
            plus,
        }
    }
    fn unknown(u: Unknown) -> Word {
        Word {
            of: BTreeMap::from([(u, 1)]),
            plus: 0,
        }
    }
    /// `self + other * times`.
    fn add(mut self, other: &Word, times: u32) -> Word {
        self.plus = self.plus.wrapping_add(other.plus.wrapping_mul(times));
        for (u, n) in &other.of {
            let sum = self.of.entry(u.clone()).or_default();
            *sum = sum.wrapping_add(n.wrapping_mul(times));
        }
        self.of.retain(|_, n| *n != 0);
        self
    }
    fn of_the_stack(&self) -> bool {
        self.of.keys().any(|u| match u {
            Unknown::Entry(r) => *r == Register::ESP,
            Unknown::LowByte(w, _) => w.of_the_stack(),
            _ => false,
        })
    }
    /// The low byte, where it is known apart from the rest.
    fn low(&self) -> Option<Byte> {
        if self.of.is_empty() {
            return Some(Byte::Number(self.plus as u8));
        }
        match self.of.iter().next()? {
            (Unknown::LowByte(_, b), 1) if self.of.len() == 1 && self.plus == 0 => Some(b.clone()),
            _ => None,
        }
    }
    fn with_low(self, b: Byte) -> Word {
        let rest = match self.of.iter().next() {
            Some((Unknown::LowByte(w, _), 1)) if self.of.len() == 1 && self.plus == 0 => {
                (**w).clone()
            }
            _ => self,
        };
        match b {
            Byte::Number(n) if rest.of.is_empty() => Word::number(rest.plus & !0xff | u32::from(n)),
            _ => Word::unknown(Unknown::LowByte(Box::new(rest), b)),
        }
    }
}

struct Run {
    registers: HashMap<Register, Word>,
    /// The function's frame, by the distance from the return address.
    frame: BTreeMap<i32, Word>,
    st0: Option<usize>,
    touched: Vec<Access>,
}
/// The largest frame that is followed: a larger one could reach past the end of the stack.
const FRAME: i32 = 0x1000;
/// What the callee gives back as it was.
const KEPT: [Register; 4] = [Register::EBX, Register::ESI, Register::EDI, Register::EBP];

impl Run {
    fn of(code: &[u8]) -> Option<Answer> {
        let mut run = Run {
            registers: HashMap::new(),
            frame: BTreeMap::new(),
            st0: None,
            touched: vec![],
        };
        for i in Decoder::new(32, code, DecoderOptions::NONE) {
            if i.is_invalid()
                || i.has_lock_prefix()
                || i.has_rep_prefix()
                || i.has_repne_prefix()
                || i.segment_prefix() != Register::None
            {
                return None;
            }
            if matches!(i.code(), Code::Retnd | Code::Retnd_imm16) {
                return run.answer(if i.op_count() == 1 {
                    i.immediate16()
                } else {
                    0
                });
            }
            run.step(&i)?;
        }
        None
    }
    fn answer(self, pops: u16) -> Option<Answer> {
        let whole = self.own(&self.get(Register::ESP)) == Some(0)
            && KEPT
                .iter()
                .all(|&r| self.get(r) == Word::unknown(Unknown::Entry(r)));
        whole.then(|| Answer {
            eax: self.get(Register::EAX),
            edx: self.registers.get(&Register::EDX).cloned(),
            st0: self.st0,
            pops,
            touched: self.touched,
        })
    }
    fn get(&self, r: Register) -> Word {
        let kept = self.registers.get(&r).cloned();
        kept.unwrap_or_else(|| Word::unknown(Unknown::Entry(r)))
    }
    fn set(&mut self, r: Register, w: Word) -> Option<()> {
        if r == Register::ESP {
            // What lies below ESP is lost: a signal or the next call may write there. Above the
            // return address, elsewhere or nobody knows where, that would be the caller's too.
            let top = self.own(&w).filter(|top| (-FRAME..=0).contains(top))?;
            self.frame.retain(|&o, _| o >= top);
        }
        r.is_gpr32().then(|| {
            self.registers.insert(r, w);
        })
    }
    /// How far an address in the function's own part of the stack is from the return address.
    fn own(&self, at: &Word) -> Option<i32> {
        let esp = Unknown::Entry(Register::ESP);
        (at.of.len() == 1 && at.of.get(&esp) == Some(&1)).then_some(at.plus as i32)
    }
    fn address(&self, i: &Instruction) -> Option<Word> {
        let mut at = Word::number(i.memory_displacement32());
        for (r, times) in [
            (i.memory_base(), 1),
            (i.memory_index(), i.memory_index_scale()),
        ] {
            if r != Register::None {
                at = r.is_gpr32().then(|| at.add(&self.get(r), times))?;
            }
        }
        // An unknown distance into the stack: what stands there is not followed.
        (self.own(&at).is_some() || !at.of_the_stack()).then_some(at)
    }
    /// A read outside the frame, by its number.
    fn read_game(&mut self, at: Word, bytes: u8) -> Option<usize> {
        self.own(&at).is_none().then(|| {
            self.touched.push(Access::Read(at, bytes));
            self.touched.len() - 1
        })
    }
    fn read(&mut self, at: Word) -> Option<Word> {
        match self.own(&at) {
            Some(o) if o >= 4 && o % 4 == 0 => Some(Word::unknown(Unknown::Argument(o))),
            Some(o) => self.frame.get(&o).cloned(),
            None => self
                .read_game(at, 4)
                .map(|n| Word::unknown(Unknown::Read(n))),
        }
    }
    fn write(&mut self, at: Word, w: Word) -> Option<()> {
        match self.own(&at) {
            // Its own words between ESP and the return address, never part of one.
            Some(o) if o < 0 && o % 4 == 0 => {
                let top = self.own(&self.get(Register::ESP))?;
                (-FRAME..=o)
                    .contains(&top)
                    .then(|| self.frame.insert(o, w))?;
            }
            Some(_) => return None,
            None if at.of_the_stack() => return None,
            None => self.touched.push(Access::Write(at, w)),
        }
        Some(())
    }
    fn push(&mut self, w: Word) -> Option<()> {
        let top = self.get(Register::ESP).add(&Word::number(4), u32::MAX);
        self.set(Register::ESP, top.clone())?;
        self.write(top, w)
    }
    fn pop(&mut self) -> Option<Word> {
        let top = self.get(Register::ESP);
        // Its own words only: the return address and the arguments stay.
        self.own(&top).filter(|&o| o < 0)?;
        let w = self.read(top.clone())?;
        self.set(Register::ESP, top.add(&Word::number(4), 1))?;
        Some(w)
    }
    /// A 32-bit operand.
    fn word(&mut self, i: &Instruction, n: u32) -> Option<Word> {
        match i.op_kind(n) {
            OpKind::Register if i.op_register(n).is_gpr32() => Some(self.get(i.op_register(n))),
            OpKind::Memory if i.memory_size().size() == 4 => {
                let at = self.address(i)?;
                self.read(at)
            }
            OpKind::Immediate32 | OpKind::Immediate8to32 => {
                Some(Word::number(i.immediate(n) as u32))
            }
            _ => None,
        }
    }
    /// An 8-bit operand; of the registers only those that are a low byte.
    fn byte(&mut self, i: &Instruction, n: u32) -> Option<Byte> {
        match i.op_kind(n) {
            OpKind::Register => self.get(whole_of(i.op_register(n))?).low(),
            OpKind::Memory if i.memory_size().size() == 1 => {
                let at = self.address(i)?;
                self.read_game(at, 1).map(Byte::Read)
            }
            OpKind::Immediate8 => Some(Byte::Number(i.immediate8())),
            _ => None,
        }
    }
    /// One instruction; `None` for one that this file does not know.
    fn step(&mut self, i: &Instruction) -> Option<()> {
        let to = i.op0_register();
        let into_register = i.op_count() > 0 && i.op0_kind() == OpKind::Register;
        match i.mnemonic() {
            Mnemonic::Nop => Some(()),
            Mnemonic::Push => {
                let w = self.word(i, 0)?;
                self.push(w)
            }
            Mnemonic::Pop if into_register => {
                let w = self.pop()?;
                self.set(to, w)
            }
            // `66 c9` takes two bytes.
            Mnemonic::Leave if i.code() == Code::Leaved => {
                let frame = self.get(Register::EBP);
                self.set(Register::ESP, frame)?;
                let w = self.pop()?;
                self.set(Register::EBP, w)
            }
            Mnemonic::Lea if to.is_gpr32() => {
                let at = self.address(i)?;
                self.set(to, at)
            }
            Mnemonic::Mov if into_register && to.is_gpr32() => {
                let w = self.word(i, 1)?;
                self.set(to, w)
            }
            Mnemonic::Mov if into_register => {
                let b = self.byte(i, 1)?;
                self.set_low(to, b)
            }
            Mnemonic::Mov if i.memory_size().size() == 4 => {
                let (at, w) = (self.address(i)?, self.word(i, 1)?);
                self.write(at, w)
            }
            Mnemonic::Mov if i.memory_size().size() == 1 => {
                let (at, b) = (self.address(i)?, self.byte(i, 1)?);
                self.own(&at).is_none().then(|| {
                    self.touched.push(Access::WriteByte(at, b));
                })
            }
            Mnemonic::Movzx if to.is_gpr32() => {
                let b = self.byte(i, 1)?;
                self.set(to, Word::number(0).with_low(b))
            }
            // Of a register with itself: 0 whatever it held.
            Mnemonic::Xor if into_register && to == i.op1_register() => {
                if to.is_gpr32() {
                    self.set(to, Word::number(0))
                } else {
                    self.set_low(to, Byte::Number(0))
                }
            }
            Mnemonic::Add | Mnemonic::Sub if into_register && to.is_gpr32() => {
                let times = if i.mnemonic() == Mnemonic::Add {
                    1
                } else {
                    u32::MAX
                };
                let w = self.word(i, 1)?;
                self.set(to, self.get(to).add(&w, times))
            }
            Mnemonic::Fld if i.op0_kind() == OpKind::Memory && self.st0.is_none() => {
                let (at, bytes) = (self.address(i)?, i.memory_size().size());
                self.st0 = Some(self.read_game(at, bytes as u8)?);
                Some(())
            }
            _ => None,
        }
    }
    fn set_low(&mut self, r: Register, b: Byte) -> Option<()> {
        let whole = whole_of(r)?;
        self.set(whole, self.get(whole).with_low(b))
    }
}
/// The register whose low byte this one is.
fn whole_of(r: Register) -> Option<Register> {
    match r {
        Register::AL => Some(Register::EAX),
        Register::CL => Some(Register::ECX),
        Register::DL => Some(Register::EDX),
        Register::BL => Some(Register::EBX),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::Patch::{BehavioralHook as Hook, EquivalentOptimization as Same};
    use super::*;

    /// `body` as the game's compiler wraps a method without optimization: `this` in a local, 16-byte
    /// steps between functions.
    fn method(body: &[u8]) -> Vec<u8> {
        let mut b = vec![0x55, 0x8b, 0xec, 0x51, 0x89, 0x4d, 0xfc];
        b.extend(body);
        b.extend([0x8b, 0xe5, 0x5d, 0xc3]);
        b.resize(b.len().next_multiple_of(16), 0xcc);
        b
    }
    /// The function with `patch` written over its start.
    fn patched(original: &[u8], patch: &[u8]) -> Vec<u8> {
        let mut b = original.to_vec();
        b[..patch.len()].copy_from_slice(patch);
        b
    }
    fn of(original: &[u8], patch: &[u8]) -> Patch {
        classify(original, &patched(original, patch))
    }

    /// `006815c0`: answers `this`.
    const ITSELF: &[u8] = &[0x8b, 0x45, 0xfc];
    /// `00559450`: the first word of `this`.
    const FIRST_WORD: &[u8] = &[0x8b, 0x45, 0xfc, 0x8b, 0x00];
    /// `0043d4d0`, `00403e20`, `00408d60`: the address of a member, or of a zero for no `this`.
    const MEMBER_OR_ZERO: &[u8] = &[
        0x83, 0x7d, 0xfc, 0, 0x74, 8, 0x8b, 0x45, 0xfc, 0x83, 0xc0, 4, 0xeb, 5, 0xb8, 0, 0x28,
        0x20, 1,
    ];

    #[test]
    fn faster_versions_of_the_same_function_stay_native() {
        let itself = method(ITSELF);
        // JIP LN (four bytes) and Stewie's Tweaks (three): two encodings of `mov eax, ecx`.
        assert_eq!(of(&itself, &[0x89, 0xc8, 0xc3, 0x90]), Same);
        assert_eq!(of(&itself, &[0x8b, 0xc1, 0xc3]), Same);
        // `xor eax, eax` (00acbb70), `xor al, al` (0047c850), `mov al, 1` (008d0360).
        assert_eq!(of(&method(&[0x33, 0xc0]), &[0x31, 0xc0, 0xc3, 0x90]), Same);
        assert_eq!(of(&method(&[0x32, 0xc0]), &[0x30, 0xc0, 0xc3, 0x90]), Same);
        assert_eq!(of(&method(&[0xb0, 1]), &[0xb0, 1, 0xc3, 0x90]), Same);
        // Nothing (00483710), and nothing with a word popped (004534f0).
        assert_eq!(of(&method(&[]), &[0xc3]), Same);
        let nothing = [0x55, 0x8b, 0xec, 0x5d, 0xc2, 4, 0, 0xcc];
        assert_eq!(of(&nothing, &[0xc2, 4, 0, 0xcc]), Same);
        // A member read (00726070) and its address.
        let member = method(&[0x8b, 0x45, 0xfc, 0x8b, 0x40, 4]);
        assert_eq!(of(&member, &[0x8b, 0x41, 4, 0xc3]), Same);
        let place = method(&[0x8b, 0x45, 0xfc, 0x83, 0xc0, 4]);
        assert_eq!(of(&place, &[0x8d, 0x41, 4, 0xc3]), Same);
        // A member set from an argument.
        let set = [
            0x55, 0x8b, 0xec, 0x51, 0x89, 0x4d, 0xfc, 0x8b, 0x45, 0xfc, 0x8b, 0x4d, 8, 0x89, 0x48,
            8, 0x8b, 0xe5, 0x5d, 0xc2, 4, 0,
        ];
        let faster = [0x89, 0xc8, 0x8b, 0x54, 0x24, 4, 0x89, 0x50, 8, 0xc2, 4, 0];
        assert_eq!(of(&set, &faster), Same);
    }

    #[test]
    fn changed_null_checks_are_hooks() {
        // JIP LN: the first word, or 0 for no `this`, where the original faults.
        let guarded = [0x8b, 0xc1, 0x85, 0xc0, 0x74, 2, 0x8b, 0, 0xc3];
        assert_eq!(of(&method(FIRST_WORD), &guarded), Hook);
        // Stewie's Tweaks: the member's address also for no `this`.
        assert_eq!(of(&method(MEMBER_OR_ZERO), &[0x8d, 0x41, 4, 0xc3]), Hook);
    }

    #[test]
    fn other_answers_and_other_accesses_are_hooks() {
        let itself = method(ITSELF);
        for patch in [
            &[0x31, 0xc0, 0xc3][..],         // another answer
            &[0x8d, 0x41, 4, 0xc3],          // `this + 4`
            &[0x89, 0xc8, 0xc2, 4, 0],       // a word popped
            &[0x89, 0xc8, 0x89, 0xc3, 0xc3], // EBX lost
            &[0x8b, 1, 0x89, 0xc8, 0xc3],    // a read that may fault
            &[0x89, 9, 0x89, 0xc8, 0xc3],    // a write
            &[0x51, 0x89, 0xc8, 0xc3],       // the stack left
        ] {
            assert_eq!(of(&itself, patch), Hook, "{patch:02x?}");
        }
        let member = method(&[0x8b, 0x45, 0xfc, 0x8b, 0x40, 4]);
        assert_eq!(of(&member, &[0x8b, 0x41, 8, 0xc3]), Hook);
        assert_eq!(of(&member, &[0x8a, 0x41, 4, 0xc3]), Hook);
        assert_eq!(of(&method(&[0x32, 0xc0]), &[0xb0, 1, 0xc3]), Hook);
        // An answer in EDX is lost.
        let two = method(&[0x33, 0xc0, 0x33, 0xd2]);
        assert_eq!(of(&two, &[0x31, 0xc0, 0xc3]), Hook);
        assert_eq!(of(&two, &[0x31, 0xd2, 0x31, 0xc0, 0xc3]), Same);
        // A number for the FPU from another place, as a double, and none.
        let number = method(&[0x8b, 0x45, 0xfc, 0xd9, 0x40, 4]);
        assert_eq!(of(&number, &[0x89, 0xc8, 0xd9, 0x41, 4, 0xc3]), Same);
        assert_eq!(of(&number, &[0x89, 0xc8, 0xd9, 0x41, 8, 0xc3]), Hook);
        assert_eq!(of(&number, &[0x89, 0xc8, 0xdd, 0x41, 4, 0xc3]), Hook);
        assert_eq!(of(&number, &[0x89, 0xc8, 0xc3]), Hook);
    }

    #[test]
    fn what_cannot_be_read_is_a_hook() {
        let itself = method(ITSELF);
        for patch in [
            &[0xe9, 0, 0, 0, 0x10][..],         // jmp
            &[0xe8, 0, 0, 0, 0x10, 0xc3],       // call
            &[0xff, 0x25, 0, 0, 0, 0x10],       // jmp through a pointer
            &[0xeb, 0],                         // a jump to the next instruction
            &[0x64, 0xa1, 0, 0, 0, 0, 0xc3],    // the thread block
            &[0xf0, 0xff, 1, 0x89, 0xc8, 0xc3], // a locked count
            &[0x0f, 0xa2, 0x89, 0xc8, 0xc3],    // cpuid
            &[0xcc],
            &[0x0f, 0xff],
        ] {
            assert_eq!(of(&itself, patch), Hook, "{patch:02x?}");
        }
        assert_eq!(classify(&itself, &[]), Hook);
        assert_eq!(classify(&itself, &[0x90; 32]), Hook, "no end");
    }

    /// `[esp + edx * 4]` can be any word of the frame, also one written just before.
    #[test]
    fn an_unknown_place_in_the_stack_is_a_hook() {
        // The word pushed before the read is ECX in one and EDX in the other.
        let ecx = [0x51, 0x8b, 0x04, 0x94, 0x83, 0xc4, 4, 0xc3];
        let edx = [0x52, 0x8b, 0x04, 0x94, 0x83, 0xc4, 4, 0xc3];
        assert_eq!(classify(&ecx, &edx), Hook);
        // An argument read after the write, and before it.
        let after = [0x89, 0x44, 0x94, 4, 0x8b, 0x44, 0x24, 4, 0xc3];
        let before = [0x8b, 0x4c, 0x24, 4, 0x89, 0x44, 0x94, 4, 0x89, 0xc8, 0xc3];
        assert_eq!(classify(&after, &before), Hook);
        // A push where ESP itself is unknown: the word popped may be the other one.
        let popped = [
            0x51, 0x2b, 0xe0, 0x52, 0x03, 0xe0, 0x83, 0xc4, 4, 0x58, 0xc3,
        ];
        let first = [
            0x51, 0x2b, 0xe0, 0x52, 0x03, 0xe0, 0x83, 0xc4, 8, 0x8b, 0xc1, 0xc3,
        ];
        assert_eq!(classify(&popped, &first), Hook);
    }

    #[test]
    fn a_leave_of_two_bytes_is_a_hook() {
        let itself = method(ITSELF);
        let with = |leave: &[u8]| [&itself[..10], leave, &[0xc3]].concat();
        assert_eq!(classify(&itself, &with(&[0xc9])), Same);
        assert_eq!(classify(&itself, &with(&[0x66, 0xc9])), Hook);
    }

    /// Only the words from ESP up to the return address are the function's own.
    #[test]
    fn a_place_outside_the_frame_is_a_hook() {
        let itself = method(ITSELF);
        for (patch, is) in [
            // `mov [esp - 0x1000000], eax`, `mov [esp - 4], eax`
            (
                &[0x89, 0x84, 0x24, 0, 0, 0, 0xff, 0x8b, 0xc1, 0xc3][..],
                Hook,
            ),
            (&[0x89, 0x44, 0x24, 0xfc, 0x8b, 0xc1, 0xc3], Hook),
            // `push ecx; pop eax`, and `eax` read once more from below ESP
            (&[0x51, 0x58, 0xc3], Same),
            (&[0x51, 0x58, 0x8b, 0x44, 0x24, 0xfc, 0xc3], Hook),
        ] {
            assert_eq!(classify(&itself, patch), is, "{patch:02x?}");
        }
        // `sub esp, N; mov [esp], ecx; mov eax, [esp]; add esp, N`: a page at most.
        for (size, is) in [(0x1000_u32, Same), (0x1004, Hook)] {
            let n = size.to_le_bytes();
            let mut b = [&[0x81, 0xec][..], &n, &[0x89, 0x0c, 0x24]].concat();
            b.extend([&[0x8b, 0x04, 0x24, 0x81, 0xc4][..], &n, &[0xc3]].concat());
            assert_eq!(classify(&itself, &b), is, "{size:x}");
        }
    }

    /// While ESP is elsewhere, what was pushed can be overwritten, and so can the return address
    /// and the words above it.
    #[test]
    fn a_word_does_not_outlive_a_stack_pointer_that_went_elsewhere() {
        let itself = method(ITSELF);
        for patch in [
            // `push ecx; sub esp, eax; add esp, eax; pop eax; ret`
            &[0x51, 0x29, 0xc4, 0x01, 0xc4, 0x58, 0xc3][..],
            // `push ecx; mov edx, esp; xor esp, esp; mov eax, [edx]; lea esp, [edx+4]; ret`
            &[
                0x51, 0x89, 0xe2, 0x31, 0xe4, 0x8b, 0x02, 0x8d, 0x62, 4, 0xc3,
            ],
            // `mov eax, ecx; add esp, 4; sub esp, 4; ret`
            &[0x89, 0xc8, 0x83, 0xc4, 4, 0x83, 0xec, 4, 0xc3],
        ] {
            assert_eq!(classify(&itself, patch), Hook, "{patch:02x?}");
        }
    }

    /// A patch is looked at after each write, so half of one is seen too.
    #[test]
    fn half_a_patch_is_a_hook_until_the_rest_is_there() {
        let itself = method(ITSELF);
        // Stewie's Tweaks write a word and a byte.
        let half = patched(&itself, &[0x8b, 0xc1]);
        assert_eq!(classify(&itself, &half), Hook);
        assert_eq!(
            classify(&itself, &patched(&half, &[0x8b, 0xc1, 0xc3])),
            Same
        );
    }

    /// Two plugins change one function, in either order: what stands there last counts.
    #[test]
    fn stacked_patches_go_by_what_stands_there() {
        let itself = method(ITSELF);
        let (jip, stewie) = (&[0x89, 0xc8, 0xc3, 0x90][..], &[0x8b, 0xc1, 0xc3][..]);
        for (first, then) in [(jip, stewie), (stewie, jip)] {
            assert_eq!(
                classify(&itself, &patched(&patched(&itself, first), then)),
                Same
            );
        }
        let hook = [0xe9, 0, 0, 0, 0x10];
        let hooked = patched(&patched(&itself, jip), &hook);
        assert_eq!(classify(&itself, &hooked), Hook);
        assert_eq!(classify(&itself, &patched(&hooked, stewie)), Same);
        assert_eq!(classify(&itself, &itself), Same, "taken back");
    }

    #[test]
    fn a_function_with_branches_is_native_only_as_the_original() {
        let branches = method(MEMBER_OR_ZERO);
        assert_eq!(classify(&branches, &branches), Same);
        let mut behind = branches.clone();
        *behind.last_mut().unwrap() = 0x90;
        assert_eq!(classify(&branches, &behind), Hook);
        // Behind the end of straight code nothing runs.
        let itself = method(ITSELF);
        let mut behind = itself.clone();
        *behind.last_mut().unwrap() = 0x90;
        assert_eq!(classify(&itself, &behind), Same);
    }
}
