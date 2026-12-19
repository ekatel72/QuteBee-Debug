# SPDX-License-Identifier: GPL-2.0-or-later
from __future__ import annotations

import ctypes

from .types import (
    AccessKind,
    BreakpointInfo,
    BreakpointKind,
    RunResult,
    StopReason,
    TraceDmaDir,
    TraceDmaEntry,
    TraceExecEntry,
    TraceFlags,
    TraceIntEntry,
    TraceIntKind,
    TraceIoEntry,
    TraceStats,
)

SNAPSHOT_CBUS_MAX_SLOTS = 8
QB_TVRAM_SIZE = 0x4000
QB_GRAM_PLANE_SIZE = 0x8000

CPU_PATCH_AX = 1 << 0
CPU_PATCH_BX = 1 << 1
CPU_PATCH_CX = 1 << 2
CPU_PATCH_DX = 1 << 3
CPU_PATCH_SP = 1 << 4
CPU_PATCH_BP = 1 << 5
CPU_PATCH_SI = 1 << 6
CPU_PATCH_DI = 1 << 7
CPU_PATCH_ES = 1 << 8
CPU_PATCH_CS = 1 << 9
CPU_PATCH_SS = 1 << 10
CPU_PATCH_DS = 1 << 11
CPU_PATCH_IP = 1 << 12
CPU_PATCH_FLAGS = 1 << 13

QB_INT_FILTER_AH = 1 << 0
QB_INT_FILTER_AX = 1 << 1
QB_IRQ_TRIGGER_RAISED = 1 << 0
QB_IRQ_TRIGGER_DELIVERED = 1 << 1


class CSegmentCacheSnapshot(ctypes.Structure):
    _fields_ = [
        ("base", ctypes.c_uint32),
        ("limit", ctypes.c_uint16),
        ("access", ctypes.c_uint8),
        ("valid", ctypes.c_uint8),
    ]


class CDescriptorTableSnapshot(ctypes.Structure):
    _fields_ = [
        ("base", ctypes.c_uint32),
        ("limit", ctypes.c_uint16),
        ("_pad", ctypes.c_uint16),
    ]


class CCpuSnapshot(ctypes.Structure):
    _fields_ = [
        ("ax", ctypes.c_uint16),
        ("cx", ctypes.c_uint16),
        ("dx", ctypes.c_uint16),
        ("bx", ctypes.c_uint16),
        ("sp", ctypes.c_uint16),
        ("bp", ctypes.c_uint16),
        ("si", ctypes.c_uint16),
        ("di", ctypes.c_uint16),
        ("es", ctypes.c_uint16),
        ("cs", ctypes.c_uint16),
        ("ss", ctypes.c_uint16),
        ("ds", ctypes.c_uint16),
        ("ip", ctypes.c_uint16),
        ("first_ip", ctypes.c_uint16),
        ("flags", ctypes.c_uint16),
        ("msw", ctypes.c_uint16),
        ("ldtr", ctypes.c_uint16),
        ("tr", ctypes.c_uint16),
        ("cpu_model", ctypes.c_uint8),
        ("cpl", ctypes.c_uint8),
        ("hlt_state", ctypes.c_uint8),
        ("trap_toggle", ctypes.c_uint8),
        ("protected_mode", ctypes.c_uint8),
        ("rep_type", ctypes.c_uint8),
        ("prefetch_len", ctypes.c_uint8),
        ("_pad0", ctypes.c_uint8),
        ("prefetch_bytes", ctypes.c_uint8 * 6),
        ("_pad1", ctypes.c_uint16),
        ("phys_pc", ctypes.c_uint32),
        ("gdtr", CDescriptorTableSnapshot),
        ("idtr", CDescriptorTableSnapshot),
        ("seg_cache", CSegmentCacheSnapshot * 4),
        ("ldtr_cache", CSegmentCacheSnapshot),
        ("tr_cache", CSegmentCacheSnapshot),
        ("cycles", ctypes.c_uint64),
    ]


