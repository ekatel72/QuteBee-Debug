// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/memory.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).
// Extended to 24-bit (16MB) PC-9801 address space with up to 14.6MB extended RAM,
// 15MB memory hole (port 0x043B), and 128KB memory bank windows (ports 0x0461/0x0463).

use crate::machine::cbus::CbusSlotId;
use crate::machine::modules::disk::sasi::DEFAULT_SASI_BIOS_ROM;
use crate::types::{
    PC98_BIOS_ROM_SIZE, PC98_EXT_MEM_14M_KB, PC98_EXT_MEM_BLOCK_SIZE, PC98_EXT_MEM_MAX_BYTES,
    PC98_ITF_ROM_SIZE, PC98_SASI_ROM_SIZE, PC98_SOUND_ROM_SIZE,
};
use std::cmp::min;

pub const MEMORY_RANGE: usize = 0x100000;
pub const MEMORY_MASK: u32 = 0x0FFFFF;
pub const MEMORY_MASK_24: u32 = 0xFF_FFFF;
// Default Memory Switch (SW1..SW8): MSW4 bit3 (0x08) enables the 0xCC000 Sound ROM
// to match QuteBee's default PC-9801-86 expansion board configuration.
pub const PC98_DEFAULT_MEMSW: [u8; 8] = [0x48, 0x05, 0x04, 0x08, 0x01, 0x00, 0x00, 0x6E];
pub const PC98_EXT_ROM_MIN: usize = 0xC0000;
pub const PC98_EXT_ROM_MAX: usize = 0xE0000;

const PC98_EXT_RAM_START: u32 = 0x10_0000;
const PC98_HOLE_15M_START: u32 = 0xF0_0000;
const PC98_HIGH_RESERVE_START: u32 = 0xFA_0000; // 0xFA0000..=0xFFFFFF (384KB top hardware reserve / mirror)
const PC98_HIGH_BIOS_MIRROR_START: u32 = 0xFE_8000; // 0xFE8000..=0xFFFFFF (96KB BIOS/ITF mirror)

const PC98_BANK_80000_START: u32 = 0x08_0000;
const PC98_BANK_80000_END: u32 = 0x0A_0000;
const PC98_BANK_A0000_START: u32 = 0x0A_0000;
const PC98_BANK_A0000_END: u32 = 0x0C_0000;

const PC98_BIOS_EXT_MEM_COUNT_ADDR: usize = 0x00401;
const PC98_TVRAM_START: usize = 0xA0000;
const PC98_TVRAM_ATTR_START: usize = 0xA2000;
const PC98_MSW_START: usize = 0xA3FE0;
const PC98_TVRAM_END: usize = 0xA4000;
const PC98_CGWIN_START: u32 = 0xA4000;
const PC98_CGWIN_SIZE: u32 = 0x01000;
const PC98_SOUND_ROM_START: usize = 0xCC000;
const PC98_SASI_ROM_START: usize = 0xD0000;
const PC98_GRAM_E_START: usize = 0xE0000;
const PC98_GRAM_E_SIZE: usize = 0x08000;
const PC98_BIOS_START: usize = 0xE8000;
const PC98_ITF_START: usize = 0xF8000;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MemoryError {
    InvalidAddress,
}

#[derive(Debug, Copy, Clone, Default)]
enum MemoryType {
    #[default]
    Invalid,
    Ram,
    Vram,
}

pub struct MemoryMap {
    memory: Box<[u8; MEMORY_RANGE]>,
    memory_types: Box<[MemoryType; MEMORY_RANGE]>,
    itf_bank: bool,
    analog_16color: bool,
    msw_accessable: bool,
    initial_memsw: [u8; 8],
    bios_rom: Vec<u8>,
    itf_rom: Vec<u8>,
    ext_roms: Vec<ExtRomRegion>,
    a20_enabled: bool,
    ext_ram: Vec<u8>,
    initial_mem_hole_15m: bool,
    mem_hole_15m: bool,
    bank_80000: u8,
    bank_a0000: u8,
}

