// SPDX-License-Identifier: GPL-2.0-or-later
//
// Intel 80286 architectural types, 6-byte Prefetch Instruction Queue (PIQ),
// segment descriptor caches, fault types, and 80286 cycle timing table.

use serde::{Deserialize, Serialize};

// --- 80286 Machine Status Word (MSW) bits ---
pub const MSW_PE: u16 = 0x0001; // Protection Enable (cannot be cleared by LMSW)
pub const MSW_MP: u16 = 0x0002; // Monitor Processor Extension
pub const MSW_EM: u16 = 0x0004; // Emulate Processor Extension
pub const MSW_TS: u16 = 0x0008; // Task Switched
pub const MSW_UPPER_ONES: u16 = 0xFFF0; // 80286 SMSW always reads bits 4..15 as 1

// --- 80286 Exception Vectors ---
pub const EXC_DE: u8 = 0; // Divide Error (fault)
pub const EXC_BR: u8 = 5; // BOUND Range Exceeded (fault)
pub const EXC_UD: u8 = 6; // Invalid Opcode (fault)
pub const EXC_NM: u8 = 7; // Processor Extension Not Available (fault)
pub const EXC_DF: u8 = 8; // Double Fault (abort, error code 0)
pub const EXC_TS: u8 = 10; // Invalid TSS (fault, error code)
pub const EXC_NP: u8 = 11; // Segment Not Present (fault, error code)
pub const EXC_SS: u8 = 12; // Stack Segment Fault (fault, error code)
pub const EXC_GP: u8 = 13; // General Protection Fault (fault, error code)

// --- 80286 System Descriptor Types (S = 0, access & 0x0F) ---
pub const SYS_TYPE_TSS_AVAIL: u8 = 0x01;
pub const SYS_TYPE_LDT: u8 = 0x02;
pub const SYS_TYPE_TSS_BUSY: u8 = 0x03;
pub const SYS_TYPE_CALL_GATE: u8 = 0x04;
pub const SYS_TYPE_TASK_GATE: u8 = 0x05;
pub const SYS_TYPE_INT_GATE: u8 = 0x06;
pub const SYS_TYPE_TRAP_GATE: u8 = 0x07;

/// Maximum instruction length on Intel 80286 (bytes, including prefixes).
pub const I286_MAX_INST_LEN: u8 = 10;

/// Shared Prefetch Instruction Queue capacity (6 bytes on both NEC V30 uPD70116
/// and Intel 80286, matching their 16-bit external data bus).
pub const PREFETCH_QUEUE_LEN: usize = 6;

/// NEC V30 (uPD70116) Prefetch Instruction Queue capacity (6 bytes).
#[allow(unused)]
pub const V30_PREFETCH_LEN: usize = PREFETCH_QUEUE_LEN;

/// Intel 80286 Prefetch Instruction Queue capacity (6 bytes).
#[allow(unused)]
pub const I286_PREFETCH_LEN: usize = PREFETCH_QUEUE_LEN;