class CPicUnitSnapshot(ctypes.Structure):
    _fields_ = [
        ("imr", ctypes.c_uint8),
        ("irr", ctypes.c_uint8),
        ("isr", ctypes.c_uint8),
        ("irq_line", ctypes.c_uint8),
        ("icw", ctypes.c_uint8 * 5),
        ("icw_step", ctypes.c_uint8),
        ("int_offset", ctypes.c_uint8),
        ("read_mode", ctypes.c_uint8),
        ("priority_base", ctypes.c_uint8),
        ("special_mask_mode", ctypes.c_uint8),
        ("poll_mode", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8),
    ]


class CPicSnapshot(ctypes.Structure):
    _fields_ = [
        ("master", CPicUnitSnapshot),
        ("slave", CPicUnitSnapshot),
        ("irq_raised", ctypes.c_uint64 * 16),
        ("irq_delivered", ctypes.c_uint64 * 16),
    ]


class CPitChannelSnapshot(ctypes.Structure):
    _fields_ = [
        ("reload", ctypes.c_uint32),
        ("pending_reload", ctypes.c_uint32),
        ("counter", ctypes.c_int32),
        ("latch", ctypes.c_uint16),
        ("mode", ctypes.c_uint8),
        ("rl_mode", ctypes.c_uint8),
        ("rw_flipflop", ctypes.c_uint8),
        ("latched", ctypes.c_uint8),
        ("output", ctypes.c_uint8),
        ("gate", ctypes.c_uint8),
        ("active", ctypes.c_uint8),
        ("fired", ctypes.c_uint8),
        ("waiting_trigger", ctypes.c_uint8),
        ("waiting_initial_load", ctypes.c_uint8),
    ]


class CPitSnapshot(ctypes.Structure):
    _fields_ = [
        ("channels", CPitChannelSnapshot * 3),
        ("base_freq_hz", ctypes.c_double),
        ("cpu_freq_hz", ctypes.c_uint64),
        ("is_8mhz", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 7),
    ]


class CDmacChannelSnapshot(ctypes.Structure):
    _fields_ = [
        ("page", ctypes.c_uint32),
        ("addr", ctypes.c_uint32),
        ("reload_addr", ctypes.c_uint32),
        ("count", ctypes.c_uint16),
        ("reload_count", ctypes.c_uint16),
        ("addr_inc", ctypes.c_int8),
        ("mode", ctypes.c_uint8),
        ("autoinit", ctypes.c_uint8),
        ("masked", ctypes.c_uint8),
        ("dreq", ctypes.c_uint8),
        ("terminal", ctypes.c_uint8),
        ("bound", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8),
    ]


class CDmacSnapshot(ctypes.Structure):
    _fields_ = [
        ("channels", CDmacChannelSnapshot * 4),
        ("flipflop", ctypes.c_uint8),
        ("command", ctypes.c_uint8),
        ("dma_1mb_boundary", ctypes.c_uint8),
        ("controller_disabled", ctypes.c_uint8),
        ("_pad", ctypes.c_uint32),
    ]


class CPpiSnapshot(ctypes.Structure):
    _fields_ = [
        ("sys_port_c", ctypes.c_uint8),
        ("beep_muted", ctypes.c_uint8),
        ("printer_data_latch", ctypes.c_uint8),
        ("printer_port_c", ctypes.c_uint8),
        ("printer_is_8mhz", ctypes.c_uint8),
        ("printer_is_v30", ctypes.c_uint8),
        ("_pad", ctypes.c_uint16),
    ]


class CSysIoSnapshot(ctypes.Structure):
    _fields_ = [
        ("dipsw", ctypes.c_uint8 * 3),
        ("beep_vol", ctypes.c_uint8),
        ("memsw", ctypes.c_uint8 * 8),
        ("nmi_enabled", ctypes.c_uint8),
        ("a20_enabled", ctypes.c_uint8),
        ("itf_bank", ctypes.c_uint8),
        ("mem_hole_15m", ctypes.c_uint8),
        ("bank_80000", ctypes.c_uint8),
        ("bank_a0000", ctypes.c_uint8),
        ("port0439", ctypes.c_uint8),
        ("port043b", ctypes.c_uint8),
        ("port0467", ctypes.c_uint8),
        ("ext_mem_128k_blocks", ctypes.c_uint8),
        ("msw_accessable", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8),
        ("ext_mem_kb", ctypes.c_uint32),
    ]


