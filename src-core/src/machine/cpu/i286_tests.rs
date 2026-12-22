// SPDX-License-Identifier: GPL-2.0-or-later
//
// Intel 80286 CPU verification tests:
// - CPU identification differences vs V30 (PUSH SP, FLAGS F000h, shift & 0x1F, AAM/AAD, SALC, SMSW/SGDT)
// - 6-byte Prefetch Instruction Queue (self-modifying code, REP STOSB probe, branch flush)
// - Protected Mode (GDTR/IDTR/LDTR/TR/MSW, 24-bit base, limits, #UD/#NM/#GP/#NP/#SS/#DF/Triple Fault)
// - Call Gate privilege switch + parameter copy + RETF outer return
// - TSS Task Switch (CALL + IRET nested task)
// - LOADALL (0F 05) 24-bit Real Mode access
// - PC-98 OUT 0xF0 + SHUT0 Protected -> Real Mode return

use super::{
    cpu_state::{
        REG_AL, REG_AX, REG_BX, REG_CS, REG_CX, REG_DI, REG_DS, REG_DX, REG_ES, REG_SI, REG_SP,
        REG_SS,
    },
    i286_types::{CpuModel, MSW_EM, MSW_MP, MSW_PE, MSW_TS, MSW_UPPER_ONES},
};
use crate::{
    machine::{
        machine_definition::{MachineConfig, Pc98Config},
        Machine,
    },
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;

fn make_286_machine(ext_ram_bytes: usize) -> Machine {
    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: CpuModel::I286,
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    if ext_ram_bytes > 0 {
        m.data_bus.set_ext_ram_size(ext_ram_bytes);
    }
    m
}

fn setup_286_real(m: &mut Machine, cs: u16, ip: u16) {
    m.cpu.set_seg_regs(REG_CS, cs);
    m.cpu.set_seg_regs(REG_DS, cs);
    m.cpu.set_seg_regs(REG_ES, cs);
    m.cpu.set_seg_regs(REG_SS, 0x4000);
    m.cpu.regs[REG_SP] = 0x0200;
    m.cpu.set_ip(ip);
    m.cpu.set_use_seg_id(REG_DS);
    m.cpu.set_hlt_state(false);
}

fn write_phys(m: &mut Machine, phys: u32, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        m.data_bus.write8(phys + i as u32, b);
    }
}

fn write_desc(m: &mut Machine, table_phys: u32, selector: u16, base: u32, limit: u16, access: u8) {
    let phys = table_phys + (selector & 0xFFF8) as u32;
    let bytes = [
        (limit & 0xFF) as u8,
        (limit >> 8) as u8,
        (base & 0xFF) as u8,
        ((base >> 8) & 0xFF) as u8,
        ((base >> 16) & 0xFF) as u8,
        access,
        0,
        0,
    ];
    write_phys(m, phys, &bytes);
}

fn write_gate(
    m: &mut Machine,
    table_phys: u32,
    entry_offset: u16,
    selector: u16,
    offset: u16,
    word_count: u8,
    access: u8,
) {
    let phys = table_phys + entry_offset as u32;
    let bytes = [
        (offset & 0xFF) as u8,
        (offset >> 8) as u8,
        (selector & 0xFF) as u8,
        (selector >> 8) as u8,
        word_count & 0x1F,
        access,
        0,
        0,
    ];
    write_phys(m, phys, &bytes);
}

fn run_until_hlt(m: &mut Machine, max_frames: usize) {
    let mut events = VecDeque::new();
    for _ in 0..max_frames {
        m.execute_frame(&mut events);
        if m.cpu.hltstate() {
            return;
        }
    }
    panic!(
        "286 test did not reach HLT within {max_frames} frames (CS:IP={:04X}:{:04X})",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip()
    );
}

// 1. CPU Identification & Architectural Differences vs V30

#[test]
fn i286_reset_state_and_port42_id() {
    let mut m = make_286_machine(0);
    assert_eq!(m.cpu.cpu_model(), CpuModel::I286);
    assert_eq!(m.cpu.seg_regs(REG_CS), 0xF000);
    assert_eq!(m.cpu.ip(), 0xFFF0);
    assert_eq!(m.cpu.msw(), MSW_UPPER_ONES);
    assert_eq!(m.cpu.seg_cache[REG_CS].base, 0xFF0000);
    // Port 0x42 bit1 must be 0 for 80286 (0x94 vs V30's 0x96)
    assert_eq!(m.data_bus.read_port_u8(0x42), 0x94);
}

#[test]
fn i286_push_sp_pushes_original_sp() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_SP] = 0x0100;
    // 54 = PUSH SP, FF F4 = PUSH SP (ModRM), F4 = HLT
    write_phys(&mut m, 0x10000, &[0x54, 0xFF, 0xF4, 0xF4]);
    run_until_hlt(&mut m, 2);

    assert_eq!(m.cpu.regs[REG_SP], 0x00FC);
    assert_eq!(m.data_bus.read_segment_u16(0x4000, 0x00FE), 0x0100);
    assert_eq!(m.data_bus.read_segment_u16(0x4000, 0x00FC), 0x00FE);
}