impl MemoryMap {
    pub fn new() -> MemoryMap {
        let memory: Box<[u8; MEMORY_RANGE]> = vec![0u8; MEMORY_RANGE]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        let memory_types: Box<[MemoryType; MEMORY_RANGE]> =
            vec![MemoryType::default(); MEMORY_RANGE]
                .into_boxed_slice()
                .try_into()
                .unwrap();
        MemoryMap {
            memory,
            memory_types,
            itf_bank: true,
            analog_16color: false,
            msw_accessable: false,
            initial_memsw: PC98_DEFAULT_MEMSW,
            bios_rom: Vec::new(),
            itf_rom: Vec::new(),
            ext_roms: Vec::new(),
            a20_enabled: false,
            ext_ram: Vec::new(),
            initial_mem_hole_15m: false,
            mem_hole_15m: false,
            bank_80000: 0x08,
            bank_a0000: 0x0A,
        }
    }

    pub fn init(&mut self, bios_rom: &[u8], itf_rom: &[u8]) {
        assert_eq!(
            bios_rom.len(),
            PC98_BIOS_ROM_SIZE,
            "bios.rom must be 96KB (0x18000 bytes)"
        );
        assert_eq!(
            itf_rom.len(),
            PC98_ITF_ROM_SIZE,
            "itf.rom must be 32KB (0x8000 bytes)"
        );

        self.memory.fill(0);
        self.memory_types.fill(MemoryType::Invalid);

        // 0x00000-0x9FFFF: main RAM 640KB
        self.register_ram(0x00000, 0xA0000);
        // 0xA0000-0xA3FFF: TVRAM (text 0xA0000-0xA1FFF + attr 0xA2000-0xA3FFF)
        self.register_ram(0xA0000, 0x04000);
        self.write_memsw(self.initial_memsw);
        // 0xA4000-0xA4FFF: CG Window 4KB (DataBus -> Pc98Video::cgrom)
        self.register_vram_range(PC98_CGWIN_START, PC98_CGWIN_SIZE);
        // 0xA8000-0xBFFFF: G-RAM planes B(0xA8000) / R(0xB0000) / G(0xB8000) (DataBus -> Pc98Video)
        self.register_vram_range(0xA8000, 0x18000);

        self.bios_rom = bios_rom.to_vec();
        self.itf_rom = itf_rom.to_vec();
        self.itf_bank = true;
        self.analog_16color = false;
        self.msw_accessable = false;
        self.ext_roms.clear();
        self.a20_enabled = false;
        self.ext_ram.clear();
        self.mem_hole_15m = self.initial_mem_hole_15m;
        self.bank_80000 = 0x08;
        self.bank_a0000 = 0x0A;
    }

    /// Reset RAM/TVRAM and bank flags while keeping loaded BIOS/ITF/Sound/SASI ROMs.
    /// - `hard == false` (Soft Reset): preserves battery-backed Memory Switch (`0xA3FE0..0xA4000`).
    /// - `hard == true` (Hard Reset): restores configured `initial_memsw`.
    pub fn reset(&mut self, hard: bool) {
        // Clear 640KB conventional RAM and TVRAM (text + attr before MSW)
        self.memory[0x00000..PC98_MSW_START].fill(0);
        if hard {
            self.memory[PC98_MSW_START..PC98_TVRAM_END].fill(0);
            self.write_memsw(self.initial_memsw);
        }
        self.a20_enabled = false;
        self.ext_ram.fill(0);
        self.mem_hole_15m = self.initial_mem_hole_15m;
        self.bank_80000 = 0x08;
        self.bank_a0000 = 0x0A;
        self.itf_bank = true;
        self.analog_16color = false;
        self.msw_accessable = false;
    }

    pub fn set_initial_memsw(&mut self, memsw: [u8; 8]) {
        self.initial_memsw = memsw;
    }

    pub fn read_memsw(&self) -> [u8; 8] {
        let mut out = [0u8; 8];
        for (i, slot) in out.iter_mut().enumerate() {
            *slot = self.memory[0xA3FE2 + i * 4];
        }
        out
    }

