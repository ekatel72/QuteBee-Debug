// SPDX-License-Identifier: GPL-2.0-or-later

use iced_x86::{Code, Decoder, DecoderOptions, Formatter, IntelFormatter};
use qutebee_core::emu_api::{CpuModel, CpuSnapshot, EmuCore};

const REG8_NAMES: [&str; 8] = ["al", "cl", "dl", "bl", "ah", "ch", "dh", "bh"];
const REG16_NAMES: [&str; 8] = ["ax", "cx", "dx", "bx", "sp", "bp", "si", "di"];
const RM16_BASES: [&str; 8] = ["bx+si", "bx+di", "bp+si", "bp+di", "si", "di", "bp", "bx"];

/// Single decoded 16-bit instruction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisasmInstruction {
    pub seg: u16,
    pub off: u16,
    pub bytes: Vec<u8>,
    pub text: String,
    /// True for `CALL`, `INT`, `REP*` string ops, and `LOOP*` instructions.
    pub is_step_over_target: bool,
}

impl DisasmInstruction {
    pub fn len(&self) -> usize {
        self.bytes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Formats as a single tab-separated line: `<SEG>:<OFF>\t<HEX_BYTES>\t<TEXT>`.
    pub fn format_tsv_line(&self) -> String {
        let mut hex = String::with_capacity(self.bytes.len() * 2);
        for &b in &self.bytes {
            use std::fmt::Write as _;
            let _ = write!(hex, "{b:02X}");
        }
        format!("{:04X}:{:04X}\t{hex}\t{}", self.seg, self.off, self.text)
    }
}

/// Maximum instruction count accepted per disassembly request (guards FFI/IPC against OOM).
pub const MAX_DISASM_COUNT: usize = 65_536;

fn make_intel_formatter() -> IntelFormatter {
    let mut formatter = IntelFormatter::new();
    formatter.options_mut().set_hex_prefix("0x");
    formatter.options_mut().set_hex_suffix("");
    formatter.options_mut().set_uppercase_hex(true);
    formatter
}

/// Formats a slice of decoded instructions into newline-separated TSV lines.
pub fn format_disasm_tsv(lines: &[DisasmInstruction]) -> String {
    let mut text = String::with_capacity(lines.len() * 32);
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            text.push('\n');
        }
        text.push_str(&line.format_tsv_line());
    }
    text
}

/// Reads up to `dst.len()` instruction bytes at `seg:off`, respecting 80286 Protected Mode
/// segment descriptor caches (`seg_cache`: `[ES, CS, SS, DS]`) when `cpu.protected_mode != 0`.
/// Returns the number of readable bytes written into `dst`.
pub(crate) fn peek_code_bytes(
    core: &EmuCore,
    cpu: &CpuSnapshot,
    seg: u16,
    off: u16,
    dst: &mut [u8],
) -> usize {
    if dst.is_empty() {
        return 0;
    }
    if cpu.protected_mode != 0 {
        // Prefer CS cache first (index 1), then ES/SS/DS if `seg` matches a loaded selector.
        let cached = [
            (cpu.cs, cpu.seg_cache[1]),
            (cpu.ds, cpu.seg_cache[3]),
            (cpu.es, cpu.seg_cache[0]),
            (cpu.ss, cpu.seg_cache[2]),
        ]
        .into_iter()
        .find_map(|(sel, cache)| (sel == seg && cache.valid != 0).then_some(cache));

        if let Some(cache) = cached {
            if off > cache.limit {
                return 0;
            }
            let avail = ((cache.limit - off) as usize)
                .saturating_add(1)
                .min(dst.len());
            let phys = cache.base.wrapping_add(off as u32) & 0xFF_FFFF;
            core.peek_phys(phys, &mut dst[..avail]);
            return avail;
        }
    }
    core.peek_seg_off(seg, off, dst);
    dst.len()
}

/// Disassembles up to `count.min(MAX_DISASM_COUNT)` consecutive 16-bit instructions starting at `seg:off`.
pub fn disassemble_from_core(
    core: &EmuCore,
    seg: u16,
    off: u16,
    count: usize,
) -> Vec<DisasmInstruction> {
    let clamped = count.min(MAX_DISASM_COUNT);
    let model = core.cpu_model();
    let cpu_snap = core.snapshot().cpu;
    let mut formatter = make_intel_formatter();
    let mut out = Vec::with_capacity(clamped.min(4096));
    let mut cur_off = off;
    let mut buf = [0u8; 16];

    for _ in 0..clamped {
        let n = peek_code_bytes(core, &cpu_snap, seg, cur_off, &mut buf);
        let instr = decode_one_with_formatter(&buf[..n], seg, cur_off, model, &mut formatter);
        let step = instr.bytes.len().max(1) as u16;
        out.push(instr);
        cur_off = cur_off.wrapping_add(step);
    }
    out
}