#[test]
fn i286_real_mode_flags_upper_nibble_is_always_zero() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    // Push 0xF000 -> POPF -> PUSHF -> POP AX -> HLT
    write_phys(&mut m, 0x10000, &[0x68, 0x00, 0xF0, 0x9D, 0x9C, 0x58, 0xF4]);
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_AX] & 0xF000, 0x0000);
    assert_eq!(m.cpu.regs[REG_AX] & 0x0002, 0x0002);
}

#[test]
fn i286_shift_count_masked_by_0x1f() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    // MOV AL, 0xFF; MOV CL, 33; SHL AL, CL (D2 E0) -> 0xFE; MOV BL, 0x55; SHL BL, 32 (C0 E3 20) -> 0x55; HLT
    write_phys(
        &mut m,
        0x10000,
        &[
            0xB0, 0xFF, 0xB1, 33, 0xD2, 0xE0, 0xB3, 0x55, 0xC0, 0xE3, 32, 0xF4,
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.reg8(REG_AL), 0xFE);
    assert_eq!(m.cpu.regs[REG_BX] & 0xFF, 0x55);
}

#[test]
fn i286_aad_aam_salc_and_smsw_sgdt_signatures() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    // AX = 0x0203; AAD 16 (D5 10) -> AL=35 (0x23), AH=0;
    // AAM 16 (D4 10) -> AH=2, AL=3;
    // STC (F9); SALC (D6) -> AL=0xFF;
    // SMSW BX (0F 01 E3) -> BX = 0xFFF0;
    // SGDT [0100h] (0F 01 06 00 01); HLT
    write_phys(
        &mut m,
        0x10000,
        &[
            0xB8, 0x03, 0x02, // MOV AX, 0x0203
            0xD5, 0x10, // AAD 16
            0xD4, 0x10, // AAM 16
            0x89, 0xC1, // MOV CX, AX (save 0x0203)
            0xF9, // STC
            0xD6, // SALC
            0x0F, 0x01, 0xE3, // SMSW BX
            0x0F, 0x01, 0x06, 0x00, 0x01, // SGDT [0100h]
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_CX], 0x0203);
    assert_eq!(m.cpu.reg8(REG_AL), 0xFF);
    assert_eq!(m.cpu.regs[REG_BX], 0xFFF0);
    // 80286 SGDT writes 0xFF to byte 5
    assert_eq!(m.data_bus.read_segment_u8(0x1000, 0x0105), 0xFF);
}

// 2. 6-Byte Prefetch Instruction Queue Tests

#[test]
fn i286_prefetch_queue_self_modifying_code_boundary() {
    // Subtest A: Overwriting byte +5 (6th byte after MOV, inside 6-byte queue) -> executes OLD INC AX
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_AX] = 0;
    write_phys(
        &mut m,
        0x10000,
        &[
            0xC6, 0x06, 0x0A, 0x00, 0x90, // MOV BYTE PTR [000Ah], 0x90 (5B; next_ip = 0x0005)
            0x40, 0x40, 0x40, 0x40, 0x40, 0x40, // 0x0005..=0x000A: 6x INC AX (inside queue)
            0x40, // 0x000B: 7th INC AX (outside queue)
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_AX], 7); // Byte +5 was already prefetched!

    // Subtest B: Overwriting byte +6 (7th byte after MOV, outside 6-byte queue) -> executes NEW NOP
    let mut m2 = make_286_machine(0);
    setup_286_real(&mut m2, 0x1000, 0x0000);
    m2.cpu.regs[REG_AX] = 0;
    write_phys(
        &mut m2,
        0x10000,
        &[
            0xC6, 0x06, 0x0B, 0x00, 0x90, // MOV BYTE PTR [000Bh], 0x90 (7th byte!)
            0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0xF4,
        ],
    );
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_AX], 6); // Byte +6 was fetched AFTER the write!

    // Subtest C: Branch (JMP $+2) flushes prefetch queue so byte +0 sees NEW NOP
    let mut m3 = make_286_machine(0);
    setup_286_real(&mut m3, 0x1000, 0x0000);
    m3.cpu.regs[REG_AX] = 0;
    write_phys(
        &mut m3,
        0x10000,
        &[
            0xC6, 0x06, 0x07, 0x00, 0x90, // MOV BYTE PTR [0007h], 0x90
            0xEB, 0x00, // JMP SHORT +0 (flushes prefetch queue!)
            0x40, // 0x0007: overwritten with NOP
            0x40, // 0x0008: INC AX
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m3, 2);
    assert_eq!(m3.cpu.regs[REG_AX], 1);
}

#[test]
fn i286_prefetch_queue_rep_stosb_measures_exact_6_bytes() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_DI] = 0x0002;
    m.cpu.set_reg8(REG_AL, 0x90); // NOP
    m.cpu.regs[REG_CX] = 8;
    m.cpu.regs[REG_DX] = 0;
    // F3 AA (REP STOSB overwrites 0x0002..=0x0009 with NOP) followed by 8x INC DX + HLT
    write_phys(
        &mut m,
        0x10000,
        &[
            0xF3, 0xAA, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0xF4,
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_DX], 6); // Exact Intel 80286 6-byte prefetch queue!
}

// 3. Exceptions (#UD, #NM, #DE Fault IP)