    pub fn write_memsw(&mut self, memsw: [u8; 8]) {
        for (i, &val) in memsw.iter().enumerate() {
            self.memory[0xA3FE2 + i * 4] = val;
        }
    }

    pub fn set_itf_bank(&mut self, enable: bool) {
        self.itf_bank = enable;
    }

    pub fn is_itf_bank(&self) -> bool {
        self.itf_bank
    }

    pub fn set_analog_16color(&mut self, enable: bool) {
        self.analog_16color = enable;
    }

    #[allow(unused)]
    pub fn is_analog_16color(&self) -> bool {
        self.analog_16color
    }

    pub fn set_msw_accessable(&mut self, enable: bool) {
        self.msw_accessable = enable;
    }

    #[inline]
    pub fn msw_accessable(&self) -> bool {
        self.msw_accessable
    }

    #[inline]
    pub fn mem_hole_15m(&self) -> bool {
        self.mem_hole_15m
    }

    #[inline]
    pub fn bank_80000(&self) -> u8 {
        self.bank_80000
    }

    #[inline]
    pub fn bank_a0000(&self) -> u8 {
        self.bank_a0000
    }

    pub fn pc98_tvram(&self) -> &[u8] {
        &self.memory[PC98_TVRAM_START..PC98_TVRAM_END]
    }

    pub fn set_a20_enabled(&mut self, enabled: bool) {
        self.a20_enabled = enabled;
    }

    pub fn a20_enabled(&self) -> bool {
        self.a20_enabled
    }

    pub fn set_initial_mem_hole_15m(&mut self, enabled: bool) {
        self.initial_mem_hole_15m = enabled;
        self.mem_hole_15m = enabled;
    }

    pub fn set_mem_hole_15m(&mut self, enabled: bool) {
        self.mem_hole_15m = enabled;
    }

    pub fn set_bank_80000(&mut self, bank: u8) {
        self.bank_80000 = bank & 0xFE;
    }

    pub fn set_bank_a0000(&mut self, bank: u8) {
        self.bank_a0000 = bank & 0xFE;
    }

    /// Configures extended RAM above 1MB (`0x100000..=0xF9FFFF`, up to 14.6MB = `0xEA0000` bytes).
    /// Non-128KB-aligned lengths are permitted for low-level tests and clamped to `PC98_EXT_MEM_MAX_BYTES`.
    pub fn set_ext_ram_size(&mut self, bytes: usize) {
        let clamped = bytes.min(PC98_EXT_MEM_MAX_BYTES);
        self.ext_ram.clear();
        self.ext_ram.resize(clamped, 0);
    }

    pub fn ext_ram_kb(&self) -> u32 {
        (self.ext_ram.len() / 1024) as u32
    }

    /// Returns the number of accessible 128KB extended memory blocks (`0000:0401h` format),
    /// respecting the 15MB memory hole (`0x043B` bit2).
    pub fn effective_ext_mem_128k_blocks(&self) -> u8 {
        let max_bytes = if self.mem_hole_15m {
            (PC98_EXT_MEM_14M_KB as usize) * 1024
        } else {
            PC98_EXT_MEM_MAX_BYTES
        };
        let effective = self.ext_ram.len().min(max_bytes);
        (effective / PC98_EXT_MEM_BLOCK_SIZE) as u8
    }

    /// Writes `effective_ext_mem_128k_blocks()` into BIOS work area `0000:0401h`.
    /// Real PC-9801 ITF writes this byte itself after probing extended memory; this helper
    /// is useful for synthetic BIOS / unit test environments.
    #[allow(unused)]
    pub fn write_bios_ext_mem_count(&mut self) {
        self.memory[PC98_BIOS_EXT_MEM_COUNT_ADDR] = self.effective_ext_mem_128k_blocks();
    }

    #[inline]
    pub fn resolve_addr24(&self, addr32: u32) -> u32 {
        if self.a20_enabled {
            addr32 & MEMORY_MASK_24
        } else {
            addr32 & MEMORY_MASK
        }
    }

