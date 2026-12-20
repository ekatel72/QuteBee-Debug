// SPDX-License-Identifier: GPL-2.0-or-later

pub mod breakpoints;
pub mod config_loader;
pub mod disasm;
pub mod frame_archive;
pub mod ipc_protocol;
pub mod memory_search;
pub mod session;
pub mod trace;
pub mod wire;

pub use breakpoints::{
    Breakpoint, BreakpointKind, BreakpointTable, IoTargetFilter, ObserverTier, ACCESS_READ,
    ACCESS_READ_WRITE, ACCESS_WRITE, INTERNAL_STEP_OVER_BP_ID,
};
pub use config_loader::{
    load_machine_config, load_machine_config_from_str, HeadlessLoadOptions, LoadedMachineConfig,
};
pub use disasm::{decode_one, disassemble_from_core, is_step_over_bytes, DisasmInstruction};
pub use frame_archive::{FrameArchive, FrameArchiveExportSummary};
pub use ipc_protocol::{
    dispatch_session_command, encode_hello_response, read_frame, stop_reason_to_wire, write_frame,
    IpcControlState, IpcFrame, IPC_HEADER_SIZE, IPC_MAGIC, IPC_MODE_EXTERNAL_STEPPING,
    IPC_MODE_FREE_RUN, IPC_MODE_PAUSED, IPC_OK, IPC_VERSION,
};
pub use memory_search::{search_memory_phys, search_memory_seg_off, MAX_PHYS_ADDR_END};
pub use qutebee_core::emu_api::{
    AudioVolumeConfig, CpuModel, CpuRegPatch, DiskActivityKind, EmuCore, ExecutionObserver,
    FrameBuffer, FrameCaptureOptions, FrameOutput, HddGeometry, HddImage, NoopObserver,
    ObserverControl, ResetKind, RtcClockSource, RtcDateTime, RunOptions, RunResult, StopReason,
    SystemSnapshot, CPU_PATCH_AX, CPU_PATCH_BP, CPU_PATCH_BX, CPU_PATCH_CS, CPU_PATCH_CX,
    CPU_PATCH_DI, CPU_PATCH_DS, CPU_PATCH_DX, CPU_PATCH_ES, CPU_PATCH_FLAGS, CPU_PATCH_IP,
    CPU_PATCH_SI, CPU_PATCH_SP, CPU_PATCH_SS, PC98_GRAM_PLANE_SIZE, SNAPSHOT_ABI_VERSION,
};
pub use session::{DebugSession, DebugSessionOptions};
pub use trace::{
    TraceDmaEntry, TraceExecEntry, TraceIntEntry, TraceIoEntry, TraceRecorder, TraceStats,
    TRACE_ALL, TRACE_DMA, TRACE_DMA_READ_FROM_MEM, TRACE_DMA_VERIFY, TRACE_DMA_WRITE_TO_MEM,
    TRACE_EXEC, TRACE_INT, TRACE_INT_IRQ_DELIVERED, TRACE_INT_IRQ_RAISED, TRACE_INT_SOFTWARE,
    TRACE_IO, TRACE_IO_TARGET_CBUS, TRACE_IO_TARGET_ONBOARD, TRACE_IO_TARGET_UNMAPPED, TRACE_NONE,
};