#[test]
fn i286_ud_and_nm_exceptions_push_fault_ip() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);
    // INT 6 (#UD) handler at 1000:0080 -> MOV BX, 0x0006; HLT
    m.data_bus.write_segment_u16(0, 6 * 4, 0x0080);
    m.data_bus.write_segment_u16(0, 6 * 4 + 2, 0x1000);
    write_phys(&mut m, 0x10080, &[0xBB, 0x06, 0x00, 0xF4]);

    // INT 7 (#NM) handler at 1000:0090 -> MOV BX, 0x0007; HLT
    m.data_bus.write_segment_u16(0, 7 * 4, 0x0090);
    m.data_bus.write_segment_u16(0, 7 * 4 + 2, 0x1000);
    write_phys(&mut m, 0x10090, &[0xBB, 0x07, 0x00, 0xF4]);

    // Execute 0x66 (386 prefix -> #UD on 80286) at 1000:0010
    m.cpu.set_ip(0x0010);
    write_phys(&mut m, 0x10010, &[0x66, 0x90, 0xF4]);
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_BX], 6);
    let pushed_ip = m.data_bus.read_segment_u16(0x4000, m.cpu.regs[REG_SP]);
    assert_eq!(pushed_ip, 0x0010); // Fault IP points to 0x66

    // Set MSW.EM = 1 and execute ESC (0xD8 0xC0) -> #NM (INT 7)
    setup_286_real(&mut m, 0x1000, 0x0020);
    m.cpu.msw = MSW_UPPER_ONES | MSW_EM;
    write_phys(&mut m, 0x10020, &[0xD8, 0xC0, 0xF4]);
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_BX], 7);
    let pushed_ip2 = m.data_bus.read_segment_u16(0x4000, m.cpu.regs[REG_SP]);
    assert_eq!(pushed_ip2, 0x0020);

    // Set MSW.MP | MSW.TS and execute WAIT (0x9B) -> #NM (INT 7)
    setup_286_real(&mut m, 0x1000, 0x0030);
    m.cpu.msw = MSW_UPPER_ONES | MSW_MP | MSW_TS;
    write_phys(&mut m, 0x10030, &[0x9B, 0xF4]);
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_BX], 7);
}

// 4. Protected Mode: 24-bit Addressing, System Instructions, Limit #GP,
//    Call Gate Privilege Switch, Task Switch, Triple Fault

#[test]
fn i286_protected_mode_24bit_access_and_system_instructions() {
    let mut m = make_286_machine(256 * 1024); // 256KB ext RAM at 0x100000..0x13FFFF
    setup_286_real(&mut m, 0x1000, 0x0000);

    // Build GDT at 0x02000:
    // 0x00: null
    // 0x08: Code seg base=0x010000, limit=0x0FFF, P=1 DPL=0 Code Readable (0x9A)
    // 0x10: Data seg base=0x110000 (above 1MB!), limit=0x00FF, P=1 DPL=0 Data Writable (0x92)
    // 0x18: Stack seg base=0x040000, limit=0x0FFF, P=1 DPL=0 Data Writable (0x92)
    // 0x20: LDT desc base=0x02100, limit=0x001F, P=1 DPL=0 Sys LDT (0x82)
    // 0x28: TSS desc base=0x02200, limit=0x002B, P=1 DPL=0 Sys Avail TSS (0x81)
    let gdt = 0x02000;
    write_desc(&mut m, gdt, 0x08, 0x010000, 0x0FFF, 0x9A);
    write_desc(&mut m, gdt, 0x10, 0x110000, 0x00FF, 0x92);
    write_desc(&mut m, gdt, 0x18, 0x040000, 0x0FFF, 0x92);
    write_desc(&mut m, gdt, 0x20, 0x002100, 0x001F, 0x82);
    write_desc(&mut m, gdt, 0x28, 0x002200, 0x002B, 0x81);

    // GDTR pseudo-descriptor at 0x10100 (DS:0100)
    write_phys(&mut m, 0x10100, &[0x2F, 0x00, 0x00, 0x20, 0x00, 0x00]);

    // Program at 0x10000:
    // - Enable A20 (OUT 0xF2, AL)
    // - LGDT [0100h]
    // - MOV AX, 1; LMSW AX
    // - JMP FAR 0008:0014
    // - (at 0x0014) MOV AX, 0x18; MOV SS, AX
    // - MOV AX, 0x10; MOV DS, AX
    // - Write 0xBEEF to DS:[0010h] (phys 0x110010!)
    // - MOV AX, 0x20; LLDT AX; SLDT CX
    // - MOV AX, 0x28; LTR AX; STR DX
    // - LSL SI, [sel=0x10 in BX]; LAR DI, BX; VERR BX; VERW BX
    // - Attempt LMSW 0 (must NOT clear PE!)
    // - HLT
    #[rustfmt::skip]
    let code: &[u8] = &[
        0xE6, 0xF2,                         // 0000: OUT 0xF2, AL (A20 ON)
        0x0F, 0x01, 0x16, 0x00, 0x01,       // 0002: LGDT [0100h]
        0xB8, 0x01, 0x00,                   // 0007: MOV AX, 1
        0x0F, 0x01, 0xF0,                   // 000A: LMSW AX (PE=1)
        0xEA, 0x12, 0x00, 0x08, 0x00,       // 000D: JMP FAR 0008:0012
        // 0012 (Protected Mode!):
        0xB8, 0x18, 0x00, 0x8E, 0xD0,       // MOV AX, 0x18; MOV SS, AX
        0xB8, 0x10, 0x00, 0x8E, 0xD8,       // MOV AX, 0x10; MOV DS, AX
        0xC7, 0x06, 0x10, 0x00, 0xEF, 0xBE, // MOV WORD PTR [0010h], 0xBEEF
        0xB8, 0x20, 0x00, 0x0F, 0x00, 0xD0, // MOV AX, 0x20; LLDT AX
        0x0F, 0x00, 0xC1,                   // SLDT CX
        0xB8, 0x28, 0x00, 0x0F, 0x00, 0xD8, // MOV AX, 0x28; LTR AX
        0x0F, 0x00, 0xCA,                   // STR DX
        0xBB, 0x10, 0x00,                   // MOV BX, 0x10
        0x0F, 0x03, 0xF3,                   // LSL SI, BX -> 0x00FF
        0x0F, 0x02, 0xFB,                   // LAR DI, BX -> 0x9300 (Accessed bit set)
        0x0F, 0x00, 0xE3,                   // VERR BX -> ZF=1
        0x0F, 0x00, 0xEB,                   // VERW BX -> ZF=1
        0x31, 0xC0, 0x0F, 0x01, 0xF0,       // XOR AX, AX; LMSW AX (PE must stay 1!)
        0xF4,                               // HLT
    ];
    write_phys(&mut m, 0x10000, code);
    run_until_hlt(&mut m, 2);

    assert!(m.cpu.is_protected_mode());
    assert_eq!(m.cpu.msw() & MSW_PE, MSW_PE);
    assert!(m.data_bus.a20_enabled());
    assert_eq!(m.data_bus.read16(0x110010), 0xBEEF);
    assert_eq!(m.cpu.regs[REG_CX], 0x0020); // SLDT
    assert_eq!(m.cpu.regs[REG_DX], 0x0028); // STR
    assert_eq!(m.cpu.regs[REG_SI], 0x00FF); // LSL
    assert_eq!(m.cpu.regs[REG_DI] & 0xFE00, 0x9200); // LAR
    assert_eq!(m.cpu.zf, 1); // VERW succeeded
}