/// Intel 80286 instruction cycle timings (matching `TimingType` index order in `cpu_state.rs`).
/// Referenced from Intel iAPX 286 Programmer's Reference Manual & MAME `i86/i286.cpp`.
pub(super) const CYCLES_286: [u64; 212] = [
    23, 17, /* exception, IRET */
    0, 0, 3, 2, /* INT3 (+23), INT imm (+23), INTO nt (3), INTO t (+23) */
    0, /* segment / REP / LOCK prefix overrides (absorbed in 286 decoder, 1 min in loop) */
    2, 2, 2, /* flag operations, LAHF, SAHF */
    3, 3, 16, 14, /* arithmetic adjusts: AAA, AAS, AAM, AAD */
    3, 3, /* decimal adjusts: DAA, DAS */
    2, 2, /* sign extension: CBW, CWD */
    2, 7, 3, 3, 3, 5, /* misc: HLT, LES/LDS, LEA, NOP, WAIT, XLAT */
    7, 7, 11, /* direct JMPs: short, near, far */
    7, 11, 15, /* indirect JMPs: r16, m16, m32 */
    7, 13, /* direct CALLs: near, far */
    7, 11, 16, /* indirect CALLs: r16, m16, m32 */
    11, 15, 11, 15, /* returns: RET near, RET far, RET near imm, RET far imm */
    3, 7, 4, 8, /* conditional JMPs: Jcc nt/t, JCXZ nt/t */
    4, 8, 4, 8, /* loops: LOOP nt/t, LOOPE/LOOPNE nt/t */
    5, 5, 5, 5, /* port reads: IN imm8/16, IN DX 8/16 */
    3, 3, 3, 3, /* port writes: OUT imm8/16, OUT DX 8/16 */
    2, 5, 3, /* move, 8-bit: r<-r, r<-m, m<-r */
    2, 3, /* move, 8-bit immediate: r<-i, m<-i */
    2, 5, 3, /* move, 16-bit: r<-r, r<-m, m<-r */
    2, 3, /* move, 16-bit immediate: r<-i, m<-i */
    5, 5, 3, 3, /* move, AL/AX memory: AL<-m, AX<-m, m<-AL, m<-AX */
    2, 5, 2, 3, /* move, segment registers: s<-r, s<-m, r<-s, m<-s */
    3, 5, /* exchange, 8-bit: r<->r, r<->m */
    3, 5, 3, /* exchange, 16-bit: r<->r, r<->m, AX<->r */
    3, 5, 3, 3, /* pushes: r16, m16, seg, flags */
    5, 5, 5, 5, /* pops: r16, m16, seg, flags */
    2, 7, 7, /* ALU ops, 8-bit: r<-r, r<-m, m<-r */
    3, 7, 6, /* ALU ops, 8-bit immediate: r<-i, m<-i, m<-i(CMP/TEST) */
    2, 7, 7, /* ALU ops, 16-bit: r<-r, r<-m, m<-r */
    3, 7, 6, /* ALU ops, 16-bit immediate: r<-i, m<-i, m<-i(CMP/TEST) */
    3, 7, 6, /* ALU ops, 16-bit w/8-bit immediate: r<-i8, m<-i8, m<-i8(CMP) */
    13, 21, 16, 24, /* MUL: r8, r16, m8, m16 */
    13, 21, 16, 24, /* IMUL: r8, r16, m8, m16 */
    14, 22, 17, 25, /* DIV: r8, r16, m8, m16 */
    17, 25, 20, 28, /* IDIV: r8, r16, m8, m16 */
    2, 2, 7, 7, /* INC/DEC: r8, r16, m8, m16 */
    2, 2, 7, 7, /* NEG/NOT: r8, r16, m8, m16 */
    2, 5, 1, /* reg shift/rotate: 1, base, per-bit */
    7, 8, 1, /* m8 shift/rotate: 1, base, per-bit */
    7, 8, 1, /* m16 shift/rotate: 1, base, per-bit */
    8, 5, 9, /* CMPS 8-bit: single, REP base, REP per-iter */
    8, 5, 9, /* CMPS 16-bit */
    7, 5, 8, /* SCAS 8-bit */
    7, 5, 8, /* SCAS 16-bit */
    5, 5, 4, /* LODS 8-bit */
    5, 5, 4, /* LODS 16-bit */
    3, 4, 3, /* STOS 8-bit */
    3, 4, 3, /* STOS 16-bit */
    5, 5, 4, /* MOVS 8-bit */
    5, 5, 4, /* MOVS 16-bit */
    5, 5, 4, /* INS 8-bit */
    5, 5, 4, /* INS 16-bit */
    5, 5, 4, /* OUTS 8-bit */
    5, 5, 4, /* OUTS 16-bit */
    3, 17, 19, /* PUSH immediate, PUSHA, POPA */
    21, 24, /* IMUL immediate 8-bit: r, m */
    21, 24, /* IMUL immediate 16-bit: r, m */
    11, 15, 16, 4, 5,  /* ENTER 0/1/base/per-level, LEAVE */
    13, /* BOUND */
    /* Unused V30 0x0F slots (kept for identical array length) */
    3, 12, 4, 13, 5, 14, 6, 15, 4, 14, 5, 15, 7, 19, 13, 28, 17, 32, 113, 87, 55, 44, 50,
];

#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CpuModel {
    #[default]
    V30,
    I286,
}