    #[inline]
    fn read_ext_ram(&self, addr24: u32) -> Result<u8, MemoryError> {
        if !(PC98_EXT_RAM_START..PC98_HIGH_RESERVE_START).contains(&addr24) {
            return Err(MemoryError::InvalidAddress);
        }
        if self.mem_hole_15m && addr24 >= PC98_HOLE_15M_START {
            return Err(MemoryError::InvalidAddress);
        }
        let ext_off = (addr24 - PC98_EXT_RAM_START) as usize;
        self.ext_ram
            .get(ext_off)
            .copied()
            .ok_or(MemoryError::InvalidAddress)
    }

    #[inline]
    fn write_ext_ram(&mut self, addr24: u32, value: u8) -> Result<(), MemoryError> {
        if !(PC98_EXT_RAM_START..PC98_HIGH_RESERVE_START).contains(&addr24) {
            return Err(MemoryError::InvalidAddress);
        }
        if self.mem_hole_15m && addr24 >= PC98_HOLE_15M_START {
            return Err(MemoryError::InvalidAddress);
        }
        let ext_off = (addr24 - PC98_EXT_RAM_START) as usize;
        if let Some(slot) = self.ext_ram.get_mut(ext_off) {
            *slot = value;
            Ok(())
        } else {
            Err(MemoryError::InvalidAddress)
        }
    }

    #[inline]
    pub fn is_gram_mapped(&self, addr32: u32) -> bool {
        let addr24 = self.resolve_addr24(addr32);
        if addr24 >= PC98_EXT_RAM_START {
            return false;
        }
        if self.bank_a0000 >= 0x10 && (PC98_BANK_A0000_START..PC98_BANK_A0000_END).contains(&addr24)
        {
            return false;
        }
        let addr = addr24 as usize;
        (0xA8000..0xC0000).contains(&addr)
            || (self.analog_16color
                && (PC98_GRAM_E_START..PC98_GRAM_E_START + PC98_GRAM_E_SIZE).contains(&addr))
    }

    pub fn write(&mut self, addr32: u32, value: u8) -> Result<bool, MemoryError> {
        let addr24 = self.resolve_addr24(addr32);
        self.write_addr24(addr24, value)
    }

    /// Physical 24-bit write bypassing CPU A20 masking (used by 16MB DMA transfers).
    pub fn write_phys(&mut self, addr32: u32, value: u8) -> Result<bool, MemoryError> {
        self.write_addr24(addr32 & MEMORY_MASK_24, value)
    }

    /// Side-effect-free physical 24-bit write for debugger/analysis `poke_phys`.
    /// Writes conventional RAM, extended bank windows (`0x0461`/`0x0463`), TVRAM (bypassing
    /// `msw_accessable` lock), and extended RAM.
    /// Returns `Ok(true)` if the address targets CG Window or G-RAM (handled directly by `Pc98Video`).
    pub fn poke_phys_u8(&mut self, addr32: u32, value: u8) -> Result<bool, MemoryError> {
        self.write_addr24_inner(addr32 & MEMORY_MASK_24, value, false)
    }

    fn write_addr24(&mut self, addr24: u32, value: u8) -> Result<bool, MemoryError> {
        self.write_addr24_inner(addr24, value, true)
    }

