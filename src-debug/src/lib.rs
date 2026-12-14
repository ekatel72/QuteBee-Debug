// SPDX-License-Identifier: GPL-2.0-or-later

pub mod config_loader;
pub mod frame_archive;
pub mod session;

pub use config_loader::{
    load_machine_config, load_machine_config_from_str, HeadlessLoadOptions, LoadedMachineConfig,
};
pub use frame_archive::{FrameArchive, FrameArchiveExportSummary};
pub use qutebee_core::emu_api::{
    AudioVolumeConfig, CpuModel, CpuRegPatch, DiskActivityKind, EmuCore, ExecutionObserver,
    FrameBuffer, FrameCaptureOptions, FrameOutput, HddGeometry, HddImage, NoopObserver,
    ObserverControl, ResetKind, RtcClockSource, RtcDateTime, RunOptions, RunResult, StopReason,
    SystemSnapshot, CPU_PATCH_AX, CPU_PATCH_BP, CPU_PATCH_BX, CPU_PATCH_CS, CPU_PATCH_CX,
    CPU_PATCH_DI, CPU_PATCH_DS, CPU_PATCH_DX, CPU_PATCH_ES, CPU_PATCH_FLAGS, CPU_PATCH_IP,
    CPU_PATCH_SI, CPU_PATCH_SP, CPU_PATCH_SS, PC98_GRAM_PLANE_SIZE, SNAPSHOT_ABI_VERSION,
};
pub use session::{DebugSession, DebugSessionOptions};