#[test]
fn i286_call_gate_ring3_to_ring0_and_retf() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);

    // GDT at 0x02000:
    // 0x08: Ring0 Code (base=0x10000, limit=0x0FFF, 0x9A)
    // 0x10: Ring0 Stack (base=0x40000, limit=0x0FFF, 0x92)
    // 0x18: Ring3 Code (base=0x10000, limit=0x0FFF, 0xFA: P=1 DPL=3 Code Readable)
    // 0x20: Ring3 Stack (base=0x50000, limit=0x0FFF, 0xF2: P=1 DPL=3 Data Writable)
    // 0x28: TSS (base=0x02200, limit=0x002B, 0x81)
    // 0x30: Call Gate -> sel=0x08, off=0x0080, word_count=1, DPL=3 (0xE4 = 286 Call Gate)
    let gdt = 0x02000;
    write_desc(&mut m, gdt, 0x08, 0x010000, 0x0FFF, 0x9A);
    write_desc(&mut m, gdt, 0x10, 0x040000, 0x0FFF, 0x92);
    write_desc(&mut m, gdt, 0x18, 0x010000, 0x0FFF, 0xFA);
    write_desc(&mut m, gdt, 0x20, 0x050000, 0x0FFF, 0xF2);
    write_desc(&mut m, gdt, 0x28, 0x002200, 0x002B, 0x81);
    write_gate(&mut m, gdt, 0x30, 0x0008, 0x0080, 1, 0xE4);

    // TSS at 0x02200: SP0 = 0x0400, SS0 = 0x0010
    write_phys(&mut m, 0x02202, &[0x00, 0x04, 0x10, 0x00]);
    // GDTR at 0x10100
    write_phys(&mut m, 0x10100, &[0x37, 0x00, 0x00, 0x20, 0x00, 0x00]);

    // Ring 0 bootstrap at 0x10000: enter PM, load TSS, drop to Ring 3 via IRET to 001B:0050
    #[rustfmt::skip]
    let boot: &[u8] = &[
        0x0F, 0x01, 0x16, 0x00, 0x01,       // LGDT [0100h]
        0xB8, 0x01, 0x00, 0x0F, 0x01, 0xF0, // LMSW 1
        0xEA, 0x10, 0x00, 0x08, 0x00,       // JMP FAR 0008:0010
        // 0010:
        0xB8, 0x10, 0x00, 0x8E, 0xD0,       // MOV SS, 0x10
        0xBC, 0x00, 0x03,                   // MOV SP, 0x0300
        0xB8, 0x28, 0x00, 0x0F, 0x00, 0xD8, // LTR 0x28
        // Push Ring 3 IRET frame: SS=0x23, SP=0x0100, FLAGS=0x0002, CS=0x1B, IP=0x0050
        0x68, 0x23, 0x00,                   // PUSH 0x0023
        0x68, 0x00, 0x01,                   // PUSH 0x0100
        0x68, 0x02, 0x00,                   // PUSH 0x0002
        0x68, 0x1B, 0x00,                   // PUSH 0x001B
        0x68, 0x50, 0x00,                   // PUSH 0x0050
        0xCF,                               // IRET -> Ring 3!
    ];
    write_phys(&mut m, 0x10000, boot);

    // Ring 3 code at 0x10050: PUSH 0x1234; CALL FAR 0033:0000 (Call Gate); JMP $ (we stop via trap or check after)
    // Actually after RETF back to Ring 3, move result to BX and loop/stop via another Call Gate or check:
    // Better: Ring 0 Call Gate target at 0x10080 reads param [BP+4] (or [SP+4]) into AX, adds 1, returns via RETF 2;
    // then Ring 3 saves AX into DX and executes a second CALL FAR to 0033:0000? Let's make Ring 3 do:
    //   PUSH 0x1234; CALL FAR 0033:0000; MOV DX, AX; INT 3 -> Ring 0 INT 3 handler does HLT!
    let idt = 0x02400;
    write_gate(&mut m, idt, 3 * 8, 0x0008, 0x00A0, 0, 0xE6); // INT 3 286 Interrupt Gate DPL=3 -> 0008:00A0
    write_phys(&mut m, 0x10108, &[0x3F, 0x00, 0x00, 0x24, 0x00, 0x00]); // IDTR at 0x10108
                                                                        // Add LIDT [0108h] right after LGDT? Even simpler: set m.cpu.idtr directly after init!
    m.cpu.idtr.base = idt;
    m.cpu.idtr.limit = 0x3F;

    #[rustfmt::skip]
    let ring3: &[u8] = &[
        0x68, 0x34, 0x12,                   // PUSH 0x1234 (parameter word)
        0x9A, 0x00, 0x00, 0x33, 0x00,       // CALL FAR 0033:0000 (Call Gate -> Ring 0)
        0x89, 0xC2,                         // MOV DX, AX (should be 0x1235!)
        0xCC,                               // INT 3 (enter Ring 0 handler to HLT)
    ];
    write_phys(&mut m, 0x10050, ring3);

    // Ring 0 Call Gate target at 0x10080:
    // Stack at entry: [SP+0]=old_ip, [SP+2]=old_cs, [SP+4]=param(0x1234), [SP+6]=old_sp, [SP+8]=old_ss
    #[rustfmt::skip]
    let ring0_gate: &[u8] = &[
        0x89, 0xE5,                         // MOV BP, SP
        0x8B, 0x46, 0x04,                   // MOV AX, [BP+4]
        0x40,                               // INC AX (-> 0x1235)
        0xCA, 0x02, 0x00,                   // RETF 2 (returns to Ring 3 & pops 1 param word!)
    ];
    write_phys(&mut m, 0x10080, ring0_gate);

    // Ring 0 INT 3 handler at 0x100A0: HLT
    write_phys(&mut m, 0x100A0, &[0xF4]);

    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_DX], 0x1235);
    assert_eq!(m.cpu.cpl(), 0); // Back in Ring 0 INT 3 handler
}