    fn write_addr24_inner(
        &mut self,
        addr24: u32,
        value: u8,
        enforce_tvram_prot: bool,
    ) -> Result<bool, MemoryError> {
        if addr24 >= PC98_EXT_RAM_START {
            if addr24 >= PC98_HIGH_RESERVE_START {
                return Err(MemoryError::InvalidAddress);
            }
            self.write_ext_ram(addr24, value)?;
            return Ok(false);
        }
        // Port 0x0461: 0x080000..=0x09FFFF (128KB) extended bank window
        if self.bank_80000 >= 0x10 && (PC98_BANK_80000_START..PC98_BANK_80000_END).contains(&addr24)
        {
            let mapped = ((self.bank_80000 as u32) << 16) + (addr24 - PC98_BANK_80000_START);
            self.write_ext_ram(mapped, value)?;
            return Ok(false);
        }
        // Port 0x0463: 0x0A0000..=0x0BFFFF (128KB) extended bank window
        if self.bank_a0000 >= 0x10 && (PC98_BANK_A0000_START..PC98_BANK_A0000_END).contains(&addr24)
        {
            let mapped = ((self.bank_a0000 as u32) << 16) + (addr24 - PC98_BANK_A0000_START);
            self.write_ext_ram(mapped, value)?;
            return Ok(false);
        }

        let addr = addr24 as usize;
        if addr >= PC98_BIOS_START {
            return Err(MemoryError::InvalidAddress);
        }
        if (PC98_EXT_ROM_MIN..PC98_EXT_ROM_MAX).contains(&addr)
            && self.ext_roms.iter().any(|r| r.contains(addr))
        {
            return Err(MemoryError::InvalidAddress);
        }
        if (PC98_GRAM_E_START..PC98_GRAM_E_START + PC98_GRAM_E_SIZE).contains(&addr) {
            if self.analog_16color {
                return Ok(true);
            }
            return Err(MemoryError::InvalidAddress);
        }
        if enforce_tvram_prot && (PC98_TVRAM_ATTR_START..PC98_TVRAM_END).contains(&addr) {
            if (addr & 1) != 0 {
                return Ok(false);
            }
            if addr >= PC98_MSW_START && (addr & 2) != 0 && !self.msw_accessable {
                return Ok(false);
            }
        }
        match self.memory_types[addr] {
            MemoryType::Ram => {
                self.memory[addr] = value;
                Ok(false)
            }
            MemoryType::Vram => Ok(true),
            MemoryType::Invalid => Err(MemoryError::InvalidAddress),
        }
    }

    pub fn read(&self, addr32: u32) -> Result<(u8, bool), MemoryError> {
        let addr24 = self.resolve_addr24(addr32);
        self.read_addr24(addr24)
    }

    /// Physical 24-bit read bypassing CPU A20 masking (used by 16MB DMA transfers).
    pub fn read_phys(&self, addr32: u32) -> Result<(u8, bool), MemoryError> {
        self.read_addr24(addr32 & MEMORY_MASK_24)
    }

    fn read_addr24(&self, addr24: u32) -> Result<(u8, bool), MemoryError> {
        let addr = if addr24 >= PC98_EXT_RAM_START {
            if addr24 >= PC98_HIGH_BIOS_MIRROR_START {
                // Top-of-16MB BIOS / ITF mirror (0xFE8000..=0xFFFFFF)
                (addr24 & MEMORY_MASK) as usize
            } else if addr24 >= PC98_HIGH_RESERVE_START {
                // 0xFA0000..0xFE8000 hardware reserve (open bus)
                return Err(MemoryError::InvalidAddress);
            } else {
                return Ok((self.read_ext_ram(addr24)?, false));
            }
        } else {
            // Port 0x0461: 0x080000..=0x09FFFF (128KB) extended bank window
            if self.bank_80000 >= 0x10
                && (PC98_BANK_80000_START..PC98_BANK_80000_END).contains(&addr24)
            {
                let mapped = ((self.bank_80000 as u32) << 16) + (addr24 - PC98_BANK_80000_START);
                return Ok((self.read_ext_ram(mapped)?, false));
            }
            // Port 0x0463: 0x0A0000..=0x0BFFFF (128KB) extended bank window
            if self.bank_a0000 >= 0x10
                && (PC98_BANK_A0000_START..PC98_BANK_A0000_END).contains(&addr24)
            {
                let mapped = ((self.bank_a0000 as u32) << 16) + (addr24 - PC98_BANK_A0000_START);
                return Ok((self.read_ext_ram(mapped)?, false));
            }
            addr24 as usize
        };

        if addr >= PC98_ITF_START {
            let val = if self.itf_bank {
                self.itf_rom
                    .get(addr - PC98_ITF_START)
                    .copied()
                    .unwrap_or(0xFF)
            } else {
                self.bios_rom
                    .get(addr - PC98_BIOS_START)
                    .copied()
                    .unwrap_or(0xFF)
            };
            return Ok((val, false));
        }
        if addr >= PC98_BIOS_START {
            return Ok((
                self.bios_rom
                    .get(addr - PC98_BIOS_START)
                    .copied()
                    .unwrap_or(0xFF),
                false,
            ));
        }
        if (PC98_EXT_ROM_MIN..PC98_EXT_ROM_MAX).contains(&addr) {
            if let Some(rom) = self.ext_roms.iter().find(|r| r.contains(addr)) {
                return Ok((rom.data[addr - rom.base], false));
            }
        }
        if (PC98_GRAM_E_START..PC98_GRAM_E_START + PC98_GRAM_E_SIZE).contains(&addr) {
            if self.analog_16color {
                return Ok((0, true));
            }
            return Err(MemoryError::InvalidAddress);
        }
        match self.memory_types[addr] {
            MemoryType::Ram => Ok((self.memory[addr], false)),
            MemoryType::Vram => Ok((0, true)),
            MemoryType::Invalid => Err(MemoryError::InvalidAddress),
        }
    }

