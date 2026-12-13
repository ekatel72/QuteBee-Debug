// SPDX-License-Identifier: GPL-2.0-or-later

use super::{
    cpu_state::{
        Cpu, TimingType, CYCLES_V30, REG_AH, REG_AL, REG_AX, REG_BX, REG_CL, REG_CS, REG_CX,
        REG_DI, REG_DS, REG_DX, REG_ES, REG_SI, REG_SP, REG_SS, REP_C, REP_NC,
    },
    i286_types::CpuModel,
};
use crate::{
    machine::{
        data_bus::DataBus,
        machine_definition::{MachineConfig, Pc98Config},
        Machine,
    },
    types::{PC98_BIOS_ROM_SIZE, PC98_DEFAULT_SPEED, PC98_ITF_ROM_SIZE},
};
use std::collections::VecDeque;

fn setup_test_env() -> (Cpu, DataBus) {
    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            bios_data: Some(vec![0x90; PC98_BIOS_ROM_SIZE]),
            itf_data: Some(vec![0x90; PC98_ITF_ROM_SIZE]),
            ..Pc98Config::default()
        },
    };
    let mut bus = DataBus::new();
    bus.init(&config);

    let mut cpu = Cpu::new();
    cpu.reset();
    cpu.set_seg_regs(REG_CS, 0x1000);
    cpu.set_seg_regs(REG_DS, 0x2000);
    cpu.set_seg_regs(REG_ES, 0x3000);
    cpu.set_seg_regs(REG_SS, 0x4000);
    cpu.regs[REG_SP] = 0x0100;
    cpu.set_ip(0x0000);
    cpu.set_use_seg_id(REG_DS);
    (cpu, bus)
}

fn write_code(bus: &mut DataBus, cs: u16, ip: u16, bytes: &[u8]) {
    for (i, &b) in bytes.iter().enumerate() {
        bus.write_segment_u8(cs, ip.wrapping_add(i as u16), b);
    }
}

fn make_v30_machine(bios: Vec<u8>, itf: Vec<u8>) -> Machine {
    let config = MachineConfig {
        clock_mhz: PC98_DEFAULT_SPEED,
        pc98: Pc98Config {
            cpu: CpuModel::V30,
            bios_data: Some(bios),
            itf_data: Some(itf),
            ..Pc98Config::default()
        },
    };
    let mut m = Machine::new();
    m.init(config);
    m
}

fn make_v30_ram_machine() -> Machine {
    make_v30_machine(
        vec![0x90; PC98_BIOS_ROM_SIZE],
        vec![0x90; PC98_ITF_ROM_SIZE],
    )
}

fn setup_v30_code(m: &mut Machine, cs: u16, ip: u16) {
    m.cpu.set_seg_regs(REG_CS, cs);
    m.cpu.set_seg_regs(REG_DS, cs);
    m.cpu.set_seg_regs(REG_ES, cs);
    m.cpu.set_seg_regs(REG_SS, 0x4000);
    m.cpu.regs[REG_SP] = 0x0200;
    m.cpu.set_ip(ip);
    m.cpu.set_use_seg_id(REG_DS);
    m.cpu.set_hlt_state(false);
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
        "V30 test did not reach HLT within {max_frames} frames (CS:IP={:04X}:{:04X})",
        m.cpu.seg_regs(REG_CS),
        m.cpu.ip()
    );
}

#[test]
fn timing_table_matches_enum_length() {
    assert_eq!(TimingType::Brkem as usize + 1, CYCLES_V30.len());
}

#[test]
fn v30_flags_upper_bits_always_set_in_native_mode() {
    let (mut cpu, mut bus) = setup_test_env();
    // Try to clear bits 12..15 via POPF (classic 8086/V30 vs 286 detection)
    cpu.push(&mut bus, 0x0000);
    cpu.x9D(&mut bus); // POPF
    cpu.x9C(&mut bus); // PUSHF
    let pushed = cpu.pop(&mut bus);
    assert_eq!(pushed & 0xF002, 0xF002);
}