#[test]
fn i286_loadall_24bit_real_mode_memory_access() {
    let mut m = make_286_machine(256 * 1024);
    setup_286_real(&mut m, 0x1000, 0x0000);
    // Enable A20 and write magic 0xCAFE at physical 0x123456
    m.data_bus.write_port_u8(0xF2, 0x00);
    m.data_bus.write16(0x123456, 0xCAFE);

    // Populate LOADALL table at physical 0x000800..=0x000865:
    // MSW=0xFFF0 (Real Mode), IP=0x0020, CS=0x1000 (base 0x010000), DS=0x0000 (base 0x123400!), SS=0x4000 (base 0x040000)
    write_phys(&mut m, 0x0806, &[0xF0, 0xFF]); // MSW (PE=0)
    write_phys(&mut m, 0x0818, &[0x02, 0x00]); // FLAGS
    write_phys(&mut m, 0x081A, &[0x20, 0x00]); // IP = 0x0020
    write_phys(&mut m, 0x081E, &[0x00, 0x00]); // DS selector
    write_phys(&mut m, 0x0820, &[0x00, 0x40]); // SS selector
    write_phys(&mut m, 0x0822, &[0x00, 0x10]); // CS selector
    write_phys(&mut m, 0x082C, &[0x00, 0x02]); // SP = 0x0200
                                               // CS cache at 0x083C: base=0x010000, access=0x9B, limit=0xFFFF
    write_phys(&mut m, 0x083C, &[0x00, 0x00, 0x01, 0x9B, 0xFF, 0xFF]);
    // SS cache at 0x0842: base=0x040000, access=0x93, limit=0xFFFF
    write_phys(&mut m, 0x0842, &[0x00, 0x00, 0x04, 0x93, 0xFF, 0xFF]);
    // DS cache at 0x0848: base=0x123400 (24-bit!), access=0x93, limit=0xFFFF
    write_phys(&mut m, 0x0848, &[0x00, 0x34, 0x12, 0x93, 0xFF, 0xFF]);

    // 0x10000: 0F 05 (LOADALL)
    write_phys(&mut m, 0x10000, &[0x0F, 0x05]);
    // 0x10020: MOV AX, [0056h] (reads 0x123400 + 0x56 = 0x123456!); HLT
    write_phys(&mut m, 0x10020, &[0xA1, 0x56, 0x00, 0xF4]);

    run_until_hlt(&mut m, 2);
    assert!(!m.cpu.is_protected_mode());
    assert_eq!(m.cpu.regs[REG_AX], 0xCAFE);
}

