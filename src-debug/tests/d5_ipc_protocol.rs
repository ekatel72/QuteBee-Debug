// SPDX-License-Identifier: GPL-2.0-or-later

use qutebee_debug::ipc_protocol::{
    dispatch_session_command, read_frame, write_frame, IpcControlState, IpcFrame, IPC_MODE_PAUSED,
    IPC_OK, OP_BP_ADD, OP_BP_CLEAR_ALL, OP_BP_LIST, OP_DISASSEMBLE, OP_PEEK_PHYS, OP_POKE_PHYS,
    OP_READ_TVRAM, OP_RUN_CYCLES, OP_SEARCH_MEMORY, OP_SET_CPU_REGS, OP_SNAPSHOT, OP_STEP_FRAME,
    OP_STEP_INSTRUCTION, OP_TRACE_CONFIGURE, OP_TRACE_STATS,
};
use qutebee_debug::{
    CpuRegPatch, DebugSession, DebugSessionOptions, HeadlessLoadOptions, SystemSnapshot,
    CPU_PATCH_AX, TRACE_EXEC,
};
use std::fs;
use std::io::Cursor;
use std::mem::size_of;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

const PC98_BIOS_ROM_SIZE: usize = 96 * 1024;
const PC98_ITF_ROM_SIZE: usize = 32 * 1024;

fn make_temp_session_dir() -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!(
        "qutebee_d5_ipc_test_{}_{}",
        std::process::id(),
        nanos
    ));
    fs::create_dir_all(&dir).unwrap();

    fs::write(dir.join("bios.rom"), vec![0x90u8; PC98_BIOS_ROM_SIZE]).unwrap();
    let mut itf = vec![0x90u8; PC98_ITF_ROM_SIZE];
    // Reset vector -> F800:0000
    itf[0x7FF0..0x7FF5].copy_from_slice(&[0xEA, 0x00, 0x00, 0x00, 0xF8]);
    // F800:0000: NOP; NOP; JMP $-2
    itf[0x0000..0x0004].copy_from_slice(&[0x90, 0x90, 0xEB, 0xFC]);
    fs::write(dir.join("itf.rom"), &itf).unwrap();

    let cfg = r#"
[machine]
clock_mhz = 10.0

[machine.pc98]
bios_rom = "./bios.rom"
itf_rom = "./itf.rom"
cpu = "v30"
enable_sound86 = false
"#;
    fs::write(dir.join("config.toml"), cfg).unwrap();
    dir
}

