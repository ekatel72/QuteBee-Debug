// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_core::types::{PC98_BIOS_ROM_SIZE, PC98_ITF_ROM_SIZE};
use qutebee_ffi::{
    qb_bp_add, qb_bp_clear_all, qb_bp_list, qb_bp_remove, qb_bp_set_enabled, qb_disassemble,
    qb_drain_trace_exec, qb_drain_trace_int, qb_drain_trace_io, qb_last_error_message,
    qb_peek_phys, qb_peek_seg_off, qb_poke_phys, qb_poke_seg_off, qb_read_gram_plane,
    qb_read_tvram, qb_run_cycles, qb_run_until_break, qb_search_memory,
    qb_session_create_from_config, qb_session_destroy, qb_set_cpu_regs, qb_snapshot,
    qb_step_instruction, qb_step_over, qb_trace_configure, qb_trace_stats, CpuRegPatch,
    QbBreakpointInfo, QbBreakpointSpec, QbRtcDateTime, QbRunResult, QbSession, QbSessionOptions,
    QbStatus, QbTraceExecEntry, QbTraceIntEntry, QbTraceIoEntry, QbTraceStats, SystemSnapshot,
    CPU_PATCH_AX, CPU_PATCH_BX, QB_ACCESS_READ, QB_ACCESS_WRITE, QB_BP_KIND_IO, QB_BP_KIND_MEMORY,
    QB_BP_KIND_SOFT_INT, QB_CAPTURE_SKIP_RENDER, QB_GRAM_PLANE_SIZE, QB_INT_FILTER_AH,
    QB_IO_TARGET_ONBOARD, QB_RUN_NONE, QB_STOP_OBSERVER_BREAK, QB_STOP_STEP_COMPLETE,
    QB_TRACE_EXEC, QB_TRACE_INT, QB_TRACE_IO, QB_TVRAM_SIZE,
};
use std::ffi::{CStr, CString};
use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::time::{SystemTime, UNIX_EPOCH};

fn make_temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "qutebee_d4_ffi_{tag}_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn last_error_str() -> String {
    unsafe { CStr::from_ptr(qb_last_error_message()) }
        .to_string_lossy()
        .into_owned()
}

/// Synthetic V30 ITF ROM exercising:
/// - 0x0016: write `0x42` to phys `0x000600` (data watchpoint)
/// - 0x0026: `INT 21h` with `AX=0x3D00`, `DS:DX = F800:00A0` ("テスト.TXT\0" in CP932)
/// - 0x0028: `CALL 0x0090` (subroutine setting `CX=0x1234` and returning) -> tests `step_over`
/// - 0x002D: `IN AL, 0x33` (onboard PPI read) -> tests I/O BP
/// - 0x002F: `NOP; JMP 0x002F`
/// - 0x00C0: V30 extended instructions (`test1 al, 0x03`, `add4s`) for disassembly test
fn make_d4_test_itf_rom() -> Vec<u8> {
    let mut itf = vec![0x90u8; PC98_ITF_ROM_SIZE];
    // Reset vector FFFF:0000 -> JMP FAR F800:0000
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);

    let main_code: &[u8] = &[
        0xB8, 0x00, 0x00, // 0x00: MOV AX, 0x0000
        0x8E, 0xD0, // 0x03: MOV SS, AX
        0xBC, 0x00, 0x10, // 0x05: MOV SP, 0x1000
        0x8E, 0xD8, // 0x08: MOV DS, AX
        0xC7, 0x06, 0x84, 0x00, 0x80,
        0x00, // 0x0A: MOV WORD PTR [0x0084], 0x0080 (INT 21h IP)
        0xC7, 0x06, 0x86, 0x00, 0x00,
        0xF8, // 0x10: MOV WORD PTR [0x0086], 0xF800 (INT 21h CS)
        0xC6, 0x06, 0x00, 0x06, 0x42, // 0x16: MOV BYTE PTR [0x0600], 0x42
        0xB8, 0x00, 0xF8, // 0x1B: MOV AX, 0xF800
        0x8E, 0xD8, // 0x1E: MOV DS, AX
        0xBA, 0xA0, 0x00, // 0x20: MOV DX, 0x00A0
        0xB8, 0x00, 0x3D, // 0x23: MOV AX, 0x3D00 (DOS Open File)
        0xCD, 0x21, // 0x26: INT 21h
        0xE8, 0x65, 0x00, // 0x28: CALL 0x0090 (0x002B + 0x0065 = 0x0090)
        0xB0, 0x55, // 0x2B: MOV AL, 0x55
        0xE4, 0x33, // 0x2D: IN AL, 0x33
        0x90, // 0x2F: NOP
        0xEB, 0xFD, // 0x30: JMP 0x002F
    ];
    itf[..main_code.len()].copy_from_slice(main_code);

    // 0x0080: INT 21h handler (IRET)
    itf[0x0080] = 0xCF;

    // 0x0090: subroutine setting CX = 0x1234; RET
    itf[0x0090..0x0094].copy_from_slice(&[0xB9, 0x34, 0x12, 0xC3]);

    // 0x00A0: "テスト.TXT\0" in Shift-JIS / CP932
    let sjis_name: &[u8] = &[
        0x83, 0x65, 0x83, 0x58, 0x83, 0x67, 0x2E, 0x54, 0x58, 0x54, 0x00,
    ];
    itf[0x00A0..0x00A0 + sjis_name.len()].copy_from_slice(sjis_name);

    // 0x00C0: V30 0x0F extended instructions: `test1 al, 0x03`, `add4s`
    itf[0x00C0..0x00C6].copy_from_slice(&[0x0F, 0x18, 0xC0, 0x03, 0x0F, 0x20]);

    itf
}