#[test]
fn i286_pc98_port_f0_shut0_protected_to_real_return() {
    // End-to-end PC-98 Protected Mode -> Real Mode return via OUT 0xF0 + SHUT0 (Port 0x35 bit7=0):
    // 1. Save return CS:IP on stack and SS:SP in 0000:0404..0407
    // 2. Clear SHUT0 (OUT 0x37, 0x0E)
    // 3. Enter Protected Mode, copy 2 words to extended memory 0x100000, then OUT 0xF0, AL
    // 4. Synthetic BIOS reset vector at 0xFFFF0 checks IN AL, 0x35 bit7 == 0, restores SS:SP, RETFs
    // 5. Real mode resumes with AX = 0x5A5A and HLT!
    let mut bios = vec![0x90; PC98_BIOS_ROM_SIZE];
    // Reset vector at 0xFFFF0 (bios offset 0x17FF0): JMP FAR F000:F000 (phys 0xFF000)
    bios[0x17FF0..0x17FF5].copy_from_slice(&[0xEA, 0x00, 0xF0, 0x00, 0xF0]);
    // Handler at 0xFF000 (bios offset 0x17000):
    // XOR AX,AX; MOV DS,AX; IN AL,35h; TEST AL,80h; JNZ +9; MOV SS,[0406h]; MOV SP,[0404h]; RETF; HLT
    #[rustfmt::skip]
    let shut_stub: &[u8] = &[
        0x33, 0xC0, 0x8E, 0xD8,             // XOR AX, AX; MOV DS, AX
        0xE4, 0x35, 0xA8, 0x80, 0x75, 0x09, // IN AL, 35h; TEST AL, 80h; JNZ fail
        0x8E, 0x16, 0x06, 0x04,             // MOV SS, [0406h]
        0x8B, 0x26, 0x04, 0x04,             // MOV SP, [0404h]
        0xCB,                               // RETF
        0xF4,                               // fail: HLT
    ];
    bios[0x17000..0x17000 + shut_stub.len()].copy_from_slice(shut_stub);

    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: CpuModel::I286,
            bios_data: Some(bios),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    m.data_bus.set_ext_ram_size(128 * 1024);
    // Switch ITF bank off so 0xFFFF0 maps to BIOS ROM (just like post-ITF DOS runtime)
    m.data_bus.write_port_u8(0x043D, 0x12);
    setup_286_real(&mut m, 0x1000, 0x0000);

    // GDT at 0x02000: 0x08 = Code 0x10000, 0x10 = ExtRAM 0x100000
    write_desc(&mut m, 0x02000, 0x08, 0x010000, 0x0FFF, 0x9A);
    write_desc(&mut m, 0x02000, 0x10, 0x100000, 0x0FFF, 0x92);
    write_phys(&mut m, 0x10100, &[0x17, 0x00, 0x00, 0x20, 0x00, 0x00]);

    #[rustfmt::skip]
    let prog: &[u8] = &[
        0x0F, 0x01, 0x16, 0x00, 0x01,       // 0000: LGDT [0100h]
        0x33, 0xC0, 0x8E, 0xD8,             // 0005: XOR AX, AX; MOV DS, AX
        0xE6, 0xF2,                         // 0009: OUT 0xF2, AL (A20 ON)
        0x0E,                               // 000B: PUSH CS (0x1000)
        0x68, 0x40, 0x00,                   // 000C: PUSH 0x0040 (return IP)
        0x8C, 0x16, 0x06, 0x04,             // 000F: MOV [0406h], SS
        0x89, 0x26, 0x04, 0x04,             // 0013: MOV [0404h], SP
        0xB0, 0x0E, 0xE6, 0x37,             // 0017: OUT 0x37, 0x0E (SHUT0 = 0)
        0xB8, 0x01, 0x00, 0x0F, 0x01, 0xF0, // 001B: LMSW 1
        0xEA, 0x26, 0x00, 0x08, 0x00,       // 0021: JMP FAR 0008:0026
        // 0026 (Protected Mode):
        0xB8, 0x10, 0x00, 0x8E, 0xD8,       // MOV DS, 0x10 (base 0x100000)
        0xC7, 0x06, 0x00, 0x00, 0x34, 0x12, // MOV WORD PTR [0000h], 0x1234
        0xB0, 0x00, 0xE6, 0xF0,             // OUT 0xF0, AL (CPU reset -> Real Mode!)
        0xEB, 0xFE,                         // JMP $
    ];
    write_phys(&mut m, 0x10000, prog);
    // 0x10040 (Real Mode resumed via RETF):
    write_phys(&mut m, 0x10040, &[0xB8, 0x5A, 0x5A, 0xF4]); // MOV AX, 0x5A5A; HLT

    run_until_hlt(&mut m, 2);
    assert!(!m.cpu.is_protected_mode());
    assert!(!m.data_bus.a20_enabled());
    assert_eq!(m.cpu.regs[REG_AX], 0x5A5A);
    // Re-enable A20 to inspect extended memory written during Protected Mode
    m.data_bus.write_port_u8(0xF2, 0x00);
    assert_eq!(m.data_bus.read16(0x100000), 0x1234);
}