#[test]
fn v30_push_sp_pushes_decremented_sp() {
    let (mut cpu, mut bus) = setup_test_env();
    cpu.regs[REG_SP] = 0x0100;
    // Opcode 0x54: PUSH SP
    cpu.push_reg16(&mut bus, REG_SP);
    let val = bus.read_segment_u16(cpu.seg_regs[REG_SS], 0x00FE);
    assert_eq!(cpu.regs[REG_SP], 0x00FE);
    assert_eq!(val, 0x00FE);

    // Opcode 0xFF /6 (ModRM = 0xF4): PUSH SP
    cpu.regs[REG_SP] = 0x0200;
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0xF4]);
    cpu.set_ip(0x0000);
    cpu.xFF(&mut bus);
    let val2 = bus.read_segment_u16(cpu.seg_regs[REG_SS], 0x01FE);
    assert_eq!(cpu.regs[REG_SP], 0x01FE);
    assert_eq!(val2, 0x01FE);
}

#[test]
fn v30_aad_and_aam_ignore_immediate_and_use_base_10() {
    let (mut cpu, mut bus) = setup_test_env();
    // Classic V20/V30 detection: AX=0x0100, AAD 0x00 -> AL=10 (ZF=0), not 0!
    cpu.set_reg8(REG_AH, 1);
    cpu.set_reg8(REG_AL, 0);
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0x00]);
    cpu.set_ip(0x0000);
    cpu.xD5(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 10);
    assert_eq!(cpu.reg8(REG_AH), 0);
    assert_eq!(cpu.zf, 0);
    assert_eq!(cpu.ip, 0x0001);

    // AAM 0x00 must NOT divide by zero; must divide by 10.
    cpu.set_reg8(REG_AL, 73);
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0010, &[0x00]);
    cpu.set_ip(0x0010);
    cpu.xD4(&mut bus);
    assert_eq!(cpu.reg8(REG_AH), 7);
    assert_eq!(cpu.reg8(REG_AL), 3);
    assert_eq!(cpu.ip, 0x0011);
}

#[test]
fn v30_shift_count_is_not_masked_by_0x1f() {
    let (mut cpu, mut bus) = setup_test_env();
    // Classic 80186 vs V30 detection: AL=0xFF, CL=33, SHL AL, CL -> AL must be 0x00 (not 0xFE)
    cpu.set_reg8(REG_AL, 0xFF);
    cpu.set_reg8(REG_CL, 33);
    // D2 E0 = SHL AL, CL
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0xE0]);
    cpu.set_ip(0x0000);
    cpu.xD2(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0x00);
    assert_eq!(cpu.zf, 1);

    // C0 E0 20 = SHL AL, 32 -> AL must be 0x00 (on 80186, 32 & 0x1F == 0 leaves AL unchanged!)
    cpu.set_reg8(REG_AL, 0x55);
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0010, &[0xE0, 0x20]);
    cpu.set_ip(0x0010);
    cpu.xC0(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0x00);
}

#[test]
fn v30_mul_preserves_zf() {
    let (mut cpu, mut bus) = setup_test_env();
    // Classic 8086 vs V30 detection: ZF=1 before MUL remains 1 after MUL
    cpu.zf = 1;
    cpu.set_reg8(REG_AL, 0x40);
    // F6 E0 = MUL AL
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0xE0]);
    cpu.set_ip(0x0000);
    cpu.xF6(&mut bus);
    assert_eq!(cpu.regs[REG_AX], 0x1000);
    assert_eq!(cpu.zf, 1);
    assert_eq!(cpu.cf, 1);
    assert_eq!(cpu.of, 1);
}

#[test]
fn v30_d6_is_xlat_alias() {
    let (mut cpu, mut bus) = setup_test_env();
    cpu.regs[REG_BX] = 0x0100;
    cpu.set_reg8(REG_AL, 0x05);
    cpu.cf = 1; // If SALC were executed, AL would become 0xFF
    bus.write_segment_u8(cpu.seg_regs[REG_DS], 0x0105, 0x42);
    cpu.xD6(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0x42);
}