/// Decodes a single 16-bit instruction from `bytes` at `seg:off`.
pub fn decode_one(bytes: &[u8], seg: u16, off: u16, cpu_model: CpuModel) -> DisasmInstruction {
    let mut formatter = make_intel_formatter();
    decode_one_with_formatter(bytes, seg, off, cpu_model, &mut formatter)
}

fn decode_one_with_formatter(
    bytes: &[u8],
    seg: u16,
    off: u16,
    cpu_model: CpuModel,
    formatter: &mut IntelFormatter,
) -> DisasmInstruction {
    if bytes.is_empty() {
        return DisasmInstruction {
            seg,
            off,
            bytes: Vec::new(),
            text: "db ??".to_string(),
            is_step_over_target: false,
        };
    }

    if cpu_model == CpuModel::V30 {
        if let Some((len, text)) = try_decode_v30_0f(bytes) {
            return DisasmInstruction {
                seg,
                off,
                bytes: bytes[..len].to_vec(),
                text,
                is_step_over_target: false,
            };
        }
    }

    let mut decoder = Decoder::with_ip(16, bytes, u64::from(off), DecoderOptions::LOADALL286);
    let instr = decoder.decode();

    if instr.code() == Code::INVALID {
        return DisasmInstruction {
            seg,
            off,
            bytes: vec![bytes[0]],
            text: format!("db 0x{:02X}", bytes[0]),
            is_step_over_target: false,
        };
    }

    let len = instr.len().clamp(1, bytes.len());
    let mut text = String::new();
    formatter.format(&instr, &mut text);

    let slice = &bytes[..len];
    DisasmInstruction {
        seg,
        off,
        bytes: slice.to_vec(),
        text,
        is_step_over_target: is_step_over_bytes(slice),
    }
}

/// Returns `true` if the encoded 16-bit instruction is a `CALL`, `INT`, `REP*` string op,
/// or `LOOP*` instruction that `step_over` should run past using a temporary return breakpoint.
pub fn is_step_over_bytes(bytes: &[u8]) -> bool {
    let mut pos = 0usize;
    let mut has_rep = false;
    while pos < bytes.len() {
        match bytes[pos] {
            0x26 | 0x2E | 0x36 | 0x3E | 0xF0 => pos += 1,
            0xF2 | 0xF3 => {
                has_rep = true;
                pos += 1;
            }
            _ => break,
        }
    }
    if pos >= bytes.len() {
        return false;
    }
    let op = bytes[pos];
    if has_rep && matches!(op, 0x6C..=0x6F | 0xA4..=0xA7 | 0xAA..=0xAF) {
        return true;
    }
    match op {
        0xE8 | 0x9A => true, // CALL rel16 / CALL ptr16:16
        0xCC..=0xCE => true, // INT 3 / INT imm8 / INTO
        0xE0..=0xE2 => true, // LOOPNE / LOOPE / LOOP
        0xFF if pos + 1 < bytes.len() => {
            let reg_ext = (bytes[pos + 1] >> 3) & 0x07;
            reg_ext == 2 || reg_ext == 3 // CALL r/m16 / CALL m16:16
        }
        _ => false,
    }
}

/// Decodes NEC V30 (`uPD70116`) `0x0F` two-byte extended instructions not supported by `iced-x86`.
fn try_decode_v30_0f(bytes: &[u8]) -> Option<(usize, String)> {
    let mut pos = 0usize;
    let mut seg_override: Option<&'static str> = None;
    let mut prefix_str = String::new();

    while pos < bytes.len() {
        match bytes[pos] {
            0x26 => seg_override = Some("es:"),
            0x2E => seg_override = Some("cs:"),
            0x36 => seg_override = Some("ss:"),
            0x3E => seg_override = Some("ds:"),
            0xF0 => prefix_str.push_str("lock "),
            0xF2 => prefix_str.push_str("repne "),
            0xF3 => prefix_str.push_str("repe "),
            _ => break,
        }
        pos += 1;
    }

    if pos + 1 >= bytes.len() || bytes[pos] != 0x0F {
        return None;
    }
    let sub = bytes[pos + 1];
    let body = &bytes[pos + 2..];

    let (consumed, mnemonic) = match sub {
        // Bit operations with CL: 0x10..=0x17
        0x10..=0x17 => {
            let is_word = (sub & 1) != 0;
            let op_name = match sub >> 1 {
                0x08 => "test1",
                0x09 => "clr1",
                0x0A => "set1",
                _ => "not1",
            };
            let (rm_len, rm_str) = decode_modrm16(body, is_word, seg_override)?;
            (rm_len, format!("{op_name} {rm_str}, cl"))
        }
        // Bit operations with immediate: 0x18..=0x1F
        0x18..=0x1F => {
            let is_word = (sub & 1) != 0;
            let op_name = match sub >> 1 {
                0x0C => "test1",
                0x0D => "clr1",
                0x0E => "set1",
                _ => "not1",
            };
            let (rm_len, rm_str) = decode_modrm16(body, is_word, seg_override)?;
            let imm = *body.get(rm_len)?;
            let bit = if is_word { imm & 0x0F } else { imm & 0x07 };
            (rm_len + 1, format!("{op_name} {rm_str}, 0x{bit:02X}"))
        }
        // Packed BCD string operations
        0x20 => (0, "add4s".to_string()),
        0x22 => (0, "sub4s".to_string()),
        0x26 => (0, "cmp4s".to_string()),
        // BCD nibble rotate
        0x28 => {
            let (rm_len, rm_str) = decode_modrm16(body, false, seg_override)?;
            (rm_len, format!("rol4 {rm_str}"))
        }
        0x2A => {
            let (rm_len, rm_str) = decode_modrm16(body, false, seg_override)?;
            (rm_len, format!("ror4 {rm_str}"))
        }
        // Bitfield INS / EXT (reg, reg)
        0x31 | 0x33 => {
            let modrm = *body.first()?;
            let pos_reg = REG8_NAMES[(modrm & 0x07) as usize];
            let len_reg = REG8_NAMES[((modrm >> 3) & 0x07) as usize];
            let op_name = if sub == 0x31 { "ins" } else { "ext" };
            (1, format!("{op_name} {pos_reg}, {len_reg}"))
        }
        // Bitfield INS / EXT (reg, imm4)
        0x39 | 0x3B => {
            let modrm = *body.first()?;
            let imm = *body.get(1)? & 0x0F;
            let pos_reg = REG8_NAMES[(modrm & 0x07) as usize];
            let op_name = if sub == 0x39 { "ins" } else { "ext" };
            (2, format!("{op_name} {pos_reg}, 0x{imm:02X}"))
        }
        // 8080 emulation mode vector call
        0xFF => {
            let vec_num = *body.first()?;
            (1, format!("brkem 0x{vec_num:02X}"))
        }
        _ => return None,
    };

    Some((pos + 2 + consumed, format!("{prefix_str}{mnemonic}")))
}

