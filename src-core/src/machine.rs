// SPDX-License-Identifier: GPL-2.0-or-later

pub mod modules;
pub mod observer;
pub mod snapshot;

mod cbus;
mod chipset;
mod cpu;
mod data_bus;
mod debug_probe;
mod machine_definition;
mod machine_impl;
mod memory_map;
mod ports;
mod timing;

#[cfg(test)]
mod pc98_tests;

pub use cbus::{CbusAction, CbusDevice, CbusDeviceKind, CbusIoCtx, CbusSlotId, CbusSlotInfo};
pub use chipset::pc98_sys::PC98_DEFAULT_DIPSW;
pub use chipset::upd4990::{RtcClockSource, RtcDateTime};
pub use cpu::{
    CpuModel, CpuRegPatch, CPU_PATCH_AX, CPU_PATCH_BP, CPU_PATCH_BX, CPU_PATCH_CS, CPU_PATCH_CX,
    CPU_PATCH_DI, CPU_PATCH_DS, CPU_PATCH_DX, CPU_PATCH_ES, CPU_PATCH_FLAGS, CPU_PATCH_IP,
    CPU_PATCH_SI, CPU_PATCH_SP, CPU_PATCH_SS,
};
pub use debug_probe::{
    DebugProbe, DiagnosticCapture, DiagnosticHotspot, DiagnosticIoEntry, DiagnosticProfileSummary,
    DiagnosticSoftInt, PROFILE_FRAMES,
};
pub use machine_definition::{
    AudioVolumeConfig, Machine, MachineConfig, Pc98Config, Pc98FddImage, ResetKind,
};
pub use memory_map::PC98_DEFAULT_MEMSW;
pub use modules::audio::{
    pc98_mpu98ii::Mpu98iiStatus,
    sf2_synth::{
        clear_sf2_cache, load_sf2_file, probe_sf2_file, LoadedSoundFont, MidiDecodedEvent,
        MidiEventRecord, MidiMode, MidiRawByteRecord, Sf2Metadata,
    },
};
pub use modules::video::pc98_gdc::GdcTimingParams;
pub use observer::{
    DmaDirection, DmaTransferEvent, ExecutionLimit, ExecutionObserver, InstructionEvent,
    InstructionPostEvent, IoAccessEvent, IoTarget, IrqDeliveredEvent, IrqEvent, MemoryAccessEvent,
    NoopObserver, ObserverControl, RunOptions, RunResult, SoftwareIntEvent, StopReason,
};
pub use ports::PortsCalleeId;
pub use snapshot::{
    CbusSlotSnapshot, CbusSnapshot, CpuSnapshot, DescriptorTableSnapshot, DmacChannelSnapshot,
    DmacSnapshot, EgcSnapshot, GdcSnapshot, GdcUnitSnapshot, GrcgSnapshot, IdeStatusSnapshot,
    Mpu98iiStatusSnapshot, PicSnapshot, PicUnitSnapshot, PitChannelSnapshot, PitSnapshot,
    PpiSnapshot, SasiStatusSnapshot, SegmentCacheSnapshot, Sound86StatusSnapshot, SysIoSnapshot,
    SystemSnapshot, CBUS_KIND_CUSTOM, CBUS_KIND_EMPTY, CBUS_KIND_IDE, CBUS_KIND_MPU98II,
    CBUS_KIND_SASI, CBUS_KIND_SOUND86, CPU_MODEL_I286, CPU_MODEL_V30, SNAPSHOT_ABI_VERSION,
    SNAPSHOT_CBUS_MAX_SLOTS, SNAPSHOT_NONE_U8,
};
pub use timing::Timing;