    fn register_ram(&mut self, start: u32, size: u32) {
        let start = start as usize;
        let end = min(start + size as usize, MEMORY_RANGE);
        self.memory[start..end].fill(0);
        self.memory_types[start..end].fill(MemoryType::Ram);
    }

    fn register_vram_range(&mut self, start: u32, len: u32) {
        let start = start as usize;
        let end = min(start + len as usize, MEMORY_RANGE);
        for item in self.memory_types.iter_mut().take(end).skip(start) {
            *item = MemoryType::Vram;
        }
    }

    /// Registers a read-only extension ROM in `0xC0000..=0xDFFFF` owned by `slot`.
    /// Rejects out-of-range regions and overlaps with other C-Bus slots.
    pub fn register_ext_rom(
        &mut self,
        slot: CbusSlotId,
        base: u32,
        data: Vec<u8>,
        label: &'static str,
    ) -> Result<(), String> {
        let base = base as usize;
        if data.is_empty() {
            return Err(format!("Extension ROM '{}' is empty", label));
        }
        let end = base
            .checked_add(data.len())
            .ok_or_else(|| format!("Extension ROM '{}' address overflow", label))?;
        if base < PC98_EXT_ROM_MIN || end > PC98_EXT_ROM_MAX {
            return Err(format!(
                "Extension ROM '{}' (0x{:05X}..0x{:05X}) outside C-Bus ROM window 0x{:05X}..0x{:05X}",
                label, base, end, PC98_EXT_ROM_MIN, PC98_EXT_ROM_MAX
            ));
        }
        for existing in &self.ext_roms {
            if existing.slot == slot && existing.base == base {
                continue;
            }
            if base < existing.end() && end > existing.base {
                return Err(format!(
                    "Extension ROM '{}' (0x{:05X}..0x{:05X}) overlaps '{}' (slot {}, 0x{:05X}..0x{:05X})",
                    label,
                    base,
                    end,
                    existing.label,
                    existing.slot.0,
                    existing.base,
                    existing.end()
                ));
            }
        }
        self.ext_roms
            .retain(|r| !(r.slot == slot && r.base == base));
        self.ext_roms.push(ExtRomRegion {
            slot,
            base,
            data,
            label,
        });
        Ok(())
    }

    pub fn unregister_ext_rom_by_slot(&mut self, slot: CbusSlotId) {
        self.ext_roms.retain(|r| r.slot != slot);
    }

    pub fn has_ext_rom_for_slot(&self, slot: CbusSlotId) -> bool {
        self.ext_roms.iter().any(|r| r.slot == slot)
    }

    pub fn ext_rom_range_for_slot(&self, slot: CbusSlotId) -> Option<(u32, u32)> {
        self.ext_roms
            .iter()
            .find(|r| r.slot == slot)
            .map(|r| (r.base as u32, r.data.len() as u32))
    }

