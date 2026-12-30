//! A listing of 32-bit code: `x86.rs` reads from it how many words a function takes that no table
//! knows. [`read`] makes it for nearly all code, objdump (binutils) for the rest ([`Lister`]).

use iced_x86::{
    Code, Decoder, DecoderOptions, Encoder, FlowControl, Formatter, Instruction, IntelFormatter,
    Mnemonic, OpKind, Register,
};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

/// The instructions of `code`, which lies at `from`, up to its first `ret`, one a line. They are
/// written as objdump writes them as far as `x86::Facts` looks: the size of an operand, for one,
/// may be missing. None where objdump may write one differently or lists a byte that is no code, and
/// where no `ret` comes: the last line would be whatever the end of `code` cuts off.
pub fn read(code: &[u8], from: u32) -> Option<Vec<String>> {
    let mut writer = IntelFormatter::new();
    let o = writer.options_mut();
    o.set_hex_prefix("0x");
    o.set_hex_suffix("");
    o.set_uppercase_hex(false);
    o.set_small_hex_numbers_in_decimal(false);
    o.set_show_branch_size(false);
    o.set_show_zero_displacements(true);
    let mut lines = vec![];
    let mut at = 0;
    for i in Decoder::with_ip(32, code, from.into(), DecoderOptions::NONE) {
        if !written_alike(&i, &code[at..at + i.len()]) {
            return None;
        }
        at += i.len();
        let through_a_pointer = i.code() == Code::Jmp_rm32
            && i.op0_kind() == OpKind::Memory
            && i.memory_base() == Register::None
            && i.memory_index() == Register::None;
        let mut line = String::new();
        if through_a_pointer {
            line = format!("jmp DWORD PTR ds:{:#x}", i.memory_displacement32());
        } else {
            writer.format(&i, &mut line);
        }
        lines.push(line);
        if i.mnemonic() == Mnemonic::Ret {
            return Some(lines);
        }
    }
    None
}

/// Whether objdump is known to write this instruction, which stands as `bytes`, as [`read`] does.
/// Only what a compiler ordinarily makes passes: an instruction of [`KNOWN`], in its plain form or
/// with one prefix that has a use. All else is objdump's, so a form nobody thought of costs a start
/// of it and not a wrong answer. `listing_sweep.rs` holds what passes against objdump.
fn written_alike(i: &Instruction, bytes: &[u8]) -> bool {
    // What is no code has no name there either.
    if !KNOWN.contains(&i.mnemonic()) {
        return false;
    }
    // Objdump names these by their 32-bit register (`mov ds,ecx`).
    if i.op_kinds()
        .enumerate()
        .any(|(n, k)| k == OpKind::Register && special(i.op_register(n as u32)))
    {
        return false;
    }
    let is_prefix = |b: &&u8| {
        matches!(
            b,
            0x26 | 0x2e | 0x36 | 0x3e | 0x64..=0x67 | 0xf0 | 0xf2 | 0xf3
        )
    };
    let prefixes = bytes.iter().take_while(is_prefix).count();
    let plain = i.flow_control() == FlowControl::Next;
    let has_a_use = match &bytes[..prefixes] {
        // `lock` where it has no use is no code.
        [] | [0xf0] => true,
        // Objdump has names of its own for the 16-bit ones that use the stack (`pushw`).
        [0x66] => plain && !i.is_stack_instruction(),
        // Part of the instruction's code, or a repeated string instruction.
        [0xf2 | 0xf3] => i.is_string_instruction() || !i.has_rep_prefix() && !i.has_repne_prefix(),
        [0x64 | 0x65] => {
            plain
                && !matches!(i.mnemonic(), Mnemonic::Lea | Mnemonic::Nop)
                && i.op_kinds().any(|k| k == OpKind::Memory)
        }
        // The compilers' filler, `cs nop WORD PTR [eax+eax*1+0x0]`.
        [0x66, 0x2e] => i.code() == Code::Nop_rm16,
        _ => false,
    };
    // An index that is none, times something: objdump writes `eiz*2`.
    let nothing_times = i.memory_index() == Register::None && i.memory_index_scale() != 1;
    // A shorter form would do: it has a needless prefix or an index that is none (`eiz*1`).
    has_a_use
        && !nothing_times
        && Encoder::new(32)
            .encode(i, i.ip())
            .is_ok_and(|n| n == bytes.len())
}