#[test]
fn v30_div_zero_pushes_next_ip() {
    let (mut cpu, mut bus) = setup_test_env();
    // Install INT 0 handler at 5000:0020
    bus.write_segment_u16(0, 0x0000, 0x0020);
    bus.write_segment_u16(0, 0x0002, 0x5000);

    cpu.regs[REG_AX] = 0x0010;
    cpu.set_reg8(REG_CL, 0x00);
    // F6 F1 = DIV CL (2 bytes at 1000:0010..0012; first_ip=0x0010, after fetch ip=0x0011)
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0011, &[0xF1]);
    cpu.first_ip = 0x0010;
    cpu.set_ip(0x0011);
    cpu.xF6(&mut bus);

    assert_eq!(cpu.seg_regs[REG_CS], 0x5000);
    assert_eq!(cpu.ip, 0x0020);
    let pushed_ip = cpu.pop(&mut bus);
    assert_eq!(pushed_ip, 0x0012); // Next instruction IP, NOT first_ip (0x0010)
}

#[test]
fn v30_0f_bitops_test1_set1_clr1_not1() {
    let (mut cpu, mut bus) = setup_test_env();
    cpu.set_reg8(REG_AL, 0x00);
    // 0F 1C C0 03 = SET1 AL, 3
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0x1C, 0xC0, 0x03]);
    cpu.set_ip(0x0000);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0x08);

    // 0F 18 C0 03 = TEST1 AL, 3 -> bit is 1 so ZF = 0
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0010, &[0x18, 0xC0, 0x03]);
    cpu.set_ip(0x0010);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.zf, 0);
    assert_eq!(cpu.cf, 0);
    assert_eq!(cpu.of, 0);

    // 0F 1E C0 03 = NOT1 AL, 3 -> AL becomes 0x00
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0020, &[0x1E, 0xC0, 0x03]);
    cpu.set_ip(0x0020);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0x00);

    // 0F 18 C0 03 = TEST1 AL, 3 -> bit is 0 so ZF = 1
    cpu.set_ip(0x0010);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.zf, 1);
}

#[test]
fn v30_0f_rol4_and_ror4() {
    let (mut cpu, mut bus) = setup_test_env();
    // AL = 0xA1, BL = 0x23 -> ROL4 BL => AL = 0xA2, BL = 0x31
    cpu.set_reg8(REG_AL, 0xA1);
    cpu.regs[REG_BX] = 0x0023;
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0x28, 0xC3]);
    cpu.set_ip(0x0000);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0xA2);
    assert_eq!(cpu.regs[REG_BX] & 0xFF, 0x31);

    // ROR4 BL restores AL = 0xA1, BL = 0x23
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0010, &[0x2A, 0xC3]);
    cpu.set_ip(0x0010);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.reg8(REG_AL), 0xA1);
    assert_eq!(cpu.regs[REG_BX] & 0xFF, 0x23);
}