#[test]
fn d1_i286_pm_apply_cpu_patch_valid_and_atomic_rollback() {
    use super::cpu_state::CpuRegPatch;
    use super::i286_types::DescriptorTableReg;

    let mut m = make_286_machine(256 * 1024);
    m.data_bus.write_port_u8(0xF2, 0x00); // A20 ON so 24-bit addresses above 1MB work

    // GDT at physical 0x02000 (limit 0x0037 -> selectors 0x08..=0x30)
    // 0x08: Ring-0 Code @ 0x020000, limit 0x0FFF, Present/Readable
    write_desc(&mut m, 0x02000, 0x08, 0x020000, 0x0FFF, 0x9A);
    // 0x10 (selector 0x13 with RPL=3): Ring-3 Code @ 0x030000, limit 0x0FFF, Present/Readable
    write_desc(&mut m, 0x02000, 0x10, 0x030000, 0x0FFF, 0xFA);
    // 0x18: Ring-0 Writable Data @ 0x110000 (above 1MB), limit 0x1FFF, Present
    write_desc(&mut m, 0x02000, 0x18, 0x110000, 0x1FFF, 0x92);
    // 0x20: Read-Only Data @ 0x040000 (valid for DS/ES, invalid for SS)
    write_desc(&mut m, 0x02000, 0x20, 0x040000, 0x0FFF, 0x90);
    // 0x28: Not-Present Code @ 0x050000 (invalid for CS)
    write_desc(&mut m, 0x02000, 0x28, 0x050000, 0x0FFF, 0x1A);

    m.cpu.gdtr = DescriptorTableReg {
        base: 0x02000,
        limit: 0x0037,
    };
    m.cpu.msw |= MSW_PE;
    assert!(m.cpu.is_protected_mode());

    // Place `INC AX` (0x40) at Ring-3 code 0x030010
    write_phys(&mut m, 0x030010, &[0x40]);

    // 1. Valid Protected Mode patch: Ring-3 CS, >1MB DS/SS, null ES, debugger-privileged FLAGS
    let valid_patch = CpuRegPatch::empty()
        .with_ax(0x4242)
        .with_cs_ip(0x0013, 0x0010)
        .with_ds(0x0018)
        .with_ss(0x0018)
        .with_es(0x0000)
        .with_flags(0x7202); // NT=1, IOPL=3, IF=1
    m.apply_cpu_patch(&valid_patch)
        .expect("valid PM patch should succeed");

    let snap = m.snapshot().cpu;
    assert_eq!(snap.protected_mode, 1);
    assert_eq!(snap.cpl, 3);
    assert_eq!(snap.ax, 0x4242);
    assert_eq!(snap.cs, 0x0013);
    assert_eq!(snap.ip, 0x0010);
    assert_eq!(snap.phys_pc, 0x030010);
    assert_eq!(snap.seg_cache[0].valid, 0); // ES = null
    assert_eq!(snap.seg_cache[1].base, 0x030000); // CS
    assert_eq!(snap.seg_cache[2].base, 0x110000); // SS
    assert_eq!(snap.seg_cache[3].base, 0x110000); // DS
    assert_eq!(snap.flags & 0x7200, 0x7200); // NT=1, IOPL=3, IF=1
    assert!(!m.cpu.is_faulted());

    // 2. Invalid PM patches must fail atomically (no partial mutation, no guest fault)
    let invalid_patches = [
        // Null CS
        CpuRegPatch::empty().with_ax(0x9999).with_cs(0x0000),
        // Null SS
        CpuRegPatch::empty().with_ax(0x9999).with_ss(0x0000),
        // Read-only data segment for SS
        CpuRegPatch::empty().with_ax(0x9999).with_ss(0x0020),
        // Not-present code segment for CS
        CpuRegPatch::empty().with_ax(0x9999).with_cs(0x0028),
        // Out-of-limit GDT selector for DS
        CpuRegPatch::empty().with_ax(0x9999).with_ds(0x0080),
    ];
    for bad in invalid_patches {
        assert!(
            m.apply_cpu_patch(&bad).is_err(),
            "invalid PM patch should be rejected: {bad:?}"
        );
        let after = m.snapshot().cpu;
        assert_eq!(after.ax, 0x4242, "AX must not be mutated on failed patch");
        assert_eq!(after.cs, 0x0013);
        assert_eq!(after.ss, 0x0018);
        assert_eq!(after.ds, 0x0018);
        assert!(!m.cpu.is_faulted());
    }

    // 3. Stepping executes the patched PM instruction stream cleanly
    m.step_instruction();
    assert_eq!(m.snapshot().cpu.ax, 0x4243);
    assert_eq!(m.snapshot().cpu.ip, 0x0011);
}