#[test]
fn ipc_framing_and_session_dispatch_roundtrip() {
    let dir = make_temp_session_dir();
    let mut session = DebugSession::from_config(
        &dir.join("config.toml"),
        DebugSessionOptions {
            load: HeadlessLoadOptions {
                disk_readonly: true,
                skip_sf2: true,
                disable_audio_synth: true,
                ..HeadlessLoadOptions::default()
            },
            archive_capacity: 4,
        },
    )
    .unwrap();

    // 1. Control state wire roundtrip
    let st = IpcControlState {
        mode: IPC_MODE_PAUSED,
        client_connected: 1,
        cs: 0xF800,
        ip: 0x0002,
        last_stop_reason: 3,
        last_break_id: 7,
        frame_number: 42,
        total_cycles: 123_456,
    };
    assert_eq!(IpcControlState::decode(&st.encode()).unwrap(), st);

    // 2. Wire framing read/write roundtrip
    let mut wire = Cursor::new(Vec::<u8>::new());
    let sample_req = IpcFrame::request(OP_STEP_FRAME, 1u32.to_le_bytes().to_vec());
    write_frame(&mut wire, &sample_req).unwrap();
    wire.set_position(0);
    assert_eq!(read_frame(&mut wire).unwrap(), Some(sample_req));
    assert_eq!(read_frame(&mut wire).unwrap(), None);

    // 3. Step instruction & snapshot
    let mut preview_count = 0usize;
    let res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_STEP_INSTRUCTION, Vec::new()),
        0,
        &mut |_| preview_count += 1,
    );
    assert_eq!(res.status, IPC_OK);
    assert_eq!(res.payload.len(), 32);

    let snap_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_SNAPSHOT, Vec::new()),
        0,
        &mut |_| {},
    );
    assert_eq!(snap_res.status, IPC_OK);
    assert_eq!(snap_res.payload.len(), size_of::<SystemSnapshot>());

    // 4. Patch AX register & verify via snapshot
    let patch = CpuRegPatch {
        mask: CPU_PATCH_AX,
        ax: 0xBEEF,
        ..CpuRegPatch::default()
    };
    let patch_bytes = unsafe {
        std::slice::from_raw_parts(
            (&patch as *const CpuRegPatch).cast::<u8>(),
            size_of::<CpuRegPatch>(),
        )
    };
    let patch_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_SET_CPU_REGS, patch_bytes.to_vec()),
        0,
        &mut |_| {},
    );
    assert_eq!(patch_res.status, IPC_OK);
    assert_eq!(session.snapshot().cpu.ax, 0xBEEF);

    // 5. Poke / Peek / Search / TVRAM / Disassemble
    let mut poke_payload = 0x0000_0700u32.to_le_bytes().to_vec();
    poke_payload.extend_from_slice(b"QBIPC");
    assert_eq!(
        dispatch_session_command(
            &mut session,
            &IpcFrame::request(OP_POKE_PHYS, poke_payload),
            0,
            &mut |_| {},
        )
        .status,
        IPC_OK
    );

    let mut peek_payload = 0x0000_0700u32.to_le_bytes().to_vec();
    peek_payload.extend_from_slice(&5u32.to_le_bytes());
    let peek_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_PEEK_PHYS, peek_payload),
        0,
        &mut |_| {},
    );
    assert_eq!(peek_res.status, IPC_OK);
    assert_eq!(peek_res.payload, b"QBIPC");

    let mut search_payload = Vec::new();
    search_payload.extend_from_slice(&0x0000_0600u32.to_le_bytes());
    search_payload.extend_from_slice(&0x0000_0800u32.to_le_bytes());
    search_payload.extend_from_slice(&8u32.to_le_bytes());
    search_payload.extend_from_slice(&5u32.to_le_bytes());
    search_payload.push(0); // no mask
    search_payload.extend_from_slice(b"QBIPC");
    let search_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_SEARCH_MEMORY, search_payload),
        0,
        &mut |_| {},
    );
    assert_eq!(search_res.status, IPC_OK);
    assert_eq!(
        u32::from_le_bytes(search_res.payload[0..4].try_into().unwrap()),
        1
    );
    assert_eq!(
        u32::from_le_bytes(search_res.payload[4..8].try_into().unwrap()),
        0x0000_0700
    );

    let tvram_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_READ_TVRAM, Vec::new()),
        0,
        &mut |_| {},
    );
    assert_eq!(tvram_res.status, IPC_OK);
    assert_eq!(tvram_res.payload.len(), 0x4000);

    let mut dis_payload = Vec::new();
    dis_payload.extend_from_slice(&0xF800u16.to_le_bytes());
    dis_payload.extend_from_slice(&0x0000u16.to_le_bytes());
    dis_payload.extend_from_slice(&2u32.to_le_bytes());
    let dis_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_DISASSEMBLE, dis_payload),
        0,
        &mut |_| {},
    );
    assert_eq!(dis_res.status, IPC_OK);
    let dis_text = String::from_utf8(dis_res.payload).unwrap();
    assert!(dis_text.contains("F800:0000\t90\tnop"));

    // 6. Breakpoint add/list/hit/clear & trace configure/stats
    let mut bp_spec = vec![0u8; 40];
    bp_spec[0..4].copy_from_slice(&1u32.to_le_bytes()); // ExecCsIp
    bp_spec[6] = 1; // enabled
    bp_spec[20..22].copy_from_slice(&0xF800u16.to_le_bytes());
    bp_spec[22..24].copy_from_slice(&0x0001u16.to_le_bytes());
    let add_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_BP_ADD, bp_spec),
        0,
        &mut |_| {},
    );
    assert_eq!(add_res.status, IPC_OK);
    let bp_id = u32::from_le_bytes(add_res.payload[0..4].try_into().unwrap());
    assert!(bp_id >= 1);

    let list_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_BP_LIST, Vec::new()),
        0,
        &mut |_| {},
    );
    assert_eq!(list_res.status, IPC_OK);
    assert_eq!(
        u32::from_le_bytes(list_res.payload[0..4].try_into().unwrap()),
        1
    );

    let mut tr_cfg = Vec::new();
    tr_cfg.extend_from_slice(&TRACE_EXEC.to_le_bytes());
    tr_cfg.extend_from_slice(&64u32.to_le_bytes());
    assert_eq!(
        dispatch_session_command(
            &mut session,
            &IpcFrame::request(OP_TRACE_CONFIGURE, tr_cfg),
            0,
            &mut |_| {},
        )
        .status,
        IPC_OK
    );

    let mut run_payload = Vec::new();
    run_payload.extend_from_slice(&1000u64.to_le_bytes());
    run_payload.extend_from_slice(&0u32.to_le_bytes());
    let run_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_RUN_CYCLES, run_payload),
        0,
        &mut |_| {},
    );
    assert_eq!(run_res.status, IPC_OK);
    let stop_reason = u32::from_le_bytes(run_res.payload[24..28].try_into().unwrap());
    let hit_id = u32::from_le_bytes(run_res.payload[28..32].try_into().unwrap());
    assert_eq!(stop_reason, 3); // ObserverBreak
    assert_eq!(hit_id, bp_id);

    let stats_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_TRACE_STATS, Vec::new()),
        0,
        &mut |_| {},
    );
    assert_eq!(stats_res.status, IPC_OK);
    assert_eq!(stats_res.payload.len(), 56);

    assert_eq!(
        dispatch_session_command(
            &mut session,
            &IpcFrame::request(OP_BP_CLEAR_ALL, Vec::new()),
            0,
            &mut |_| {},
        )
        .status,
        IPC_OK
    );

    // 7. Step frame invokes preview callback
    let step_res = dispatch_session_command(
        &mut session,
        &IpcFrame::request(OP_STEP_FRAME, 0u32.to_le_bytes().to_vec()),
        0,
        &mut |_| preview_count += 1,
    );
    assert_eq!(step_res.status, IPC_OK);
    assert_eq!(preview_count, 1);

    let _ = fs::remove_dir_all(&dir);
}