#[test]
fn v30_0f_add4s_and_sub4s() {
    let (mut cpu, mut bus) = setup_test_env();
    // 4-digit packed BCD: ES:[DI]=1234 (0x34, 0x12) + DS:[SI]=5678 (0x78, 0x56) = 6912 (0x12, 0x69)
    cpu.regs[REG_SI] = 0x0010;
    cpu.regs[REG_DI] = 0x0020;
    cpu.set_reg8(REG_CL, 4);
    bus.write_segment_u8(cpu.seg_regs[REG_DS], 0x0010, 0x78);
    bus.write_segment_u8(cpu.seg_regs[REG_DS], 0x0011, 0x56);
    bus.write_segment_u8(cpu.seg_regs[REG_ES], 0x0020, 0x34);
    bus.write_segment_u8(cpu.seg_regs[REG_ES], 0x0021, 0x12);

    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0x20]); // ADD4S
    cpu.set_ip(0x0000);
    cpu.x0F(&mut bus);
    assert_eq!(bus.read_segment_u8(cpu.seg_regs[REG_ES], 0x0020), 0x12);
    assert_eq!(bus.read_segment_u8(cpu.seg_regs[REG_ES], 0x0021), 0x69);
    assert_eq!(cpu.cf, 0);
    assert_eq!(cpu.zf, 0);
    assert_eq!(cpu.regs[REG_SI], 0x0010); // SI/DI unchanged
    assert_eq!(cpu.regs[REG_DI], 0x0020);

    // SUB4S: 6912 - 5678 = 1234
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0002, &[0x22]); // SUB4S
    cpu.set_ip(0x0002);
    cpu.x0F(&mut bus);
    assert_eq!(bus.read_segment_u8(cpu.seg_regs[REG_ES], 0x0020), 0x34);
    assert_eq!(bus.read_segment_u8(cpu.seg_regs[REG_ES], 0x0021), 0x12);
    assert_eq!(cpu.cf, 0);
    assert_eq!(cpu.zf, 0);
}

#[test]
fn v30_0f_ins_and_ext_bitfield_across_word_boundary() {
    let (mut cpu, mut bus) = setup_test_env();
    // Insert 8 bits (0x00AB) at bit pos 12 of ES:[0000] -> spans w0[15:12]=0xB and w1[3:0]=0xA
    cpu.regs[REG_DI] = 0x0000;
    cpu.regs[REG_AX] = 0x00AB;
    cpu.set_reg8(REG_CL, 12); // pos = 12
    bus.write_segment_u16(cpu.seg_regs[REG_ES], 0x0000, 0x0000);
    bus.write_segment_u16(cpu.seg_regs[REG_ES], 0x0002, 0x0000);

    // 0F 39 C1 07 = INS CL, 7 (len = 8)
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0000, &[0x39, 0xC1, 0x07]);
    cpu.set_ip(0x0000);
    cpu.x0F(&mut bus);
    assert_eq!(bus.read_segment_u16(cpu.seg_regs[REG_ES], 0x0000), 0xB000);
    assert_eq!(bus.read_segment_u16(cpu.seg_regs[REG_ES], 0x0002), 0x000A);
    assert_eq!(cpu.regs[REG_DI], 0x0002);
    assert_eq!(cpu.reg8(REG_CL), 4); // (12 + 8) & 15 == 4

    // Extract back via EXT CL, 7 from DS=ES:[0000]
    cpu.use_seg = cpu.seg_regs[REG_ES];
    cpu.regs[REG_SI] = 0x0000;
    cpu.regs[REG_AX] = 0xFFFF;
    cpu.set_reg8(REG_CL, 12);
    write_code(&mut bus, cpu.seg_regs[REG_CS], 0x0010, &[0x3B, 0xC1, 0x07]);
    cpu.set_ip(0x0010);
    cpu.x0F(&mut bus);
    assert_eq!(cpu.regs[REG_AX], 0x00AB);
    assert_eq!(cpu.regs[REG_SI], 0x0002);
    assert_eq!(cpu.reg8(REG_CL), 4);
}