impl CpuModel {
    pub fn label(self) -> &'static str {
        match self {
            CpuModel::V30 => "NEC V30",
            CpuModel::I286 => "Intel 80286",
        }
    }

    pub fn config_str(self) -> &'static str {
        match self {
            CpuModel::V30 => "v30",
            CpuModel::I286 => "i286",
        }
    }
}

/// Fault raised during 80286 instruction fetch, decode, or execution.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuFault {
    pub vector: u8,
    pub error_code: Option<u16>,
}

impl CpuFault {
    #[inline]
    pub const fn new(vector: u8) -> Self {
        Self {
            vector,
            error_code: None,
        }
    }

    #[inline]
    pub const fn with_code(vector: u8, code: u16) -> Self {
        Self {
            vector,
            error_code: Some(code),
        }
    }

    #[inline]
    pub const fn de() -> Self {
        Self::new(EXC_DE)
    }

    #[inline]
    pub const fn br() -> Self {
        Self::new(EXC_BR)
    }

    #[inline]
    pub const fn ud() -> Self {
        Self::new(EXC_UD)
    }

    #[inline]
    pub const fn nm() -> Self {
        Self::new(EXC_NM)
    }

    #[inline]
    pub const fn ts(code: u16) -> Self {
        Self::with_code(EXC_TS, code)
    }

    #[inline]
    pub const fn np(code: u16) -> Self {
        Self::with_code(EXC_NP, code)
    }

    #[inline]
    pub const fn ss(code: u16) -> Self {
        Self::with_code(EXC_SS, code)
    }

    #[inline]
    pub const fn gp(code: u16) -> Self {
        Self::with_code(EXC_GP, code)
    }

    /// Contributory exceptions that combine into `#DF` (INT 8) if a second
    /// contributory fault occurs while delivering the first.
    #[inline]
    pub const fn is_contributory(self) -> bool {
        matches!(self.vector, EXC_DE | EXC_TS | EXC_NP | EXC_SS | EXC_GP)
    }
}

/// Hidden descriptor cache attached to each segment register (`ES`, `CS`, `SS`, `DS`)
/// as well as `LDTR` and `TR`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SegmentCache {
    /// 24-bit physical base address (`0x000000..=0xFFFFFF`).
    pub base: u32,
    /// 16-bit segment limit.
    pub limit: u16,
    /// Access rights byte: `P(7) | DPL(6:5) | S(4) | Type(3:0)`.
    pub access: u8,
    /// False for null selectors in Protected Mode or unloaded `LDTR`/`TR`.
    pub valid: bool,
}

impl SegmentCache {
    #[inline]
    pub const fn real_mode(selector: u16) -> Self {
        Self {
            base: (selector as u32) << 4,
            limit: 0xFFFF,
            access: 0x93, // Present, DPL=0, Data, Writable, Accessed
            valid: true,
        }
    }

    #[inline]
    pub const fn reset_cs_286() -> Self {
        // Intel 80286 reset: CS selector = 0xF000, hidden base = 0xFF0000, limit = 0xFFFF
        Self {
            base: 0xFF0000,
            limit: 0xFFFF,
            access: 0x9B, // Present, DPL=0, Code, Readable, Accessed
            valid: true,
        }
    }

    #[inline]
    pub const fn invalid() -> Self {
        Self {
            base: 0,
            limit: 0,
            access: 0,
            valid: false,
        }
    }

    #[inline]
    pub const fn is_present(self) -> bool {
        (self.access & 0x80) != 0
    }

    #[inline]
    pub const fn dpl(self) -> u8 {
        (self.access >> 5) & 0x03
    }

    #[inline]
    pub const fn is_system(self) -> bool {
        (self.access & 0x10) == 0
    }

    #[inline]
    pub const fn is_code(self) -> bool {
        (self.access & 0x18) == 0x18
    }

    #[inline]
    pub const fn is_conforming(self) -> bool {
        self.is_code() && (self.access & 0x04) != 0
    }

    #[inline]
    pub const fn is_readable(self) -> bool {
        if self.is_system() {
            false
        } else if self.is_code() {
            (self.access & 0x02) != 0
        } else {
            true
        }
    }

    #[inline]
    pub const fn is_writable(self) -> bool {
        !self.is_system() && !self.is_code() && (self.access & 0x02) != 0
    }