#[test]
fn d4_ffi_breakpoints_state_search_trace_and_disasm() {
    let dir = make_temp_dir("debug");
    let bios_path = dir.join("bios.rom");
    let itf_path = dir.join("itf.rom");
    let cfg_path = dir.join("config.toml");

    fs::write(&bios_path, vec![0x90u8; PC98_BIOS_ROM_SIZE]).unwrap();
    fs::write(&itf_path, make_d4_test_itf_rom()).unwrap();
    fs::write(
        &cfg_path,
        r#"
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
cpu = "v30"
enable_sound86 = false
"#,
    )
    .unwrap();

    let c_cfg = CString::new(cfg_path.to_str().unwrap()).unwrap();
    let opts = QbSessionOptions {
        use_deterministic_rtc: 1,
        rtc_datetime: QbRtcDateTime {
            year: 1995,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
        },
        disk_readonly: 1,
        ..QbSessionOptions::default()
    };

    let mut handle: *mut QbSession = ptr::null_mut();
    assert_eq!(
        unsafe { qb_session_create_from_config(c_cfg.as_ptr(), &opts, &mut handle) },
        QbStatus::QB_OK,
        "create failed: {}",
        last_error_str()
    );

    // Enable exec + I/O + INT trace
    assert_eq!(
        unsafe { qb_trace_configure(handle, QB_TRACE_EXEC | QB_TRACE_IO | QB_TRACE_INT, 256) },
        QbStatus::QB_OK
    );

    // 1. Add memory write watchpoint at phys 0x000600
    let wp_spec = QbBreakpointSpec {
        kind: QB_BP_KIND_MEMORY,
        access_mask: QB_ACCESS_WRITE,
        enabled: 1,
        addr_start: 0x000600,
        addr_end: 0x000600,
        ..QbBreakpointSpec::default()
    };
    let mut wp_id = 0u32;
    assert_eq!(
        unsafe { qb_bp_add(handle, &wp_spec, &mut wp_id) },
        QbStatus::QB_OK
    );

    // 2. Add INT 21h AH=3Dh BP
    let int_spec = QbBreakpointSpec {
        kind: QB_BP_KIND_SOFT_INT,
        enabled: 1,
        flags: QB_INT_FILTER_AH,
        int_or_irq: 0x21,
        int_ah_or_slot: 0x3D,
        ..QbBreakpointSpec::default()
    };
    let mut int_id = 0u32;
    assert_eq!(
        unsafe { qb_bp_add(handle, &int_spec, &mut int_id) },
        QbStatus::QB_OK
    );

    // 3. Add Onboard I/O Read BP on port 0x33
    let io_spec = QbBreakpointSpec {
        kind: QB_BP_KIND_IO,
        access_mask: QB_ACCESS_READ,
        enabled: 1,
        flags: QB_IO_TARGET_ONBOARD,
        seg_or_port_start: 0x0033,
        off_or_port_end: 0x0033,
        ..QbBreakpointSpec::default()
    };
    let mut io_id = 0u32;
    assert_eq!(
        unsafe { qb_bp_add(handle, &io_spec, &mut io_id) },
        QbStatus::QB_OK
    );

    // Verify bp_list
    let mut bp_count = 0u32;
    assert_eq!(
        unsafe { qb_bp_list(handle, ptr::null_mut(), 0, &mut bp_count) },
        QbStatus::QB_OK
    );
    assert_eq!(bp_count, 3);
    let mut bp_items = vec![QbBreakpointInfo::default(); 3];
    assert_eq!(
        unsafe { qb_bp_list(handle, bp_items.as_mut_ptr(), 3, &mut bp_count) },
        QbStatus::QB_OK
    );
    assert_eq!(bp_count, 3);

    // Run -> should hit write watchpoint at 0x000600 first
    let mut run_res = QbRunResult::default();
    assert_eq!(
        unsafe { qb_run_until_break(handle, 5, QB_CAPTURE_SKIP_RENDER, &mut run_res) },
        QbStatus::QB_OK
    );
    assert_eq!(run_res.stop_reason, QB_STOP_OBSERVER_BREAK);
    assert_eq!(run_res.break_id, wp_id);

    let mut byte_val = [0u8; 1];
    assert_eq!(
        unsafe { qb_peek_phys(handle, 0x000600, byte_val.as_mut_ptr(), 1) },
        QbStatus::QB_OK
    );
    assert_eq!(byte_val[0], 0x42);

    // Continue -> should hit INT 21h AH=3Dh
    assert_eq!(
        unsafe { qb_run_cycles(handle, 50_000, QB_RUN_NONE, &mut run_res) },
        QbStatus::QB_OK
    );
    assert_eq!(run_res.stop_reason, QB_STOP_OBSERVER_BREAK);
    assert_eq!(run_res.break_id, int_id);

    // Inspect SystemSnapshot and read Shift-JIS filename from DS:DX
    let mut snap = SystemSnapshot::default();
    assert_eq!(unsafe { qb_snapshot(handle, &mut snap) }, QbStatus::QB_OK);
    assert_eq!(snap.cpu.ax, 0x3D00);
    assert_eq!(snap.cpu.ds, 0xF800);
    assert_eq!(snap.cpu.dx, 0x00A0);

    let mut name_buf = [0u8; 11];
    assert_eq!(
        unsafe { qb_peek_seg_off(handle, snap.cpu.ds, snap.cpu.dx, name_buf.as_mut_ptr(), 11) },
        QbStatus::QB_OK
    );
    assert_eq!(
        &name_buf,
        &[0x83, 0x65, 0x83, 0x58, 0x83, 0x67, 0x2E, 0x54, 0x58, 0x54, 0x00]
    );

    // Step 1 instruction (`IRET` at F800:0080) -> returns to F800:0028 (`CALL 0x0090`)
    assert_eq!(
        unsafe { qb_step_instruction(handle, &mut run_res) },
        QbStatus::QB_OK
    );
    assert_eq!(run_res.stop_reason, QB_STOP_STEP_COMPLETE);
    assert_eq!(unsafe { qb_snapshot(handle, &mut snap) }, QbStatus::QB_OK);
    assert_eq!((snap.cpu.cs, snap.cpu.ip), (0xF800, 0x0028));

    // Step over `CALL 0x0090` -> stops at F800:002B with CX == 0x1234
    assert_eq!(
        unsafe { qb_step_over(handle, 100_000, &mut run_res) },
        QbStatus::QB_OK
    );
    assert_eq!(run_res.stop_reason, QB_STOP_STEP_COMPLETE);
    assert_eq!(unsafe { qb_snapshot(handle, &mut snap) }, QbStatus::QB_OK);
    assert_eq!((snap.cpu.cs, snap.cpu.ip), (0xF800, 0x002B));
    assert_eq!(snap.cpu.cx, 0x1234);

    // Mutate registers (`AX`, `BX`) and memory, then verify
    let patch = CpuRegPatch {
        mask: CPU_PATCH_AX | CPU_PATCH_BX,
        ax: 0xABCD,
        bx: 0x5678,
        ..CpuRegPatch::default()
    };
    assert_eq!(unsafe { qb_set_cpu_regs(handle, &patch) }, QbStatus::QB_OK);
    assert_eq!(unsafe { qb_snapshot(handle, &mut snap) }, QbStatus::QB_OK);
    assert_eq!(snap.cpu.ax, 0xABCD);
    assert_eq!(snap.cpu.bx, 0x5678);

    let sig = b"QB_D4_SIG";
    assert_eq!(
        unsafe { qb_poke_seg_off(handle, 0x0000, 0x0700, sig.as_ptr(), sig.len()) },
        QbStatus::QB_OK
    );
    let mut hits = [0u32; 4];
    let mut hit_count = 0usize;
    assert_eq!(
        unsafe {
            qb_search_memory(
                handle,
                0x000000,
                0x002000,
                sig.as_ptr(),
                ptr::null(),
                sig.len(),
                hits.as_mut_ptr(),
                hits.len(),
                &mut hit_count,
            )
        },
        QbStatus::QB_OK
    );
    assert_eq!(hit_count, 1);
    assert_eq!(hits[0], 0x000700);

    // Poke phys & read TVRAM/GRAM
    let one = [0x99u8];
    assert_eq!(
        unsafe { qb_poke_phys(handle, 0x000710, one.as_ptr(), 1) },
        QbStatus::QB_OK
    );
    let mut tvram = vec![0u8; QB_TVRAM_SIZE];
    assert_eq!(
        unsafe { qb_read_tvram(handle, tvram.as_mut_ptr()) },
        QbStatus::QB_OK
    );
    let mut gram = vec![0u8; QB_GRAM_PLANE_SIZE];
    assert_eq!(
        unsafe { qb_read_gram_plane(handle, 0, 0, gram.as_mut_ptr()) },
        QbStatus::QB_OK
    );

    // Continue -> should hit I/O read BP on port 0x33
    assert_eq!(
        unsafe { qb_run_cycles(handle, 50_000, QB_RUN_NONE, &mut run_res) },
        QbStatus::QB_OK
    );
    assert_eq!(run_res.stop_reason, QB_STOP_OBSERVER_BREAK);
    assert_eq!(run_res.break_id, io_id);

    // Check trace stats & drain
    let mut stats = QbTraceStats::default();
    assert_eq!(
        unsafe { qb_trace_stats(handle, &mut stats) },
        QbStatus::QB_OK
    );
    assert!(stats.exec_len > 0);
    assert!(stats.int_len >= 1);
    assert!(stats.io_len >= 1);

    let mut exec_buf = vec![QbTraceExecEntry::default(); 64];
    let mut drained = 0u32;
    assert_eq!(
        unsafe { qb_drain_trace_exec(handle, exec_buf.as_mut_ptr(), 64, &mut drained) },
        QbStatus::QB_OK
    );
    assert!(drained > 0);

    let mut int_buf = vec![QbTraceIntEntry::default(); 16];
    assert_eq!(
        unsafe { qb_drain_trace_int(handle, int_buf.as_mut_ptr(), 16, &mut drained) },
        QbStatus::QB_OK
    );
    assert!(int_buf[..drained as usize]
        .iter()
        .any(|e| e.int_num == 0x21 && e.ax == 0x3D00));

    let mut io_buf = vec![QbTraceIoEntry::default(); 16];
    assert_eq!(
        unsafe { qb_drain_trace_io(handle, io_buf.as_mut_ptr(), 16, &mut drained) },
        QbStatus::QB_OK
    );
    assert!(io_buf[..drained as usize].iter().any(|e| e.port == 0x33));

    // Disassemble V30 0x0F instructions at F800:00C0
    let mut dis_len = 0u32;
    assert_eq!(
        unsafe { qb_disassemble(handle, 0xF800, 0x00C0, 2, ptr::null_mut(), 0, &mut dis_len) },
        QbStatus::QB_OK
    );
    let mut dis_buf = vec![0u8; dis_len as usize + 1];
    assert_eq!(
        unsafe {
            qb_disassemble(
                handle,
                0xF800,
                0x00C0,
                2,
                dis_buf.as_mut_ptr(),
                dis_buf.len() as u32,
                &mut dis_len,
            )
        },
        QbStatus::QB_OK
    );
    let dis_text = std::str::from_utf8(&dis_buf[..dis_len as usize]).unwrap();
    assert!(dis_text.contains("test1 al, 0x03"), "got: {dis_text}");
    assert!(dis_text.contains("add4s"), "got: {dis_text}");

    // Disable / remove / clear BPs
    assert_eq!(
        unsafe { qb_bp_set_enabled(handle, io_id, 0) },
        QbStatus::QB_OK
    );
    assert_eq!(unsafe { qb_bp_remove(handle, wp_id) }, QbStatus::QB_OK);
    assert_eq!(unsafe { qb_bp_clear_all(handle) }, QbStatus::QB_OK);

    unsafe { qb_session_destroy(handle) };
    let _ = fs::remove_dir_all(&dir);
}