#[test]
fn v30_repnc_and_repc_string_behavior() {
    let (mut cpu, mut bus) = setup_test_env();
    // REPNC CMPSB: stops when CF == 1 (i.e. [DS:SI] < [ES:DI])
    cpu.regs[REG_SI] = 0x0000;
    cpu.regs[REG_DI] = 0x0000;
    cpu.regs[REG_CX] = 3;
    bus.write_segment_u8(cpu.seg_regs[REG_DS], 0x0000, 10);
    bus.write_segment_u8(cpu.seg_regs[REG_ES], 0x0000, 5); // 10 - 5 => CF=0 (continue)
    bus.write_segment_u8(cpu.seg_regs[REG_DS], 0x0001, 2);
    bus.write_segment_u8(cpu.seg_regs[REG_ES], 0x0001, 8); // 2 - 8 => CF=1 (stop!)

    cpu.first_ip = 0x0050;
    cpu.set_ip(0x0052);
    cpu.rep_type = REP_NC;
    cpu.xA6(&mut bus);
    assert_eq!(cpu.regs[REG_CX], 2);
    assert_eq!(cpu.ip, 0x0050); // rewound to continue

    cpu.set_ip(0x0052);
    cpu.rep_type = REP_NC;
    cpu.xA6(&mut bus);
    assert_eq!(cpu.regs[REG_CX], 1);
    assert_eq!(cpu.cf, 1);
    assert_eq!(cpu.ip, 0x0052); // stopped because CF==1

    // REPC CMPSB: stops when CF == 0
    cpu.regs[REG_SI] = 0x0000;
    cpu.regs[REG_DI] = 0x0000;
    cpu.regs[REG_CX] = 2;
    cpu.set_ip(0x0062);
    cpu.first_ip = 0x0060;
    cpu.rep_type = REP_C;
    cpu.xA6(&mut bus);
    assert_eq!(cpu.cf, 0);
    assert_eq!(cpu.regs[REG_CX], 1);
    assert_eq!(cpu.ip, 0x0062); // stopped immediately because CF==0
}

// NEC V30 6-Byte Prefetch Instruction Queue Tests

#[test]
fn v30_prefetch_queue_self_modifying_code_boundary() {
    // Subtest A: Overwriting byte +5 (6th byte after MOV, inside 6-byte queue) -> executes OLD INC AX
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_AX] = 0;
    write_code(
        &mut m.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x0A, 0x00, 0x90, // MOV BYTE PTR [000Ah], 0x90 (next_ip = 0x0005)
            0x40, 0x40, 0x40, 0x40, 0x40,
            0x40, // 0x0005..=0x000A: 6x INC AX (inside 6B queue)
            0x40, // 0x000B: 7th INC AX (outside queue)
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_AX], 7);

    // Subtest B: Overwriting byte +6 (7th byte after MOV, outside 6-byte queue) -> executes NEW NOP
    let mut m2 = make_v30_ram_machine();
    setup_v30_code(&mut m2, 0x1000, 0x0000);
    m2.cpu.regs[REG_AX] = 0;
    write_code(
        &mut m2.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x0B, 0x00, 0x90, // MOV BYTE PTR [000Bh], 0x90 (7th byte!)
            0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0x40, 0xF4,
        ],
    );
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_AX], 6);

    // Subtest C: JMP SHORT +0 flushes prefetch queue -> byte +0 executes NEW NOP
    let mut m3 = make_v30_ram_machine();
    setup_v30_code(&mut m3, 0x1000, 0x0000);
    m3.cpu.regs[REG_AX] = 0;
    write_code(
        &mut m3.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x07, 0x00, 0x90, // MOV BYTE PTR [0007h], 0x90
            0xEB, 0x00, // JMP SHORT +0 (flushes prefetch queue)
            0x40, // 0x0007: overwritten with NOP
            0x40, // 0x0008: INC AX
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m3, 2);
    assert_eq!(m3.cpu.regs[REG_AX], 1);
}

#[test]
fn v30_prefetch_queue_word_write_and_push_smc() {
    // Subtest A: 16-bit MOV WORD PTR straddling queue boundary (+5 inside, +6 outside)
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_AX] = 0;
    write_code(
        &mut m.data_bus,
        0x1000,
        0x0000,
        &[
            0xC7, 0x06, 0x0B, 0x00, 0x90,
            0x90, // MOV WORD PTR [000Bh], 0x9090 (next_ip = 0x0006)
            0x40, 0x40, 0x40, 0x40, 0x40, 0x40, // 0x0006..=0x000B (+0..=+5): inside 6B queue
            0x40, // 0x000C (+6): outside 6B queue -> becomes NOP!
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_AX], 6);

    // Subtest B: PUSH imm16 writing into upcoming prefetched instructions (SS == CS)
    let mut m2 = make_v30_ram_machine();
    setup_v30_code(&mut m2, 0x1000, 0x0000);
    m2.cpu.set_seg_regs(REG_SS, 0x1000);
    m2.cpu.regs[REG_SP] = 0x0005; // PUSH writes [0003..=0004] (bytes +0..+1 after 3B PUSH imm16)
    m2.cpu.regs[REG_AX] = 0;
    write_code(
        &mut m2.data_bus,
        0x1000,
        0x0000,
        &[
            0x68, 0x90, 0x90, // PUSH 0x9090 (next_ip = 0x0003)
            0x40, 0x40, // 0x0003..=0x0004: already prefetched before PUSH writes memory!
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_AX], 2);
    assert_eq!(m2.data_bus.read_segment_u16(0x1000, 0x0003), 0x9090);
}