/// Neither for numbers nor for addresses.
fn special(r: Register) -> bool {
    r.is_segment_register() || r.is_cr() || r.is_dr() || r.is_tr()
}

/// The instructions that [`read`] lists: those of the original's functions, and what else is usual
/// in the plugins'. For others (data between code, mostly) objdump runs.
#[rustfmt::skip]
pub(super) const KNOWN: &[Mnemonic] = {
    use Mnemonic::*;
    &[
        // Words, bytes and the stack.
        Mov, Movzx, Movsx, Lea, Xchg, Push, Pop, Pushad, Popad, Pushfd, Popfd, Leave, Bswap,
        Add, Adc, Sub, Sbb, Inc, Dec, Neg, Cmp, Mul, Imul, Div, Idiv, Cdq, Cwde,
        And, Or, Xor, Not, Test, Shl, Shr, Sar, Rol, Ror, Rcr, Shld, Shrd, Bt, Bts, Btr, Bsf, Bsr,
        Xadd, Cmpxchg, Cld, Std, Clc, Stc, Lahf, Sahf, Nop, Int3, Cpuid, Rdtsc,
        Movsb, Movsw, Stosb, Stosw, Stosd, Scasb, Scasd, Cmpsb, Lodsb, Lodsd,
        // Jumps and conditions.
        Call, Ret, Jmp,
        Jo, Jno, Jb, Jae, Je, Jne, Jbe, Ja, Js, Jns, Jp, Jnp, Jl, Jge, Jle, Jg,
        Seto, Setno, Setb, Setae, Sete, Setne, Setbe, Seta, Sets, Setns, Setp, Setnp, Setl, Setge,
        Setle, Setg,
        Cmovo, Cmovno, Cmovb, Cmovae, Cmove, Cmovne, Cmovbe, Cmova, Cmovs, Cmovns, Cmovp, Cmovnp,
        Cmovl, Cmovge, Cmovle, Cmovg,
        // The FPU.
        Fld, Fst, Fstp, Fild, Fist, Fistp, Fldz, Fld1, Fldpi, Fldl2e, Fldlg2, Fldln2, Fxch,
        Fadd, Faddp, Fiadd, Fsub, Fsubp, Fisub, Fsubr, Fsubrp, Fisubr, Fmul, Fmulp, Fimul,
        Fdiv, Fdivp, Fidiv, Fdivr, Fdivrp, Fidivr, Fchs, Fabs, Fsqrt, Fsin, Fcos, Fsincos, Fptan,
        Fpatan, Fprem, Fprem1, Frndint, Fscale, F2xm1, Fyl2x, Fxam, Ftst,
        Fcom, Fcomp, Fcompp, Ficom, Ficomp, Fucom, Fucomp, Fucompp, Fcomi, Fcomip, Fucomi, Fucomip,
        Fnstsw, Fnstcw, Fldcw, Fnclex, Emms,
        // SSE.
        Movss, Movsd, Movaps, Movapd, Movups, Movd, Movq, Movdqa, Movdqu, Movlps, Movhps, Movlpd,
        Movhlps, Movlhps, Movmskps, Prefetchnta, Ldmxcsr, Stmxcsr,
        Addss, Addsd, Addps, Addpd, Subss, Subsd, Subps, Subpd, Mulss, Mulsd, Mulps, Mulpd,
        Divss, Divsd, Divps, Minss, Minsd, Minps, Maxss, Maxsd, Maxps, Sqrtss, Sqrtsd,
        Rsqrtss, Rsqrtps, Rcpss, Rcpps, Andps, Andpd, Andnps, Orps, Orpd, Xorps, Xorpd,
        Comiss, Comisd, Ucomiss, Ucomisd, Cmpss, Cmpps, Shufps, Shufpd,
        Unpcklps, Unpckhps, Unpcklpd, Unpckhpd,
        Cvtsi2ss, Cvtsi2sd, Cvtss2si, Cvtsd2si, Cvttss2si, Cvttsd2si, Cvtss2sd, Cvtsd2ss,
        Cvtps2pd, Cvtpd2ps, Cvtdq2ps, Cvtdq2pd, Cvtps2dq, Cvttps2dq,
        Pxor, Por, Pand, Paddd, Paddq, Psubd, Psubq, Pslld, Psllq, Psrld, Psrlq, Psrad, Psrldq,
        Pshufd, Pshuflw, Punpckldq, Punpcklwd, Punpckhwd, Pextrw, Pinsrw,
    ]
};