    #[inline]
    pub const fn is_expand_down(self) -> bool {
        !self.is_system() && !self.is_code() && (self.access & 0x04) != 0
    }

    /// Checks whether `[offset, offset + size - 1]` fits within this segment's limit
    /// without 16-bit wraparound.
    #[inline]
    pub const fn check_limit(self, offset: u16, size: u16) -> bool {
        let start = offset as u32;
        let end = start + (size as u32) - 1;
        if self.is_expand_down() {
            start > (self.limit as u32) && end <= 0xFFFF
        } else {
            end <= (self.limit as u32)
        }
    }
}

impl Default for SegmentCache {
    fn default() -> Self {
        Self::real_mode(0)
    }
}

/// 80286 Descriptor Table Register (`GDTR` / `IDTR`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DescriptorTableReg {
    pub base: u32,  // 24-bit physical base
    pub limit: u16, // 16-bit table limit
}

impl Default for DescriptorTableReg {
    fn default() -> Self {
        Self {
            base: 0,
            limit: 0xFFFF,
        }
    }
}

/// Decoded 8-byte 80286 descriptor from GDT / LDT / IDT.
#[derive(Debug, Clone, Copy)]
pub struct RawDescriptor {
    pub limit: u16,     // Segment limit, or Gate target IP offset
    pub base: u32,      // 24-bit base, or (lo16 = gate selector, hi8 = word count)
    pub access: u8,     // Access rights byte (byte 5)
    pub phys_addr: u32, // 24-bit physical address of the descriptor in memory
}

impl RawDescriptor {
    #[inline]
    pub fn from_bytes(b: [u8; 8], phys_addr: u32) -> Self {
        let limit = u16::from_le_bytes([b[0], b[1]]);
        let base = (b[2] as u32) | ((b[3] as u32) << 8) | ((b[4] as u32) << 16);
        let access = b[5];
        Self {
            limit,
            base,
            access,
            phys_addr,
        }
    }

    #[inline]
    pub const fn to_cache(self) -> SegmentCache {
        SegmentCache {
            base: self.base & 0xFF_FFFF,
            limit: self.limit,
            access: self.access,
            valid: true,
        }
    }

    #[inline]
    pub const fn is_present(self) -> bool {
        (self.access & 0x80) != 0
    }

    #[inline]
    pub const fn dpl(self) -> u8 {
        (self.access >> 5) & 0x03
    }

    #[inline]
    pub const fn is_system(self) -> bool {
        (self.access & 0x10) == 0
    }

    #[inline]
    pub const fn sys_type(self) -> u8 {
        self.access & 0x0F
    }

    #[inline]
    pub const fn gate_offset(self) -> u16 {
        self.limit
    }

    #[inline]
    pub const fn gate_selector(self) -> u16 {
        (self.base & 0xFFFF) as u16
    }

    #[inline]
    pub const fn gate_word_count(self) -> u8 {
        ((self.base >> 16) & 0x1F) as u8
    }
}

/// Active `REP` / `REPE` / `REPNE` / `REPC` / `REPNC` string instruction state on
/// NEC V30 and Intel 80286 so iterations execute without re-fetching bytes from
/// (or flushing) the 6-byte Prefetch Instruction Queue.
#[derive(Debug, Clone, Copy)]
pub struct RepResumeState {
    pub opcode: u8,
    pub rep_type: u8,
    pub seg_override: bool,
    pub use_seg_id: usize,
    pub first_ip: u16,
    pub next_ip: u16,
}

/// 6-byte Prefetch Instruction Queue (FIFO) shared by NEC V30 and Intel 80286.
#[derive(Debug, Clone)]
pub struct PrefetchQueue {
    buf: [u8; PREFETCH_QUEUE_LEN],
    head: usize,
    len: usize,
    cur_ip: u16,
    fetch_ip: u16,
    cs_base: u32,
    cs_limit: u16,
    synced: bool,
}

impl PrefetchQueue {
    pub const fn new() -> Self {
        Self {
            buf: [0; PREFETCH_QUEUE_LEN],
            head: 0,
            len: 0,
            cur_ip: 0,
            fetch_ip: 0,
            cs_base: 0,
            cs_limit: 0xFFFF,
            synced: false,
        }
    }