#[test]
fn v30_prefetch_queue_rep_stosb_forward_and_backward_measures_6_bytes() {
    // Subtest A: Forward (CLD) REP STOSB probe
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_DI] = 0x0002;
    m.cpu.set_reg8(REG_AL, 0x90); // NOP
    m.cpu.regs[REG_CX] = 8;
    m.cpu.regs[REG_DX] = 0;
    write_code(
        &mut m.data_bus,
        0x1000,
        0x0000,
        &[
            0xF3, 0xAA, // REP STOSB -> overwrites 0x0002..=0x0009 with NOP
            0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, 0x42, // 8x INC DX
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_DX], 6); // Exact NEC V30 6-byte prefetch queue!

    // Subtest B: Backward (STD) REP STOSB probe (classic PC-98 / DOS CPU-ID sequence)
    let mut m2 = make_v30_ram_machine();
    setup_v30_code(&mut m2, 0x1000, 0x0000);
    m2.cpu.regs[REG_DI] = 0x0009; // Start from byte +6 (0x0003 + 6 = 0x0009) going backward
    m2.cpu.set_reg8(REG_AL, 0x90);
    m2.cpu.regs[REG_CX] = 7;
    m2.cpu.regs[REG_DX] = 0;
    write_code(
        &mut m2.data_bus,
        0x1000,
        0x0000,
        &[
            0xFD, // STD
            0xF3, 0xAA, // REP STOSB -> overwrites 0x0009 down to 0x0003
            0x42, 0x42, 0x42, 0x42, 0x42, 0x42, // 0x0003..=0x0008 (+0..=+5): inside queue
            0x42, // 0x0009 (+6): outside queue -> overwritten to NOP before fetch!
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_DX], 6);

    // Subtest C: Verify V30 REP STOSB continuation maintains exact V30 cycle count (4 cycles/iter)
    let (mut cpu, mut bus) = setup_test_env();
    cpu.regs[REG_DI] = 0x0100;
    cpu.regs[REG_CX] = 4;
    cpu.set_reg8(REG_AL, 0xAA);
    cpu.begin_instruction();
    cpu.xF3();
    cpu.set_current_opcode(0xAA);
    cpu.xAA(&mut bus);
    while let Some(resume) = cpu.take_rep_resume() {
        cpu.begin_rep_continuation(resume);
        cpu.xAA(&mut bus);
    }
    assert_eq!(cpu.regs[REG_CX], 0);
    assert_eq!(
        cpu.cycles(),
        CYCLES_V30[TimingType::RepStos8Count as usize] * 4
    );
}

#[test]
fn v30_prefetch_queue_jcc_not_taken_preserves_and_taken_flushes() {
    // JZ NOT taken (ZF=0): queue stays intact -> executes OLD INC AX at +0 after JZ
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_AX] = 0;
    m.cpu.zf = 0;
    write_code(
        &mut m.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x07, 0x00, 0x90, // MOV BYTE PTR [0007h], 0x90
            0x74, 0x00, // JZ +0 (NOT taken -> does NOT flush prefetch!)
            0x40, // 0x0007: prefetched as INC AX
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_AX], 1);

    // JZ TAKEN (ZF=1): queue is flushed -> executes NEW NOP at +0 after JZ
    let mut m2 = make_v30_ram_machine();
    setup_v30_code(&mut m2, 0x1000, 0x0000);
    m2.cpu.regs[REG_AX] = 0;
    m2.cpu.zf = 1;
    write_code(
        &mut m2.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x07, 0x00, 0x90, // MOV BYTE PTR [0007h], 0x90
            0x74, 0x00, // JZ +0 (TAKEN -> flushes prefetch!)
            0x40, // 0x0007: re-fetched as NOP
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_AX], 0);
}