class CGdcUnitSnapshot(ctypes.Structure):
    _fields_ = [
        ("csrw", ctypes.c_uint32),
        ("_pad0", ctypes.c_uint32),
        ("drawing_until_cycle", ctypes.c_uint64),
        ("sync", ctypes.c_uint8 * 8),
        ("scroll", ctypes.c_uint8 * 16),
        ("csrform", ctypes.c_uint8 * 3),
        ("pitch", ctypes.c_uint8),
        ("cmd", ctypes.c_uint8),
        ("fifo_len", ctypes.c_uint8),
        ("display_enabled", ctypes.c_uint8),
        ("drawing_busy", ctypes.c_uint8),
    ]


class CGrcgSnapshot(ctypes.Structure):
    _fields_ = [
        ("modereg", ctypes.c_uint8),
        ("tile", ctypes.c_uint8 * 4),
        ("tile_counter", ctypes.c_uint8),
        ("_pad", ctypes.c_uint16),
    ]


class CEgcSnapshot(ctypes.Structure):
    _fields_ = [
        ("access", ctypes.c_uint16),
        ("fgbg", ctypes.c_uint16),
        ("ope", ctypes.c_uint16),
        ("fg", ctypes.c_uint16),
        ("bg", ctypes.c_uint16),
        ("sft", ctypes.c_uint16),
        ("leng", ctypes.c_uint16),
        ("mask", ctypes.c_uint8 * 2),
        ("enabled", ctypes.c_uint8),
        ("active", ctypes.c_uint8),
        ("func", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8),
        ("remain", ctypes.c_uint32),
    ]


class CGdcSnapshot(ctypes.Structure):
    _fields_ = [
        ("master", CGdcUnitSnapshot),
        ("slave", CGdcUnitSnapshot),
        ("grcg", CGrcgSnapshot),
        ("egc", CEgcSnapshot),
        ("scanline", ctypes.c_uint32),
        ("v_total", ctypes.c_uint32),
        ("v_blank", ctypes.c_uint32),
        ("vsync_count", ctypes.c_uint32),
        ("h_freq_hz", ctypes.c_double),
        ("v_freq_hz", ctypes.c_double),
        ("in_vsync", ctypes.c_uint8),
        ("in_hsync", ctypes.c_uint8),
        ("vsync_irq_armed", ctypes.c_uint8),
        ("mode_ff1", ctypes.c_uint8),
        ("mode_ff2", ctypes.c_uint8),
        ("crt15khz", ctypes.c_uint8),
        ("disp_bank", ctypes.c_uint8),
        ("access_bank", ctypes.c_uint8),
        ("pal_index", ctypes.c_uint8),
        ("degpal", ctypes.c_uint8 * 4),
        ("crtc_pl", ctypes.c_uint8),
        ("crtc_bl", ctypes.c_uint8),
        ("crtc_cl", ctypes.c_uint8),
        ("crtc_ssl", ctypes.c_uint8),
        ("crtc_sur", ctypes.c_uint8),
        ("crtc_sdr", ctypes.c_uint8),
        ("_pad0", ctypes.c_uint8),
        ("anapal_grb", (ctypes.c_uint8 * 3) * 16),
        ("_pad1", ctypes.c_uint32),
    ]