    #[inline]
    pub fn flush(&mut self) {
        self.head = 0;
        self.len = 0;
        self.synced = false;
    }

    #[inline]
    pub const fn len(&self) -> usize {
        self.len
    }

    /// Copies queued prefetch bytes in FIFO order without mutating the queue.
    pub fn peek_bytes(&self) -> ([u8; PREFETCH_QUEUE_LEN], u8) {
        let mut out = [0u8; PREFETCH_QUEUE_LEN];
        for i in 0..self.len.min(PREFETCH_QUEUE_LEN) {
            out[i] = self.buf[(self.head + i) % PREFETCH_QUEUE_LEN];
        }
        (out, self.len.min(PREFETCH_QUEUE_LEN) as u8)
    }

    /// Synchronizes the queue cursor to `(cs_base, cs_limit, ip)`.
    /// If external code or a branch changed `CS`/`IP`, flushes stale bytes.
    #[inline]
    pub fn sync_cursor(&mut self, cs_base: u32, cs_limit: u16, ip: u16) {
        if !self.synced || self.cs_base != cs_base || self.cs_limit != cs_limit || self.cur_ip != ip
        {
            self.head = 0;
            self.len = 0;
            self.cur_ip = ip;
            self.fetch_ip = ip;
            self.cs_base = cs_base;
            self.cs_limit = cs_limit;
            self.synced = true;
        }
    }

    /// Refills the queue up to 6 bytes from memory, stopping cleanly before
    /// exceeding `cs_limit` (in Protected Mode) or wrapping past `0xFFFF` on limited segments.
    /// On NEC V30 (`protected_mode = false`, `cs_limit = 0xFFFF`), `fetch_ip` wraps freely
    /// across `0xFFFF -> 0x0000` within the 64KB code segment.
    pub fn refill<F>(
        &mut self,
        cs_base: u32,
        cs_limit: u16,
        ip: u16,
        protected_mode: bool,
        mut read_phys: F,
    ) where
        F: FnMut(u32) -> u8,
    {
        self.sync_cursor(cs_base, cs_limit, ip);
        while self.len < PREFETCH_QUEUE_LEN {
            if protected_mode {
                // Do not speculatively fetch past CS.limit or wrap 0xFFFF -> 0x0000.
                if self.fetch_ip > cs_limit {
                    break;
                }
                if self.len > 0 && self.fetch_ip == 0 && self.cur_ip > 0 {
                    break;
                }
            } else if cs_limit < 0xFFFF && self.fetch_ip > cs_limit {
                break;
            }
            let phys = (cs_base.wrapping_add(self.fetch_ip as u32)) & 0xFF_FFFF;
            let byte = read_phys(phys);
            let tail = (self.head + self.len) % PREFETCH_QUEUE_LEN;
            self.buf[tail] = byte;
            self.len += 1;
            if protected_mode && self.fetch_ip == 0xFFFF {
                // Prevent wraparound on the next speculative byte
                self.fetch_ip = 0;
                break;
            }
            self.fetch_ip = self.fetch_ip.wrapping_add(1);
        }
    }

    /// Pops one byte from the head of the queue, refilling first if empty.
    /// Returns `None` if the requested `ip` exceeds `cs_limit` (caller raises `#GP(0)`).
    pub fn pop<F>(
        &mut self,
        cs_base: u32,
        cs_limit: u16,
        ip: u16,
        protected_mode: bool,
        read_phys: F,
    ) -> Option<u8>
    where
        F: FnMut(u32) -> u8,
    {
        self.sync_cursor(cs_base, cs_limit, ip);
        if (protected_mode || cs_limit < 0xFFFF) && ip > cs_limit {
            return None;
        }
        if self.len == 0 {
            self.refill(cs_base, cs_limit, ip, protected_mode, read_phys);
            if self.len == 0 {
                return None;
            }
        }
        let b = self.buf[self.head];
        self.head = (self.head + 1) % PREFETCH_QUEUE_LEN;
        self.len -= 1;
        self.cur_ip = self.cur_ip.wrapping_add(1);
        Some(b)
    }
}

impl Default for PrefetchQueue {
    fn default() -> Self {
        Self::new()
    }
}