#[test]
fn v30_prefetch_queue_0f_extended_instruction_fetches_from_queue() {
    // Overwrite immediate byte of `0F 1C C0 03` (SET1 AL, 3) at offset +3 (inside 6-byte queue)
    // with `0x00` (SET1 AL, 0). Because 0x0F sub-opcode & imm are fetched via prefetch queue,
    // V30 must execute the prefetched `0x03` (setting bit 3 => AL = 0x08), NOT bit 0 (0x01).
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_AX] = 0x0000;
    write_code(
        &mut m.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x08, 0x00, 0x00, // MOV BYTE PTR [0008h], 0x00 (next_ip = 0x0005)
            0x0F, 0x1C, 0xC0, 0x03, // 0x0005..=0x0008 (+0..=+3): SET1 AL, 3
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.reg8(REG_AL), 0x08);
    assert_eq!(m.data_bus.read_segment_u8(0x1000, 0x0008), 0x00);
}

#[test]
fn v30_prefetch_queue_mov_cs_and_int_flush_queue() {
    // Subtest A: V30 `MOV CS, AX` (8E C8) flushes prefetch queue and continues at new CS:next_ip
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0x0000);
    m.cpu.regs[REG_AX] = 0x2000;
    m.cpu.regs[REG_BX] = 0;
    // In CS=0x1000: MOV CS, AX (8E C8); INC BX; HLT
    write_code(&mut m.data_bus, 0x1000, 0x0000, &[0x8E, 0xC8, 0x43, 0xF4]);
    // In CS=0x2000 at offset 0x0002: MOV BX, 0x1234; HLT
    write_code(&mut m.data_bus, 0x2000, 0x0002, &[0xBB, 0x34, 0x12, 0xF4]);
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.seg_regs(REG_CS), 0x2000);
    assert_eq!(m.cpu.regs[REG_BX], 0x1234);

    // Subtest B: INT / IRET flushes prefetch queue so self-modified byte after INT executes NEW code
    let mut m2 = make_v30_ram_machine();
    setup_v30_code(&mut m2, 0x1000, 0x0000);
    m2.cpu.regs[REG_AX] = 0;
    // INT 60h vector -> 1000:0040 (single IRET)
    m2.data_bus.write_segment_u16(0, 0x60 * 4, 0x0040);
    m2.data_bus.write_segment_u16(0, 0x60 * 4 + 2, 0x1000);
    write_code(&mut m2.data_bus, 0x1000, 0x0040, &[0xCF]); // IRET
    write_code(
        &mut m2.data_bus,
        0x1000,
        0x0000,
        &[
            0xC6, 0x06, 0x07, 0x00, 0x90, // MOV BYTE PTR [0007h], 0x90
            0xCD, 0x60, // INT 60h (flushes queue on INT & IRET)
            0x40, // 0x0007: must re-fetch as NOP
            0x40, // 0x0008: INC AX
            0xF4, // HLT
        ],
    );
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_AX], 1);
}

