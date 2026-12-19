// SPDX-License-Identifier: GPL-2.0-or-later
//
// C-ABI-friendly `#[repr(C)]` Plain-Old-Data (POD) machine state snapshots.
// Every struct uses only fixed-width primitive integers, `f64`, and fixed-size arrays
// (no `bool`, `Option`, `usize`, `Vec`, or `String`) so `src-ffi` / `cbindgen` can
// expose them directly across `extern "C"` boundaries.

/// Monotonic ABI version for `#[repr(C)]` snapshot structs consumed by `src-ffi` / `cbindgen`.
/// Increment whenever any field type, ordering, or size changes in this module.
pub const SNAPSHOT_ABI_VERSION: u32 = 1;

/// C-Bus slot count mirrored as a constant for fixed-size POD arrays.
pub const SNAPSHOT_CBUS_MAX_SLOTS: usize = 8;

/// Sentinel value for `irq` / `dma_channel` fields when none is assigned.
pub const SNAPSHOT_NONE_U8: u8 = 0xFF;

/// CPU model identifier in `CpuSnapshot::cpu_model`.
pub const CPU_MODEL_V30: u8 = 0;
pub const CPU_MODEL_I286: u8 = 1;

/// C-Bus device kind identifier in `CbusSlotSnapshot::kind`.
pub const CBUS_KIND_EMPTY: u8 = 0;
pub const CBUS_KIND_SOUND86: u8 = 1;
pub const CBUS_KIND_SASI: u8 = 2;
pub const CBUS_KIND_IDE: u8 = 3;
pub const CBUS_KIND_MPU98II: u8 = 4;
pub const CBUS_KIND_CUSTOM: u8 = 5;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SegmentCacheSnapshot {
    pub base: u32,
    pub limit: u16,
    pub access: u8,
    pub valid: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DescriptorTableSnapshot {
    pub base: u32,
    pub limit: u16,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CpuSnapshot {
    pub ax: u16,
    pub cx: u16,
    pub dx: u16,
    pub bx: u16,
    pub sp: u16,
    pub bp: u16,
    pub si: u16,
    pub di: u16,
    pub es: u16,
    pub cs: u16,
    pub ss: u16,
    pub ds: u16,
    pub ip: u16,
    pub first_ip: u16,
    pub flags: u16,
    pub msw: u16,
    pub ldtr: u16,
    pub tr: u16,
    /// `0 = V30`, `1 = I286`.
    pub cpu_model: u8,
    pub cpl: u8,
    pub hlt_state: u8,
    pub trap_toggle: u8,
    pub protected_mode: u8,
    pub rep_type: u8,
    pub prefetch_len: u8,
    pub _pad0: u8,
    pub prefetch_bytes: [u8; 6],
    pub _pad1: u16,
    pub phys_pc: u32,
    pub gdtr: DescriptorTableSnapshot,
    pub idtr: DescriptorTableSnapshot,
    /// `[ES, CS, SS, DS]` hidden segment descriptor caches.
    pub seg_cache: [SegmentCacheSnapshot; 4],
    pub ldtr_cache: SegmentCacheSnapshot,
    pub tr_cache: SegmentCacheSnapshot,
    pub cycles: u64,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PicUnitSnapshot {
    pub imr: u8,
    pub irr: u8,
    pub isr: u8,
    pub irq_line: u8,
    pub icw: [u8; 5],
    pub icw_step: u8,
    pub int_offset: u8,
    pub read_mode: u8,
    pub priority_base: u8,
    pub special_mask_mode: u8,
    pub poll_mode: u8,
    pub _pad: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PicSnapshot {
    pub master: PicUnitSnapshot,
    pub slave: PicUnitSnapshot,
    pub irq_raised: [u64; 16],
    pub irq_delivered: [u64; 16],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PitChannelSnapshot {
    pub reload: u32,
    pub pending_reload: u32,
    pub counter: i32,
    pub latch: u16,
    pub mode: u8,
    pub rl_mode: u8,
    pub rw_flipflop: u8,
    pub latched: u8,
    pub output: u8,
    pub gate: u8,
    pub active: u8,
    pub fired: u8,
    pub waiting_trigger: u8,
    pub waiting_initial_load: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct PitSnapshot {
    pub channels: [PitChannelSnapshot; 3],
    pub base_freq_hz: f64,
    pub cpu_freq_hz: u64,
    pub is_8mhz: u8,
    pub _pad: [u8; 7],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DmacChannelSnapshot {
    pub page: u32,
    pub addr: u32,
    pub reload_addr: u32,
    pub count: u16,
    pub reload_count: u16,
    pub addr_inc: i8,
    pub mode: u8,
    pub autoinit: u8,
    pub masked: u8,
    pub dreq: u8,
    pub terminal: u8,
    pub bound: u8,
    pub _pad: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DmacSnapshot {
    pub channels: [DmacChannelSnapshot; 4],
    pub flipflop: u8,
    pub command: u8,
    pub dma_1mb_boundary: u8,
    pub controller_disabled: u8,
    pub _pad: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct PpiSnapshot {
    pub sys_port_c: u8,
    pub beep_muted: u8,
    pub printer_data_latch: u8,
    pub printer_port_c: u8,
    pub printer_is_8mhz: u8,
    pub printer_is_v30: u8,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SysIoSnapshot {
    pub dipsw: [u8; 3],
    pub beep_vol: u8,
    pub memsw: [u8; 8],
    pub nmi_enabled: u8,
    pub a20_enabled: u8,
    pub itf_bank: u8,
    pub mem_hole_15m: u8,
    pub bank_80000: u8,
    pub bank_a0000: u8,
    pub port0439: u8,
    pub port043b: u8,
    pub port0467: u8,
    pub ext_mem_128k_blocks: u8,
    pub msw_accessable: u8,
    pub _pad: u8,
    pub ext_mem_kb: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GdcUnitSnapshot {
    pub csrw: u32,
    pub _pad0: u32,
    pub drawing_until_cycle: u64,
    pub sync: [u8; 8],
    pub scroll: [u8; 16],
    pub csrform: [u8; 3],
    pub pitch: u8,
    pub cmd: u8,
    pub fifo_len: u8,
    pub display_enabled: u8,
    pub drawing_busy: u8,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct GrcgSnapshot {
    pub modereg: u8,
    pub tile: [u8; 4],
    pub tile_counter: u8,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EgcSnapshot {
    pub access: u16,
    pub fgbg: u16,
    pub ope: u16,
    pub fg: u16,
    pub bg: u16,
    pub sft: u16,
    pub leng: u16,
    pub mask: [u8; 2],
    pub enabled: u8,
    pub active: u8,
    pub func: u8,
    pub _pad: u8,
    pub remain: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct GdcSnapshot {
    pub master: GdcUnitSnapshot,
    pub slave: GdcUnitSnapshot,
    pub grcg: GrcgSnapshot,
    pub egc: EgcSnapshot,
    pub scanline: u32,
    pub v_total: u32,
    pub v_blank: u32,
    pub vsync_count: u32,
    pub h_freq_hz: f64,
    pub v_freq_hz: f64,
    pub in_vsync: u8,
    pub in_hsync: u8,
    pub vsync_irq_armed: u8,
    pub mode_ff1: u8,
    pub mode_ff2: u8,
    pub crt15khz: u8,
    pub disp_bank: u8,
    pub access_bank: u8,
    pub pal_index: u8,
    pub degpal: [u8; 4],
    pub crtc_pl: u8,
    pub crtc_bl: u8,
    pub crtc_cl: u8,
    pub crtc_ssl: u8,
    pub crtc_sur: u8,
    pub crtc_sdr: u8,
    pub _pad0: u8,
    /// Analog 16-color palette entries `[index][0=G, 1=R, 2=B]` (`0..=15`).
    pub anapal_grb: [[u8; 3]; 16],
    /// Explicit tail padding for 8-byte struct alignment (keeps `sizeof == 232` with no uninit bytes).
    pub _pad1: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Sound86StatusSnapshot {
    pub enabled: u8,
    pub irq: u8,
    pub opna_status: u8,
    pub opna_reg27: u8,
    pub opna_timer_a_running: u8,
    pub opna_timer_b_running: u8,
    pub opna_intr_bits: u8,
    pub pcm86_fifo: u8,
    pub pcm86_extfunc: u8,
    pub pcm86_dactrl: u8,
    pub pcm86_irqflag: u8,
    pub _pad: u8,
    pub pcm86_realbuf: i32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mpu98iiStatusSnapshot {
    pub enabled: u8,
    pub irq: u8,
    pub uart_mode: u8,
    /// `0 = GM`, `1 = GS`, `2 = XG`.
    pub midi_mode: u8,
    pub irq_asserted: u8,
    pub clock_to_host: u8,
    pub base_port: u16,
    pub tempo: u8,
    pub sf2_loaded: u8,
    pub timebase: u16,
    pub rx_fifo_len: u16,
    pub _pad: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct SasiStatusSnapshot {
    pub phase: u8,
    pub ocr: u8,
    pub stat: u8,
    pub error: u8,
    pub unit: u8,
    pub isrint: u8,
    pub drive0_mounted: u8,
    pub drive1_mounted: u8,
    pub sector: u32,
    pub blocks: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IdeStatusSnapshot {
    pub phase: u8,
    pub selected_drive: u8,
    pub ctrl: u8,
    pub irq_pending: u8,
    pub bank: [u8; 2],
    pub status_master: u8,
    pub status_slave: u8,
    pub error_master: u8,
    pub error_slave: u8,
    pub _pad: u16,
    pub cur_lba: u32,
    pub sectors_remaining: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CbusSlotSnapshot {
    pub slot_id: u8,
    /// `CBUS_KIND_*` constant.
    pub kind: u8,
    pub enabled: u8,
    /// Assigned IRQ (`0..=15`) or `SNAPSHOT_NONE_U8` (`0xFF`).
    pub irq: u8,
    /// Assigned DMA channel (`0..=3`) or `SNAPSHOT_NONE_U8` (`0xFF`).
    pub dma_channel: u8,
    pub port_count: u8,
    pub _pad: u16,
    pub port_first: u16,
    pub port_last: u16,
    pub ext_rom_base: u32,
    pub ext_rom_size: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CbusSnapshot {
    pub slot_count: u8,
    pub _pad: [u8; 7],
    pub slots: [CbusSlotSnapshot; SNAPSHOT_CBUS_MAX_SLOTS],
    /// Wired-OR slot assertion bitmask per IRQ (`0..16`).
    pub irq_lines: [u8; 16],
    pub sound86: Sound86StatusSnapshot,
    pub mpu98ii: Mpu98iiStatusSnapshot,
    pub sasi: SasiStatusSnapshot,
    pub ide: IdeStatusSnapshot,
}

/// Complete POD machine state snapshot captured without side effects.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct SystemSnapshot {
    pub frame_number: u64,
    pub total_cycles: u64,
    pub cpu_freq_hz: u64,
    pub target_frame_rate_hz: f64,
    pub io_wait_enabled: u8,
    pub _pad: [u8; 7],
    pub cpu: CpuSnapshot,
    pub pic: PicSnapshot,
    pub pit: PitSnapshot,
    pub dmac: DmacSnapshot,
    pub ppi: PpiSnapshot,
    pub sys_io: SysIoSnapshot,
    /// Explicit alignment padding before 8-byte-aligned `gdc` (offset `692..696`).
    pub _pad_gdc: u32,
    pub gdc: GdcSnapshot,
    pub cbus: CbusSnapshot,
    /// Explicit tail padding for 8-byte alignment (offset `1180..1184`).
    pub _pad_tail: u32,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::mem::{align_of, offset_of, size_of};

    fn assert_pod<T: Copy + Clone + Default>() {}

    #[test]
    fn snapshot_types_are_copy_pod_and_non_empty() {
        assert_pod::<SegmentCacheSnapshot>();
        assert_pod::<DescriptorTableSnapshot>();
        assert_pod::<CpuSnapshot>();
        assert_pod::<PicUnitSnapshot>();
        assert_pod::<PicSnapshot>();
        assert_pod::<PitChannelSnapshot>();
        assert_pod::<PitSnapshot>();
        assert_pod::<DmacChannelSnapshot>();
        assert_pod::<DmacSnapshot>();
        assert_pod::<PpiSnapshot>();
        assert_pod::<SysIoSnapshot>();
        assert_pod::<GdcUnitSnapshot>();
        assert_pod::<GrcgSnapshot>();
        assert_pod::<EgcSnapshot>();
        assert_pod::<GdcSnapshot>();
        assert_pod::<Sound86StatusSnapshot>();
        assert_pod::<Mpu98iiStatusSnapshot>();
        assert_pod::<SasiStatusSnapshot>();
        assert_pod::<IdeStatusSnapshot>();
        assert_pod::<CbusSlotSnapshot>();
        assert_pod::<CbusSnapshot>();
        assert_pod::<SystemSnapshot>();
        assert_eq!(SNAPSHOT_ABI_VERSION, 1);
        assert!(size_of::<SystemSnapshot>() > 0);
        assert_eq!(align_of::<SystemSnapshot>(), 8);
    }

    #[test]
    fn snapshot_c_abi_alignment_and_field_order_invariants() {
        // Every top-level POD section must be 8-byte aligned or cleanly packed without
        // platform-dependent `usize` / `bool` / `Option` types.
        assert_eq!(size_of::<SegmentCacheSnapshot>(), 8);
        assert_eq!(size_of::<DescriptorTableSnapshot>(), 8);
        assert_eq!(align_of::<CpuSnapshot>(), 8);
        assert_eq!(align_of::<PicSnapshot>(), 8);
        assert_eq!(align_of::<PitSnapshot>(), 8);
        assert_eq!(align_of::<DmacSnapshot>(), 4);
        assert_eq!(align_of::<PpiSnapshot>(), 2);
        assert_eq!(align_of::<SysIoSnapshot>(), 4);
        assert_eq!(align_of::<GdcSnapshot>(), 8);
        assert_eq!(align_of::<CbusSnapshot>(), 4);

        // Verify key header field offsets on `SystemSnapshot` stay stable for `src-ffi`.
        assert_eq!(offset_of!(SystemSnapshot, frame_number), 0);
        assert_eq!(offset_of!(SystemSnapshot, total_cycles), 8);
        assert_eq!(offset_of!(SystemSnapshot, cpu_freq_hz), 16);
        assert_eq!(offset_of!(SystemSnapshot, target_frame_rate_hz), 24);
        assert_eq!(offset_of!(SystemSnapshot, io_wait_enabled), 32);
        assert_eq!(offset_of!(SystemSnapshot, cpu), 40);
        assert_eq!(offset_of!(CpuSnapshot, ax), 0);
        assert_eq!(offset_of!(CpuSnapshot, ip), 24);
        assert_eq!(offset_of!(CpuSnapshot, flags), 28);
    }

    #[test]
    fn snapshot_has_no_implicit_padding_bytes() {
        assert_eq!(size_of::<GdcSnapshot>(), 232);
        assert_eq!(offset_of!(GdcSnapshot, _pad1), 228);

        assert_eq!(size_of::<SystemSnapshot>(), 1184);
        assert_eq!(offset_of!(SystemSnapshot, sys_io), 664);
        assert_eq!(offset_of!(SystemSnapshot, _pad_gdc), 692);
        assert_eq!(offset_of!(SystemSnapshot, gdc), 696);
        assert_eq!(offset_of!(SystemSnapshot, cbus), 928);
        assert_eq!(offset_of!(SystemSnapshot, _pad_tail), 1180);

        let sum_top_level = size_of::<u64>() * 3
            + size_of::<f64>()
            + size_of::<u8>()
            + size_of::<[u8; 7]>()
            + size_of::<CpuSnapshot>()
            + size_of::<PicSnapshot>()
            + size_of::<PitSnapshot>()
            + size_of::<DmacSnapshot>()
            + size_of::<PpiSnapshot>()
            + size_of::<SysIoSnapshot>()
            + size_of::<u32>()
            + size_of::<GdcSnapshot>()
            + size_of::<CbusSnapshot>()
            + size_of::<u32>();
        assert_eq!(size_of::<SystemSnapshot>(), sum_top_level);
    }
}