/// The objdump to use and the folder for its input files.
#[derive(Clone, Debug)]
pub struct Lister {
    pub objdump: PathBuf,
    pub folder: PathBuf,
}

/// Removes the files that a run left behind which was ended while objdump read them.
fn remove_left_over(folder: &Path) {
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let process = name
            .to_str()
            .and_then(|n| n.strip_prefix("listing-")?.strip_suffix(".bin"))
            .and_then(|n| n.split_once('-')?.0.parse::<u32>().ok());
        if process.is_some_and(|id| !Path::new("/proc").join(id.to_string()).exists()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

impl Lister {
    /// `/usr/bin/objdump`, else the first in `PATH` that lies in none of `not_in` (the game's
    /// folder and MCI's own). Its answer for a few known instructions must be the one that the
    /// reader of the listing knows.
    pub fn find(folder: &Path, not_in: &[&Path]) -> Result<Lister, String> {
        const WHAT_TO_DO: &str = "the experimental script extender mode needs objdump: install \
                                  your system's package \"binutils\"";
        let path = std::env::var_os("PATH").unwrap_or_default();
        let objdump = std::iter::once(PathBuf::from("/usr/bin"))
            .chain(std::env::split_paths(&path))
            .filter(|dir| dir.is_absolute() && !not_in.iter().any(|bad| dir.starts_with(bad)))
            .map(|dir| dir.join("objdump"))
            .find(|file| file.is_file())
            .ok_or_else(|| format!("{WHAT_TO_DO} (none was found)"))?;
        remove_left_over(folder);
        let lister = Lister {
            objdump,
            folder: folder.to_path_buf(),
        };
        let code = [
            0x51, 0x8b, 0x45, 0x08, 0xff, 0x25, 0x78, 0x56, 0x34, 0x12, 0xc2, 0x08, 0x00,
        ];
        let known = [
            "push ecx",
            "mov eax,DWORD PTR [ebp+0x8]",
            "jmp DWORD PTR ds:0x12345678",
            "ret 0x8",
        ];
        let lines = lister.list(&code, 0x0040_1000)?;
        if lines != known {
            return Err(format!(
                "{WHAT_TO_DO} ({} does not list 32-bit x86 code as GNU binutils does)",
                lister.objdump.display()
            ));
        }
        Ok(lister)
    }

    /// The instructions of `code`, which lies at `from`, one a line; never an empty list.
    pub fn list(&self, code: &[u8], from: u32) -> Result<Vec<String>, String> {
        static COUNT: AtomicU32 = AtomicU32::new(0);
        let number = COUNT.fetch_add(1, Ordering::Relaxed);
        let file = self
            .folder
            .join(format!("listing-{}-{number}.bin", std::process::id()));
        let failed = |why: std::io::Error| format!("{}: {why}", file.display());
        // One left by a run that ended early; a new file only, so a link there is never followed.
        let _ = std::fs::remove_file(&file);
        let written = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file)
            .and_then(|mut f| f.write_all(code));
        let output = written.map_err(failed).and_then(|()| {
            Command::new(&self.objdump)
                .env("LC_ALL", "C")
                .args(["-D", "-b", "binary", "-m", "i386", "-M", "intel"])
                .args([
                    "--no-show-raw-insn",
                    &format!("--adjust-vma={from:#x}"),
                    "--",
                ])
                .arg(&file)
                .stdin(Stdio::null())
                .output()
                .map_err(|why| format!("{}: {why}", self.objdump.display()))
        });
        let _ = std::fs::remove_file(&file);
        let lines: Vec<String> = String::from_utf8_lossy(&output?.stdout)
            .lines()
            .filter_map(|line| {
                let (address, instruction) = line.trim().split_once(":\t")?;
                u32::from_str_radix(address, 16).ok()?;
                Some(instruction.split_whitespace().collect::<Vec<_>>().join(" "))
            })
            .collect();
        if lines.is_empty() {
            return Err(format!(
                "{} listed nothing for the code at {from:08x}",
                self.objdump.display()
            ));
        }
        Ok(lines)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::super::x86::{Facts, TEXT};
    use super::*;
    use std::collections::BTreeSet;

    const FROM: u32 = 0x0040_1000;

    pub fn lister() -> Lister {
        Lister::find(&std::env::temp_dir(), &[]).expect("objdump")
    }

    /// Code made here, with each form that [`Facts`] looks for.
    #[test]
    fn both_readers_find_the_same() {
        let codes: [&[u8]; 31] = [
            // `push ecx; mov eax,[ebp+8]; ret 8`
            &[0x51, 0x8b, 0x45, 0x08, 0xc2, 0x08, 0x00],
            // `mov eax,[esp+4]; ret 4`, `push ecx; mov eax,[esp+4]; ret`
            &[0x8b, 0x44, 0x24, 0x04, 0xc2, 0x04, 0x00],
            &[0x51, 0x8b, 0x44, 0x24, 0x04, 0xc3],
            // `movzx ecx,byte [ebp+0xc]`, `mov eax,[ebp+0x7c]`, `mov eax,[ebp-4]`
            &[0x55, 0x8b, 0xec, 0x0f, 0xb6, 0x4d, 0x0c, 0x5d, 0xc3],
            &[0x55, 0x8b, 0xec, 0x8b, 0x45, 0x7c, 0xc9, 0xc3],
            &[0x8b, 0x45, 0xfc, 0x8b, 0x85, 0x08, 0x00, 0x00, 0x00, 0xc3],
            // Jumps: near, short, through a pointer first and last, by a register, by a table.
            &[0xe9, 0x10, 0, 0, 0, 0xc3],
            &[0xeb, 0x01, 0x90, 0xc3],
            &[0xff, 0x25, 0x78, 0x56, 0x34, 0x12, 0xc3],
            &[0x50, 0x58, 0xff, 0x25, 0x78, 0x56, 0x34, 0x12, 0xc3],
            &[0xff, 0xe0, 0xc3],
            &[0xff, 0x24, 0x8d, 0x78, 0x56, 0x34, 0x12, 0xc3],
            // ECX: `lea ecx,[ecx+0]` is filler, `mov eax,[ecx+4]` reads it, the next four set it.
            &[0x8d, 0x49, 0x00, 0x33, 0xc9, 0xc3],
            &[0x8b, 0x41, 0x04, 0xc3],
            &[0x83, 0xc9, 0xff, 0x8b, 0x44, 0x24, 0x04, 0xc3],
            &[0x83, 0xe1, 0x00, 0xc3],
            &[0x2b, 0xc9, 0xd3, 0xe0, 0xc3],
            &[0x33, 0xc9, 0xd3, 0xe0, 0xc3],
            &[0xe8, 0, 0, 0, 0, 0x8b, 0x01, 0xc3],
            // Filler with a prefix without a use: `cs nop WORD PTR [eax+eax*1+0x0]`
            &[0x66, 0x2e, 0x0f, 0x1f, 0x84, 0, 0, 0, 0, 0, 0xc3],
            // CL and DL: `mov cl,[esp+8]; xor dl,dl`, `sete cl`, `shl eax,cl; add edx,1`
            &[0x8a, 0x4c, 0x24, 0x08, 0x32, 0xd2, 0xc2, 0x04, 0x00],
            &[0x0f, 0x94, 0xc1, 0xc3],
            &[0xd3, 0xe0, 0x83, 0xc2, 0x01, 0xc3],
            // What stands behind the `ret` doesn't count, not even as no code.
            &[0x8b, 0x41, 0x04, 0xc3, 0x0f, 0xff],
            // A jump by a register and a number is none through a pointer.
            &[0xff, 0xa0, 0x78, 0x56, 0x34, 0x12, 0xc3],
            // Prefixes with a use: `mov eax,fs:0x0`, `mov ecx,gs:[ecx+0x4]`, `push DWORD PTR fs:0x0`,
            // `mov cx,[ebp+8]`, `rep stos`, `movss xmm0,[esp+4]`, `lock inc [ecx]`
            &[0x64, 0xa1, 0, 0, 0, 0, 0xc3],
            &[0x65, 0x8b, 0x49, 0x04, 0xc3],
            &[0x64, 0xff, 0x35, 0, 0, 0, 0, 0xc3],
            &[0x66, 0x8b, 0x4d, 0x08, 0xf3, 0xab, 0xc3],
            &[0xf3, 0x0f, 0x10, 0x44, 0x24, 0x04, 0xc3],
            &[0xf0, 0xff, 0x01, 0xc3],
        ];
        let lister = lister();
        for code in codes {
            let own = read(code, FROM).unwrap_or_else(|| panic!("{code:02x?} is left out"));
            let theirs = lister.list(code, FROM).unwrap();
            assert_eq!(Facts::of(&own), Facts::of(&theirs), "{code:02x?}: {own:?}");
        }
    }

    #[test]
    fn what_objdump_writes_its_own_way_is_left_to_it() {
        let codes: &[&[u8]] = &[
            // Nothing, and code that ends without a `ret`, also inside an instruction.
            &[],
            &[0x8b, 0x41, 0x04],
            &[0x8b],
            // A prefix without a use, before a plain instruction, a jump and a `ret`.
            &[0x2e, 0x06, 0xc3],
            &[0x2e, 0x8b, 0x45, 0x08, 0xc3],
            &[0x3e, 0x8b, 0x45, 0x08, 0xc3],
            &[0x64, 0x8b, 0xc1, 0xc3],
            &[0x64, 0xeb, 0x00, 0xc3],
            &[0x66, 0xeb, 0x00, 0xc3],
            &[0x64, 0xff, 0x25, 0x78, 0x56, 0x34, 0x12, 0xc3],
            &[0xf3, 0xc3],
            &[0xf2, 0xc3],
            &[0xf2, 0xe9, 0, 0, 0, 0, 0xc3],
            // `repz mov ecx,...`, `repz push ecx`, `repz call`, `repnz push edx`
            &[0xf3, 0x8b, 0x4d, 0x08, 0xc3],
            &[0xf3, 0x51, 0x8b, 0x44, 0x24, 0x04, 0xc3],
            &[0xf3, 0xe8, 0, 0, 0, 0, 0x8b, 0x01, 0xc3],
            &[0xf2, 0x52, 0x8b, 0x01, 0xc3],
            // Two prefixes, and 16-bit addresses (`mov ecx,[di+0x8]`).
            &[0x64, 0x66, 0x8b, 0x4d, 0x08, 0xc3],
            &[0x67, 0x8b, 0x4d, 0x08, 0xc3],
            // `callw`, `leavew`, `pushw es`, `popw es`, `pushw 0x0`, `pushw 0x1234`, `push cx`,
            // `pushw fs`, `popw fs`
            &[0x66, 0xe8, 0, 0, 0x8b, 0x01, 0xc3],
            &[0x55, 0x66, 0xc9, 0xff, 0x25, 0x78, 0x56, 0x34, 0x12, 0xc3],
            &[0x66, 0x06, 0xc3],
            &[0x66, 0x07, 0xc3],
            &[0x66, 0x6a, 0, 0xc3],
            &[0x66, 0x68, 0x34, 0x12, 0xc3],
            &[0x66, 0x51, 0xc3],
            &[0x66, 0x0f, 0xa0, 0xc3],
            &[0x66, 0x0f, 0xa1, 0xc3],
            // `lea ecx,fs:[ecx+0x0]`, `nop DWORD PTR fs:[eax]`
            &[0x64, 0x8d, 0x49, 0x00, 0x33, 0xc9, 0xc3],
            &[0x64, 0x0f, 0x1f, 0x00, 0xc3],
            // `mov ss,ecx`, `lldt ecx`, `ltr ecx`, `verr ecx`, `verw ecx`
            &[0x8e, 0xd1, 0xc3],
            &[0x0f, 0x00, 0xd1, 0xc3],
            &[0x0f, 0x00, 0xd9, 0xc3],
            &[0x0f, 0x00, 0xe1, 0xc3],
            &[0x0f, 0x00, 0xe9, 0xc3],
            // `imul esi,[ebp+eiz*2+0x72],...`, `mov eax,[eiz*2+0x0]`, `mov eax,[eax+eiz*1+0x8]`
            &[0x69, 0x74, 0x65, 0x72, 0, 0xcc, 0xcc, 0xcc, 0xc3],
            &[0x8b, 0x04, 0x65, 0, 0, 0, 0, 0xc3],
            &[0x8b, 0x44, 0x20, 0x08, 0xc3],
            // The same in a `nop`, and the ones that only iced-x86 calls so.
            &[0x0f, 0x1f, 0x44, 0x25, 0x08, 0xc3],
            &[0x0f, 0x1f, 0x44, 0x65, 0x08, 0xc3],
            &[0x0f, 0x1f, 0x44, 0x64, 0x08, 0xc3],
            &[0x0f, 0x1f, 0x4b, 0xc3, 0xc3],
            &[0x0f, 0x0d, 0xc1, 0xc3],
            &[0x0f, 0x1a, 0x56, 0xc3, 0xc3],
            // `arpl`, a far and a 16-bit `ret`, and no code at all.
            &[0x63, 0xd4, 0xc3],
            &[0xcb],
            &[0x66, 0xc3],
            &[0x0f, 0xff],
            &[0xf0, 0x8b, 0x01, 0xc3],
        ];
        for code in codes {
            assert_eq!(read(code, FROM), None, "{code:02x?}");
        }
    }

    /// Wrong, and kept: objdump writes `ds ds ds lea ecx,...`, which sets ECX, but a line that
    /// begins with `ds` and names ECX counts as one that reads it. MoonlightNVSE.dll has such code
    /// in four places (+0x2188, +0x62b0, +0x62f8, +0x6330).
    #[test]
    fn a_register_set_behind_spare_prefixes_counts_as_read() {
        let code = [0x3e, 0x3e, 0x3e, 0x3e, 0x8d, 0x4d, 0xe8, 0xc3];
        assert_eq!(read(&code, FROM), None);
        let lines = lister().list(&code, FROM).unwrap();
        assert_eq!(Facts::of(&lines).ecx, Some(true), "{lines:?}");
    }

    /// Both readers over the original's functions.
    /// `NV_EXE=.../FalloutNV.exe cargo test ... every_game_function -- --ignored`
    #[test]
    #[ignore = "needs an unencrypted FalloutNV.exe (set NV_EXE)"]
    fn both_readers_find_the_same_in_every_game_function() {
        let exe = std::env::var_os("NV_EXE").expect("NV_EXE: an unencrypted FalloutNV.exe");
        let game = super::super::code(&std::fs::read(exe).unwrap()).unwrap();
        let starts: BTreeSet<u32> = [table!("conv"), table!("native_words")]
            .iter()
            .flat_map(|t| t.lines().filter(|l| !l.starts_with('#')))
            .map(|l| u32::from_str_radix(&l[..8], 16).unwrap())
            .filter(|a| TEXT.contains(a))
            .collect();
        let code = |a: u32, most: usize| {
            let i = (a - TEXT.start) as usize;
            &game[i..(i + most).min(game.len())]
        };
        let lister = lister();
        // How many are the same, and which are left to objdump.
        let compare = |part: &[u32]| {
            let (mut same, mut left) = (0, vec![]);
            let mut open = part.to_vec();
            // Most functions end early; those that don't are read again with more of their code.
            for (most, at_once) in [(0x200, 2000), (0x1000, 250), (0x4000, 60)] {
                let mut longer = vec![];
                for part in open.chunks(at_once) {
                    let pieces: Vec<&[u8]> = part.iter().map(|&a| code(a, most)).collect();
                    for (&at, (from, theirs)) in part.iter().zip(list_all(&lister, &pieces)) {
                        let own = read(code(at, most), from);
                        // Without a `ret`, or with one that the piece's end cuts off.
                        let cut = own.is_none() || !theirs.iter().any(|l| l.starts_with("ret"));
                        if cut && most < 0x4000 {
                            longer.push(at);
                        } else if let Some(own) = own {
                            assert_eq!(Facts::of(&own), Facts::of(&theirs), "{at:08x}");
                            same += 1;
                        } else {
                            left.push(at);
                        }
                    }
                }
                open = longer;
            }
            (same, left)
        };
        let starts: Vec<u32> = starts.into_iter().collect();
        let parts: Vec<(usize, Vec<u32>)> = std::thread::scope(|s| {
            let parts = starts.chunks(starts.len().div_ceil(4));
            let threads: Vec<_> = parts.map(|part| s.spawn(|| compare(part))).collect();
            threads.into_iter().map(|t| t.join().unwrap()).collect()
        });
        let same: usize = parts.iter().map(|p| p.0).sum();
        let left: Vec<u32> = parts.into_iter().flat_map(|p| p.1).collect();
        println!(
            "{same} the same, {} left to objdump: {left:08x?}",
            left.len()
        );
        assert_eq!(same + left.len(), starts.len());
        assert!(left.len() < 200, "nearly all are read without objdump");
    }

    /// Objdump's lines for each piece and where it lay, by one run: for one each it would start
    /// 70,000 times.
    pub fn list_all(lister: &Lister, pieces: &[&[u8]]) -> Vec<(u32, Vec<String>)> {
        const MARK: &str = "mov eax,0x5ee7a11e";
        let (mut all, mut places) = (vec![], vec![]);
        for piece in pieces {
            places.push(FROM + all.len() as u32);
            all.extend_from_slice(piece);
            // Back in step after a piece that ends inside an instruction, then the mark.
            all.extend([0x90; 32]);
            all.extend([0xb8, 0x1e, 0xa1, 0xe7, 0x5e]);
        }
        let lines = lister.list(&all, FROM).unwrap();
        let mut parts = lines.split(|l| l == MARK).map(<[String]>::to_vec);
        let listed: Vec<_> = places.into_iter().zip(parts.by_ref()).collect();
        assert_eq!((listed.len(), parts.count()), (pieces.len(), 1), "marks");
        listed
    }
}