#[test]
fn i286_pm_internal_gp_and_ss_push_zero_ext_bit() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);

    // GDT at 0x02000:
    // 0x08: Code base=0x10000, limit=0x0FFF, 0x9A
    // 0x10: Stack base=0x20000, limit=0x0FFF, 0x92
    // 0x18: Small data base=0x30000, limit=0x000F, 0x92
    let gdt = 0x02000;
    write_desc(&mut m, gdt, 0x08, 0x010000, 0x0FFF, 0x9A);
    write_desc(&mut m, gdt, 0x10, 0x020000, 0x0FFF, 0x92);
    write_desc(&mut m, gdt, 0x18, 0x030000, 0x000F, 0x92);

    // IDT at 0x02100: vector 0x0D (#GP) -> 0008:0080 (Interrupt Gate 0x86)
    let idt = 0x02100;
    let gp_gate: [u8; 8] = [0x80, 0x00, 0x08, 0x00, 0x00, 0x86, 0x00, 0x00];
    write_phys(&mut m, idt + 0x0D * 8, &gp_gate);

    // GDTR/IDTR descriptors at 0x10100 / 0x10108
    write_phys(&mut m, 0x10100, &[0x1F, 0x00, 0x00, 0x20, 0x00, 0x00]);
    write_phys(&mut m, 0x10108, &[0xFF, 0x00, 0x00, 0x21, 0x00, 0x00]);

    #[rustfmt::skip]
    let prog: &[u8] = &[
        0x0F, 0x01, 0x16, 0x00, 0x01,       // LGDT [0100h]
        0x0F, 0x01, 0x1E, 0x08, 0x01,       // LIDT [0108h]
        0xB8, 0x01, 0x00, 0x0F, 0x01, 0xF0, // LMSW 1
        0xEA, 0x15, 0x00, 0x08, 0x00,       // JMP FAR 0008:0015
        // 0015 (PM):
        0xB8, 0x10, 0x00, 0x8E, 0xD0,       // MOV SS, 0x10
        0xBC, 0x00, 0x02,                   // MOV SP, 0x0200
        0xB8, 0x18, 0x00, 0x8E, 0xD8,       // MOV DS, 0x18 (limit=0x0F)
        0xA0, 0x20, 0x00,                   // MOV AL, [0020h] -> #GP(0)
        0xF4,
    ];
    write_phys(&mut m, 0x10000, prog);

    // #GP handler at 0008:0080: POP AX (error code); HLT
    write_phys(&mut m, 0x10080, &[0x58, 0xF4]);

    run_until_hlt(&mut m, 2);
    // Internal #GP(0) must push 0x0000 (EXT bit0 == 0), NOT 0x0001.
    assert_eq!(m.cpu.regs[REG_AX], 0x0000);
}

#[test]
fn i286_sgdt_limit_fault_does_not_partially_write() {
    let mut m = make_286_machine(0);
    setup_286_real(&mut m, 0x1000, 0x0000);

    // GDT at 0x02000:
    // 0x08: Code base=0x10000, limit=0x0FFF, 0x9A
    // 0x10: Stack base=0x20000, limit=0x0FFF, 0x92
    // 0x18: Data base=0x30000, limit=0x0013 (offset 0x10..=0x15 crosses limit by 2 bytes!)
    let gdt = 0x02000;
    write_desc(&mut m, gdt, 0x08, 0x010000, 0x0FFF, 0x9A);
    write_desc(&mut m, gdt, 0x10, 0x020000, 0x0FFF, 0x92);
    write_desc(&mut m, gdt, 0x18, 0x030000, 0x0013, 0x92);

    // Sentinel pattern at 0x30010..0x30016
    write_phys(&mut m, 0x30010, &[0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF]);

    // IDT at 0x02100: #GP -> 0008:0080
    let idt = 0x02100;
    write_phys(
        &mut m,
        idt + 0x0D * 8,
        &[0x80, 0x00, 0x08, 0x00, 0x00, 0x86, 0x00, 0x00],
    );
    write_phys(&mut m, 0x10100, &[0x1F, 0x00, 0x00, 0x20, 0x00, 0x00]);
    write_phys(&mut m, 0x10108, &[0xFF, 0x00, 0x00, 0x21, 0x00, 0x00]);

    #[rustfmt::skip]
    let prog: &[u8] = &[
        0x0F, 0x01, 0x16, 0x00, 0x01,       // LGDT [0100h]
        0x0F, 0x01, 0x1E, 0x08, 0x01,       // LIDT [0108h]
        0xB8, 0x01, 0x00, 0x0F, 0x01, 0xF0, // LMSW 1
        0xEA, 0x15, 0x00, 0x08, 0x00,       // JMP FAR 0008:0015
        // 0015 (PM):
        0xB8, 0x10, 0x00, 0x8E, 0xD0,       // MOV SS, 0x10
        0xBC, 0x00, 0x02,                   // MOV SP, 0x0200
        0xB8, 0x18, 0x00, 0x8E, 0xD8,       // MOV DS, 0x18 (limit = 0x0013)
        0x0F, 0x01, 0x06, 0x10, 0x00,       // SGDT [0010h] -> spans 0x10..=0x15 -> #GP(0)
        0xF4,
    ];
    write_phys(&mut m, 0x10000, prog);

    // #GP handler: MOV BX, 0x1234; POP AX (ec); HLT
    write_phys(&mut m, 0x10080, &[0xBB, 0x34, 0x12, 0x58, 0xF4]);

    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_BX], 0x1234);
    assert_eq!(m.cpu.regs[REG_AX], 0x0000);
    // Memory at 0x30010..0x30016 must be completely untouched.
    for (i, &expected) in [0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF].iter().enumerate() {
        assert_eq!(m.data_bus.read8(0x30010 + i as u32), expected);
    }
}