    #[allow(dead_code)]
    pub fn ext_roms(&self) -> &[ExtRomRegion] {
        &self.ext_roms
    }

    pub fn set_pc98_sound_rom(&mut self, sound_rom: &[u8]) {
        assert_eq!(
            sound_rom.len(),
            PC98_SOUND_ROM_SIZE,
            "sound.rom must be 16KB (0x4000 bytes)"
        );
        self.register_ext_rom(
            CbusSlotId::SOUND86,
            PC98_SOUND_ROM_START as u32,
            sound_rom.to_vec(),
            "PC-9801-86 Sound ROM",
        )
        .expect("Failed to map Sound ROM");
    }

    /// Installs a minimal safe Sound BIOS stub at `0xCC000` when `enable_sound86 = true`
    /// and no external `sound.rom` is provided:
    /// - `+0x0000` (`CC00:0000`): `RETF` (`0xCB`) so N88-BASIC(86) `CALL FAR` returns cleanly
    ///   when MSW4 bit 3 (`0x08`) is enabled.
    /// - `+0x2E00` (`CEE0:0000`): Sound BIOS vector table pointing `INT D2h` to `+0x2E08` (`IRET`).
    /// - Unused EPROM space filled with `0xFF`.
    pub fn set_pc98_default_sound_rom(&mut self) {
        const DEF_SOUND_ROM: [u8; 9] = [0x01, 0x00, 0x00, 0x00, 0xD2, 0x00, 0x08, 0x00, 0xCF];
        let mut rom = vec![0xFFu8; PC98_SOUND_ROM_SIZE];
        rom[0] = 0xCB; // RETF for CC00:0000 N88-BASIC(86) extension init entry
        rom[0x2E00..0x2E00 + DEF_SOUND_ROM.len()].copy_from_slice(&DEF_SOUND_ROM);
        self.register_ext_rom(
            CbusSlotId::SOUND86,
            PC98_SOUND_ROM_START as u32,
            rom,
            "PC-9801-86 Default Sound ROM",
        )
        .expect("Failed to map default Sound ROM");
    }

    pub fn has_sasi_rom(&self) -> bool {
        self.has_ext_rom_for_slot(CbusSlotId::SASI)
    }

    pub fn set_pc98_sasi_rom(&mut self, sasi_rom: &[u8]) {
        assert_eq!(
            sasi_rom.len(),
            PC98_SASI_ROM_SIZE,
            "sasi.rom must be 4KB (0x1000 bytes)"
        );
        self.register_ext_rom(
            CbusSlotId::SASI,
            PC98_SASI_ROM_START as u32,
            sasi_rom.to_vec(),
            "SASI BIOS ROM",
        )
        .expect("Failed to map SASI ROM");
    }

    /// Installs the built-in minimal SASI BIOS extension ROM stub at `0xD0000`
    /// when SASI HDD images are mounted without an external `sasi.rom`.
    pub fn set_pc98_default_sasi_rom(&mut self) {
        let mut rom = vec![0xFFu8; PC98_SASI_ROM_SIZE];
        rom[..DEFAULT_SASI_BIOS_ROM.len()].copy_from_slice(&DEFAULT_SASI_BIOS_ROM);
        self.register_ext_rom(
            CbusSlotId::SASI,
            PC98_SASI_ROM_START as u32,
            rom,
            "Default SASI BIOS ROM",
        )
        .expect("Failed to map default SASI ROM");
    }

    #[cfg(debug_assertions)]
    pub fn dump_memory(&self) -> &[u8] {
        &*self.memory
    }
}

impl Default for MemoryMap {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone)]
pub struct ExtRomRegion {
    pub slot: CbusSlotId,
    pub base: usize,
    pub data: Vec<u8>,
    pub label: &'static str,
}

impl ExtRomRegion {
    #[inline]
    pub fn end(&self) -> usize {
        self.base + self.data.len()
    }

    #[inline]
    pub fn contains(&self, addr: usize) -> bool {
        addr >= self.base && addr < self.end()
    }
}