class CSound86StatusSnapshot(ctypes.Structure):
    _fields_ = [
        ("enabled", ctypes.c_uint8),
        ("irq", ctypes.c_uint8),
        ("opna_status", ctypes.c_uint8),
        ("opna_reg27", ctypes.c_uint8),
        ("opna_timer_a_running", ctypes.c_uint8),
        ("opna_timer_b_running", ctypes.c_uint8),
        ("opna_intr_bits", ctypes.c_uint8),
        ("pcm86_fifo", ctypes.c_uint8),
        ("pcm86_extfunc", ctypes.c_uint8),
        ("pcm86_dactrl", ctypes.c_uint8),
        ("pcm86_irqflag", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8),
        ("pcm86_realbuf", ctypes.c_int32),
    ]


class CMpu98iiStatusSnapshot(ctypes.Structure):
    _fields_ = [
        ("enabled", ctypes.c_uint8),
        ("irq", ctypes.c_uint8),
        ("uart_mode", ctypes.c_uint8),
        ("midi_mode", ctypes.c_uint8),
        ("irq_asserted", ctypes.c_uint8),
        ("clock_to_host", ctypes.c_uint8),
        ("base_port", ctypes.c_uint16),
        ("tempo", ctypes.c_uint8),
        ("sf2_loaded", ctypes.c_uint8),
        ("timebase", ctypes.c_uint16),
        ("rx_fifo_len", ctypes.c_uint16),
        ("_pad", ctypes.c_uint16),
    ]


class CSasiStatusSnapshot(ctypes.Structure):
    _fields_ = [
        ("phase", ctypes.c_uint8),
        ("ocr", ctypes.c_uint8),
        ("stat", ctypes.c_uint8),
        ("error", ctypes.c_uint8),
        ("unit", ctypes.c_uint8),
        ("isrint", ctypes.c_uint8),
        ("drive0_mounted", ctypes.c_uint8),
        ("drive1_mounted", ctypes.c_uint8),
        ("sector", ctypes.c_uint32),
        ("blocks", ctypes.c_uint32),
    ]


class CIdeStatusSnapshot(ctypes.Structure):
    _fields_ = [
        ("phase", ctypes.c_uint8),
        ("selected_drive", ctypes.c_uint8),
        ("ctrl", ctypes.c_uint8),
        ("irq_pending", ctypes.c_uint8),
        ("bank", ctypes.c_uint8 * 2),
        ("status_master", ctypes.c_uint8),
        ("status_slave", ctypes.c_uint8),
        ("error_master", ctypes.c_uint8),
        ("error_slave", ctypes.c_uint8),
        ("_pad", ctypes.c_uint16),
        ("cur_lba", ctypes.c_uint32),
        ("sectors_remaining", ctypes.c_uint32),
    ]


class CCbusSlotSnapshot(ctypes.Structure):
    _fields_ = [
        ("slot_id", ctypes.c_uint8),
        ("kind", ctypes.c_uint8),
        ("enabled", ctypes.c_uint8),
        ("irq", ctypes.c_uint8),
        ("dma_channel", ctypes.c_uint8),
        ("port_count", ctypes.c_uint8),
        ("_pad", ctypes.c_uint16),
        ("port_first", ctypes.c_uint16),
        ("port_last", ctypes.c_uint16),
        ("ext_rom_base", ctypes.c_uint32),
        ("ext_rom_size", ctypes.c_uint32),
    ]


class CCbusSnapshot(ctypes.Structure):
    _fields_ = [
        ("slot_count", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 7),
        ("slots", CCbusSlotSnapshot * SNAPSHOT_CBUS_MAX_SLOTS),
        ("irq_lines", ctypes.c_uint8 * 16),
        ("sound86", CSound86StatusSnapshot),
        ("mpu98ii", CMpu98iiStatusSnapshot),
        ("sasi", CSasiStatusSnapshot),
        ("ide", CIdeStatusSnapshot),
    ]