fn decode_modrm16(
    bytes: &[u8],
    is_word: bool,
    seg_override: Option<&'static str>,
) -> Option<(usize, String)> {
    let modrm = *bytes.first()?;
    let mode = modrm >> 6;
    let rm = (modrm & 0x07) as usize;

    if mode == 3 {
        let name = if is_word {
            REG16_NAMES[rm]
        } else {
            REG8_NAMES[rm]
        };
        return Some((1, name.to_string()));
    }

    let size_ptr = if is_word { "word ptr" } else { "byte ptr" };
    let seg = seg_override.unwrap_or("");

    match mode {
        0 => {
            if rm == 6 {
                let lo = *bytes.get(1)?;
                let hi = *bytes.get(2)?;
                let disp = u16::from_le_bytes([lo, hi]);
                Some((3, format!("{size_ptr} {seg}[0x{disp:04X}]")))
            } else {
                Some((1, format!("{size_ptr} {seg}[{}]", RM16_BASES[rm])))
            }
        }
        1 => {
            let disp = *bytes.get(1)? as i8;
            let base = RM16_BASES[rm];
            if disp < 0 {
                let abs = disp.unsigned_abs();
                Some((2, format!("{size_ptr} {seg}[{base}-0x{abs:02X}]")))
            } else {
                Some((2, format!("{size_ptr} {seg}[{base}+0x{disp:02X}]")))
            }
        }
        2 => {
            let lo = *bytes.get(1)?;
            let hi = *bytes.get(2)?;
            let disp = u16::from_le_bytes([lo, hi]);
            let base = RM16_BASES[rm];
            Some((3, format!("{size_ptr} {seg}[{base}+0x{disp:04X}]")))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_x86_16bit_and_v30_0f_extensions() {
        let mov = decode_one(&[0xB8, 0x00, 0x3D], 0x1000, 0x0100, CpuModel::V30);
        assert_eq!(mov.len(), 3);
        assert!(mov.text.contains("mov"));
        assert!(!mov.is_step_over_target);

        let call = decode_one(&[0xE8, 0x10, 0x00], 0x1000, 0x0103, CpuModel::V30);
        assert_eq!(call.len(), 3);
        assert!(call.is_step_over_target);

        let test1 = decode_one(&[0x0F, 0x18, 0xC0, 0x03], 0x1000, 0x0200, CpuModel::V30);
        assert_eq!(test1.len(), 4);
        assert_eq!(test1.text, "test1 al, 0x03");

        let add4s = decode_one(&[0x0F, 0x20], 0x1000, 0x0204, CpuModel::V30);
        assert_eq!(add4s.len(), 2);
        assert_eq!(add4s.text, "add4s");

        let ins = decode_one(&[0x0F, 0x39, 0xC1, 0x07], 0x1000, 0x0206, CpuModel::V30);
        assert_eq!(ins.len(), 4);
        assert_eq!(ins.text, "ins cl, 0x07");

        let loadall = decode_one(&[0x0F, 0x05], 0xF000, 0x0000, CpuModel::I286);
        assert_eq!(loadall.len(), 2);
        assert!(loadall.text.contains("loadall"));
    }
}