#[test]
fn v30_prefetch_queue_segment_and_20bit_wraparound() {
    // Subtest A: 64KB CS segment wraparound (IP = 0xFFFE -> 0xFFFF -> 0x0000) without fault
    let mut m = make_v30_ram_machine();
    setup_v30_code(&mut m, 0x1000, 0xFFFE);
    // B8 34 12 = MOV AX, 0x1234 spanning 0xFFFE, 0xFFFF, 0x0000; then F4 = HLT at 0x0001
    m.data_bus.write_segment_u8(0x1000, 0xFFFE, 0xB8);
    m.data_bus.write_segment_u8(0x1000, 0xFFFF, 0x34);
    m.data_bus.write_segment_u8(0x1000, 0x0000, 0x12);
    m.data_bus.write_segment_u8(0x1000, 0x0001, 0xF4);
    run_until_hlt(&mut m, 2);
    assert_eq!(m.cpu.regs[REG_AX], 0x1234);
    assert_eq!(m.cpu.ip(), 0x0002);

    // Subtest B: 20-bit physical wraparound at CS=0xFFFF, IP=0x000E (0xFFFFE -> 0xFFFFF -> 0x00000)
    // Must wrap at 1MB even if port 0xF2 (A20) was written.
    let mut itf = vec![0x90; PC98_ITF_ROM_SIZE];
    itf[0x7FFE] = 0xB8; // phys 0xFFFFE: MOV AX, imm16
    itf[0x7FFF] = 0x78; // phys 0xFFFFF: imm16 lo
    let mut m2 = make_v30_machine(vec![0x90; PC98_BIOS_ROM_SIZE], itf);
    m2.data_bus.write_port_u8(0xF2, 0x00); // Try enabling A20
    m2.data_bus.write8(0x00000, 0x56); // phys 0x00000 (wrapped): imm16 hi
    m2.data_bus.write8(0x00001, 0xF4); // phys 0x00001: HLT
    m2.cpu.set_seg_regs(REG_CS, 0xFFFF);
    m2.cpu.set_ip(0x000E);
    m2.cpu.set_hlt_state(false);
    run_until_hlt(&mut m2, 2);
    assert_eq!(m2.cpu.regs[REG_AX], 0x5678);
    assert_eq!(m2.cpu.ip(), 0x0012);
}

#[test]
fn v30_prefetch_queue_out_itf_bank_switch_executes_prefetched_far_jmp() {
    // Simulates real PC-9801 ITF handoff to BIOS:
    // `OUT 0x043D, 0x12` switches 0xF8000..=0xFFFFF from ITF ROM to BIOS ROM immediately,
    // while the following 6 bytes (`NOP; JMP FAR 1000:0000`) are already inside V30's
    // 6-byte prefetch queue and execute cleanly before jumping out of the switched bank.
    let mut bios = vec![0xF4; PC98_BIOS_ROM_SIZE]; // HLT trap if BIOS bytes are fetched prematurely
    bios[0x10000..0x10020].fill(0xF4); // 0xF8000..0xF801F in BIOS ROM = HLT

    let mut itf = vec![0x90; PC98_ITF_ROM_SIZE];
    let handoff: &[u8] = &[
        0xBA, 0x3D, 0x04, // MOV DX, 0x043D
        0xB0, 0x12, // MOV AL, 0x12 (switch ITF -> BIOS)
        0xEE, // OUT DX, AL
        0x90, // +0 (prefetched from ITF)
        0xEA, 0x00, 0x00, 0x00, 0x10, // +1..=+5: JMP FAR 1000:0000 (prefetched from ITF)
    ];
    itf[0x0000..handoff.len()].copy_from_slice(handoff);

    let mut m = make_v30_machine(bios, itf);
    assert!(m.data_bus.is_itf_bank());
    // Target routine at 1000:0000 -> MOV AX, 0x0098; HLT
    write_code(&mut m.data_bus, 0x1000, 0x0000, &[0xB8, 0x98, 0x00, 0xF4]);
    m.cpu.set_seg_regs(REG_CS, 0xF800);
    m.cpu.set_ip(0x0000);
    m.cpu.regs[REG_AX] = 0;
    m.cpu.set_hlt_state(false);

    run_until_hlt(&mut m, 2);
    assert!(!m.data_bus.is_itf_bank());
    assert_eq!(m.cpu.seg_regs(REG_CS), 0x1000);
    assert_eq!(m.cpu.regs[REG_AX], 0x0098);
}