class CSystemSnapshot(ctypes.Structure):
    """Exact ctypes mirror of `qutebee_core::emu_api::SystemSnapshot`."""

    _fields_ = [
        ("frame_number", ctypes.c_uint64),
        ("total_cycles", ctypes.c_uint64),
        ("cpu_freq_hz", ctypes.c_uint64),
        ("target_frame_rate_hz", ctypes.c_double),
        ("io_wait_enabled", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 7),
        ("cpu", CCpuSnapshot),
        ("pic", CPicSnapshot),
        ("pit", CPitSnapshot),
        ("dmac", CDmacSnapshot),
        ("ppi", CPpiSnapshot),
        ("sys_io", CSysIoSnapshot),
        ("_pad_gdc", ctypes.c_uint32),
        ("gdc", CGdcSnapshot),
        ("cbus", CCbusSnapshot),
        ("_pad_tail", ctypes.c_uint32),
    ]


class CCpuRegPatch(ctypes.Structure):
    _fields_ = [
        ("mask", ctypes.c_uint32),
        ("ax", ctypes.c_uint16),
        ("bx", ctypes.c_uint16),
        ("cx", ctypes.c_uint16),
        ("dx", ctypes.c_uint16),
        ("sp", ctypes.c_uint16),
        ("bp", ctypes.c_uint16),
        ("si", ctypes.c_uint16),
        ("di", ctypes.c_uint16),
        ("es", ctypes.c_uint16),
        ("cs", ctypes.c_uint16),
        ("ss", ctypes.c_uint16),
        ("ds", ctypes.c_uint16),
        ("ip", ctypes.c_uint16),
        ("flags", ctypes.c_uint16),
    ]


class CQbRunResult(ctypes.Structure):
    _fields_ = [
        ("executed_instructions", ctypes.c_uint64),
        ("executed_cycles", ctypes.c_uint64),
        ("total_cycles", ctypes.c_uint64),
        ("stop_reason", ctypes.c_uint32),
        ("break_id", ctypes.c_uint32),
    ]

    def to_python(self) -> RunResult:
        return RunResult(
            executed_instructions=int(self.executed_instructions),
            executed_cycles=int(self.executed_cycles),
            total_cycles=int(self.total_cycles),
            stop_reason=StopReason(int(self.stop_reason)),
            break_id=int(self.break_id),
        )


class CQbBreakpointSpec(ctypes.Structure):
    _fields_ = [
        ("kind", ctypes.c_uint32),
        ("access_mask", ctypes.c_uint8),
        ("temporary", ctypes.c_uint8),
        ("enabled", ctypes.c_uint8),
        ("flags", ctypes.c_uint8),
        ("ignore_count", ctypes.c_uint32),
        ("addr_start", ctypes.c_uint32),
        ("addr_end", ctypes.c_uint32),
        ("seg_or_port_start", ctypes.c_uint16),
        ("off_or_port_end", ctypes.c_uint16),
        ("int_ax", ctypes.c_uint16),
        ("int_or_irq", ctypes.c_uint8),
        ("int_ah_or_slot", ctypes.c_uint8),
        ("_reserved", ctypes.c_uint32 * 3),
    ]


class CQbBreakpointInfo(ctypes.Structure):
    _fields_ = [
        ("id", ctypes.c_uint32),
        ("_pad", ctypes.c_uint32),
        ("hit_count", ctypes.c_uint64),
        ("spec", CQbBreakpointSpec),
    ]

    def to_python(self) -> BreakpointInfo:
        s = self.spec
        return BreakpointInfo(
            id=int(self.id),
            kind=BreakpointKind(int(s.kind)),
            enabled=bool(s.enabled),
            temporary=bool(s.temporary),
            ignore_count=int(s.ignore_count),
            hit_count=int(self.hit_count),
            addr_start=int(s.addr_start),
            addr_end=int(s.addr_end),
            seg_or_port_start=int(s.seg_or_port_start),
            off_or_port_end=int(s.off_or_port_end),
            access_mask=AccessKind(int(s.access_mask)),
            flags=int(s.flags),
            int_or_irq=int(s.int_or_irq),
            int_ah_or_slot=int(s.int_ah_or_slot),
            int_ax=int(s.int_ax),
        )


class CQbTraceExecEntry(ctypes.Structure):
    _fields_ = [
        ("total_cycles", ctypes.c_uint64),
        ("phys_pc", ctypes.c_uint32),
        ("cs", ctypes.c_uint16),
        ("ip", ctypes.c_uint16),
        ("instr_cycles", ctypes.c_uint32),
        ("opcode", ctypes.c_uint8),
        ("_pad", ctypes.c_uint8 * 3),
    ]

    def to_python(self) -> TraceExecEntry:
        return TraceExecEntry(
            total_cycles=int(self.total_cycles),
            phys_pc=int(self.phys_pc),
            cs=int(self.cs),
            ip=int(self.ip),
            instr_cycles=int(self.instr_cycles),
            opcode=int(self.opcode),
        )


class CQbTraceIoEntry(ctypes.Structure):
    _fields_ = [
        ("total_cycles", ctypes.c_uint64),
        ("port", ctypes.c_uint16),
        ("value", ctypes.c_uint16),
        ("width", ctypes.c_uint8),
        ("is_write", ctypes.c_uint8),
        ("target_kind", ctypes.c_uint8),
        ("cbus_slot", ctypes.c_uint8),
    ]

    def to_python(self) -> TraceIoEntry:
        return TraceIoEntry(
            total_cycles=int(self.total_cycles),
            port=int(self.port),
            value=int(self.value),
            width=int(self.width),
            is_write=bool(self.is_write),
            target_kind=int(self.target_kind),
            cbus_slot=int(self.cbus_slot),
        )


class CQbTraceIntEntry(ctypes.Structure):
    _fields_ = [
        ("total_cycles", ctypes.c_uint64),
        ("cs", ctypes.c_uint16),
        ("ip", ctypes.c_uint16),
        ("ax", ctypes.c_uint16),
        ("int_num", ctypes.c_uint8),
        ("kind", ctypes.c_uint8),
    ]

    def to_python(self) -> TraceIntEntry:
        return TraceIntEntry(
            total_cycles=int(self.total_cycles),
            cs=int(self.cs),
            ip=int(self.ip),
            ax=int(self.ax),
            int_num=int(self.int_num),
            kind=TraceIntKind(int(self.kind)),
        )


class CQbTraceDmaEntry(ctypes.Structure):
    _fields_ = [
        ("total_cycles", ctypes.c_uint64),
        ("phys_addr24", ctypes.c_uint32),
        ("ch", ctypes.c_uint8),
        ("byte_val", ctypes.c_uint8),
        ("dir", ctypes.c_uint8),
        ("is_tc", ctypes.c_uint8),
    ]

    def to_python(self) -> TraceDmaEntry:
        return TraceDmaEntry(
            total_cycles=int(self.total_cycles),
            phys_addr24=int(self.phys_addr24),
            ch=int(self.ch),
            byte_val=int(self.byte_val),
            dir=TraceDmaDir(int(self.dir)),
            is_tc=bool(self.is_tc),
        )


class CQbTraceStats(ctypes.Structure):
    _fields_ = [
        ("flags", ctypes.c_uint32),
        ("capacity", ctypes.c_uint32),
        ("exec_len", ctypes.c_uint32),
        ("io_len", ctypes.c_uint32),
        ("int_len", ctypes.c_uint32),
        ("dma_len", ctypes.c_uint32),
        ("dropped_exec", ctypes.c_uint64),
        ("dropped_io", ctypes.c_uint64),
        ("dropped_int", ctypes.c_uint64),
        ("dropped_dma", ctypes.c_uint64),
    ]

    def to_python(self) -> TraceStats:
        return TraceStats(
            flags=TraceFlags(int(self.flags)),
            capacity=int(self.capacity),
            exec_len=int(self.exec_len),
            io_len=int(self.io_len),
            int_len=int(self.int_len),
            dma_len=int(self.dma_len),
            dropped_exec=int(self.dropped_exec),
            dropped_io=int(self.dropped_io),
            dropped_int=int(self.dropped_int),
            dropped_dma=int(self.dropped_dma),
        )
