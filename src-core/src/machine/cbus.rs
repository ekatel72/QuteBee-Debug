// SPDX-License-Identifier: GPL-2.0-or-later
//
// Logical PC-9801 C-Bus abstraction layer.
// Manages expansion slots, I/O port routing (8-bit / 16-bit), extension ROM descriptors
// (0xC0000..=0xDFFFF), shared IRQ wired-OR routing, and pluggable custom devices.

use crate::machine::snapshot::{
    CbusSlotSnapshot, CbusSnapshot, CBUS_KIND_CUSTOM, CBUS_KIND_IDE, CBUS_KIND_MPU98II,
    CBUS_KIND_SASI, CBUS_KIND_SOUND86, SNAPSHOT_CBUS_MAX_SLOTS, SNAPSHOT_NONE_U8,
};
use crate::machine::{
    memory_map::MemoryMap,
    modules::{
        audio::{
            pc98_mpu98ii::Pc98Mpu98ii,
            pc98_sound86::{Pc98Sound86, Sound86Action, TimerUpdate},
        },
        disk::{
            ide::{Pc98Ide, IDE_DATA_PORT, IDE_IRQ},
            sasi::{Pc98Sasi, SASI_BIOS_TRAP_PORT, SASI_DMACH, SASI_IRQ},
        },
    },
    ports::{Ports, PortsCalleeId},
};
use std::fmt::Write as _;

pub const CBUS_MAX_SLOTS: usize = 8;
pub const CBUS_CUSTOM_SLOT_COUNT: usize = 4;

/// Logical C-Bus slot identifier (`0..8`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct CbusSlotId(pub u8);

impl CbusSlotId {
    pub const SOUND86: Self = Self(0);
    pub const SASI: Self = Self(1);
    pub const IDE: Self = Self(2);
    pub const MPU98II: Self = Self(3);
    pub const CUSTOM_BASE: u8 = 4;

    #[inline]
    pub const fn index(self) -> usize {
        self.0 as usize
    }

    #[inline]
    pub const fn is_custom(self) -> bool {
        self.0 >= Self::CUSTOM_BASE && (self.0 as usize) < CBUS_MAX_SLOTS
    }

    #[inline]
    pub const fn custom_index(self) -> Option<usize> {
        if self.is_custom() {
            Some((self.0 - Self::CUSTOM_BASE) as usize)
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CbusDeviceKind {
    Sound86,
    Sasi,
    Ide,
    Mpu98ii,
    Custom,
}

/// Snapshot-friendly metadata for an installed logical C-Bus slot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CbusSlotInfo {
    pub slot: CbusSlotId,
    pub kind: CbusDeviceKind,
    pub name: String,
    pub enabled: bool,
    pub irq: Option<u8>,
    pub dma_channel: Option<u8>,
    pub io_ports: Vec<u16>,
    pub ext_rom: Option<(u32, u32)>,
}

/// Timing context passed to C-Bus I/O handlers.
#[derive(Debug, Clone, Copy, Default)]
pub struct CbusIoCtx {
    pub cpu_cycles: u64,
    pub cpu_freq: u64,
}

/// Side-effect descriptor returned by C-Bus device I/O operations to avoid
/// borrow-checker conflicts between `CbusManager` and `DataBus` (PIC/DMAC/Timing).
#[derive(Debug, Default)]
pub struct CbusAction {
    pub sound86: Option<Sound86Action>,
    pub mpu98ii_timer: TimerUpdate,
    pub assert_irq: Option<u8>,
    pub deassert_irq: Option<u8>,
    pub sync_sasi_dma: bool,
    pub pump_sasi_dma: bool,
}

/// Trait for dynamically attachable C-Bus expansion boards (e.g. future SCSI / EMS /
/// analysis stub boards).
pub trait CbusDevice: Send {
    fn kind(&self) -> CbusDeviceKind {
        CbusDeviceKind::Custom
    }

    fn name(&self) -> &str;

    /// I/O ports decoded by this board.
    fn io_ports(&self) -> &[u16];

    /// Optional read-only / write-only port masks can be handled inside read_io8/write_io8.
    fn irq(&self) -> Option<u8> {
        None
    }

    fn dma_channel(&self) -> Option<u8> {
        None
    }

    /// Optional extension ROM `(base_addr24, rom_bytes)` mapped in `0xC0000..=0xDFFFF`.
    fn ext_rom(&self) -> Option<(u32, &[u8])> {
        None
    }

    fn reset(&mut self);

    fn read_io8(&mut self, port: u16, ctx: CbusIoCtx) -> (u8, CbusAction);

    fn write_io8(&mut self, port: u16, value: u8, ctx: CbusIoCtx) -> CbusAction;

    /// Optional native 16-bit I/O read (`IN AX, DX`). Returning `None` falls back to two 8-bit reads.
    fn read_io16(&mut self, _port: u16, _ctx: CbusIoCtx) -> Option<(u16, CbusAction)> {
        None
    }

    /// Optional native 16-bit I/O write (`OUT DX, AX`). Returning `None` falls back to two 8-bit writes.
    fn write_io16(&mut self, _port: u16, _value: u16, _ctx: CbusIoCtx) -> Option<CbusAction> {
        None
    }

    fn debug_summary(&self) -> String {
        String::new()
    }
}

/// Wired-OR IRQ line tracker across logical C-Bus slots (IRQ 0..15).
///
/// Tracks per-slot assertion bits so that when multiple C-Bus boards share the same IRQ
/// (e.g. SASI and IDE sharing IRQ 9), one board clearing its IRQ never suppresses another
/// board's still-active IRQ line on the PIC.
#[derive(Debug, Default, Clone)]
pub struct CbusIrqRouter {
    /// `lines[irq]` bit `slot.0` == 1 while `slot` is asserting `irq`.
    lines: [u8; 16],
}

impl CbusIrqRouter {
    pub fn new() -> Self {
        Self { lines: [0; 16] }
    }

    pub fn reset(&mut self) {
        self.lines = [0; 16];
    }

    /// Records `slot` asserting `irq`. Returns `true` to raise `pic.doirq(irq)`.
    /// Always triggers on valid `(slot, irq)` so edge-triggered repeat interrupts
    /// (e.g. Sound86 timer re-firing) remain compatible with PC-98 PIC semantics.
    pub fn assert(&mut self, slot: CbusSlotId, irq: u8) -> bool {
        if slot.index() >= CBUS_MAX_SLOTS || irq >= 16 {
            return false;
        }
        self.lines[irq as usize] |= 1u8 << slot.0;
        true
    }

    /// Records `slot` deasserting `irq`.
    /// Returns `true` ONLY when no other C-Bus slot is still asserting `irq` (wired-OR),
    /// indicating it is safe to call `pic.clear_irq(irq)`.
    pub fn deassert(&mut self, slot: CbusSlotId, irq: u8) -> bool {
        if slot.index() >= CBUS_MAX_SLOTS || irq >= 16 {
            return false;
        }
        let mask = 1u8 << slot.0;
        let line = &mut self.lines[irq as usize];
        let was_asserted = (*line & mask) != 0;
        *line &= !mask;
        was_asserted && *line == 0
    }

    /// Clears all IRQ lines held by `slot` (used when detaching a board).
    /// Returns the list of IRQ numbers whose wired-OR line dropped to 0.
    pub fn release_slot(&mut self, slot: CbusSlotId) -> Vec<u8> {
        let mut cleared = Vec::new();
        if slot.index() >= CBUS_MAX_SLOTS {
            return cleared;
        }
        let mask = 1u8 << slot.0;
        for irq in 0..16u8 {
            let line = &mut self.lines[irq as usize];
            if (*line & mask) != 0 {
                *line &= !mask;
                if *line == 0 {
                    cleared.push(irq);
                }
            }
        }
        cleared
    }

    #[allow(dead_code)]
    #[inline]
    pub fn asserted_slots(&self, irq: u8) -> u8 {
        self.lines.get(irq as usize).copied().unwrap_or(0)
    }

    #[inline]
    pub fn is_slot_asserted(&self, slot: CbusSlotId, irq: u8) -> bool {
        if slot.index() >= CBUS_MAX_SLOTS || irq >= 16 {
            return false;
        }
        (self.lines[irq as usize] & (1u8 << slot.0)) != 0
    }

    #[inline]
    pub fn lines_raw(&self) -> [u8; 16] {
        self.lines
    }
}

/// Central manager for PC-9801 logical C-Bus expansion boards.
pub struct CbusManager {
    sound86: Pc98Sound86,
    sound86_enabled: bool,
    sound86_adpcm: bool,
    sasi: Pc98Sasi,
    ide: Pc98Ide,
    mpu98ii: Pc98Mpu98ii,
    mpu98ii_enabled: bool,
    custom_slots: [Option<Box<dyn CbusDevice>>; CBUS_CUSTOM_SLOT_COUNT],
    irq_router: CbusIrqRouter,
}

impl Default for CbusManager {
    fn default() -> Self {
        Self::new()
    }
}

impl CbusManager {
    pub fn new() -> Self {
        Self {
            sound86: Pc98Sound86::new(),
            sound86_enabled: false,
            sound86_adpcm: false,
            sasi: Pc98Sasi::new(),
            ide: Pc98Ide::new(),
            mpu98ii: Pc98Mpu98ii::new(),
            mpu98ii_enabled: false,
            custom_slots: [None, None, None, None],
            irq_router: CbusIrqRouter::new(),
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub fn sound86(&self) -> &Pc98Sound86 {
        &self.sound86
    }

    #[inline]
    pub fn sound86_mut(&mut self) -> &mut Pc98Sound86 {
        &mut self.sound86
    }

    #[inline]
    pub fn sound86_enabled(&self) -> bool {
        self.sound86_enabled
    }

    pub fn set_sound86_flags(&mut self, enabled: bool, adpcm: bool) {
        self.sound86_enabled = enabled;
        self.sound86_adpcm = adpcm;
    }

    #[inline]
    pub fn sasi(&self) -> &Pc98Sasi {
        &self.sasi
    }

    #[inline]
    pub fn sasi_mut(&mut self) -> &mut Pc98Sasi {
        &mut self.sasi
    }

    #[allow(dead_code)]
    #[inline]
    pub fn ide(&self) -> &Pc98Ide {
        &self.ide
    }

    #[inline]
    pub fn ide_mut(&mut self) -> &mut Pc98Ide {
        &mut self.ide
    }

    #[inline]
    pub fn mpu98ii(&self) -> &Pc98Mpu98ii {
        &self.mpu98ii
    }

    #[inline]
    pub fn mpu98ii_mut(&mut self) -> &mut Pc98Mpu98ii {
        &mut self.mpu98ii
    }

    #[inline]
    pub fn mpu98ii_enabled(&self) -> bool {
        self.mpu98ii_enabled
    }

    pub fn set_mpu98ii_enabled(&mut self, enabled: bool) {
        self.mpu98ii_enabled = enabled;
    }

    #[allow(dead_code)]
    #[inline]
    pub fn irq_router(&self) -> &CbusIrqRouter {
        &self.irq_router
    }

    #[inline]
    pub fn irq_router_mut(&mut self) -> &mut CbusIrqRouter {
        &mut self.irq_router
    }

    /// Registers I/O ports for all active built-in and custom C-Bus slots into `Ports`.
    pub fn register_ports(&self, ports: &mut Ports) {
        // Slot 1: SASI HDD (0x80/0x82 + BIOS trap port 0x07EF write-only)
        ports.register_ports(
            Pc98Sasi::PC98_PORTS,
            Some(PortsCalleeId::Pc98CbusRead(CbusSlotId::SASI)),
            Some(PortsCalleeId::Pc98CbusWrite(CbusSlotId::SASI)),
        );
        ports.register_port(
            SASI_BIOS_TRAP_PORT,
            None,
            Some(PortsCalleeId::Pc98CbusWrite(CbusSlotId::SASI)),
        );

        // Slot 2: IDE HDD (0x0430/0x0432, 0x0640..0x064E, 0x074C/0x074E)
        ports.register_ports(
            Pc98Ide::PC98_PORTS,
            Some(PortsCalleeId::Pc98CbusRead(CbusSlotId::IDE)),
            Some(PortsCalleeId::Pc98CbusWrite(CbusSlotId::IDE)),
        );

        // Slot 0: PC-9801-86 Sound Board (only when enabled)
        if self.sound86_enabled {
            ports.register_ports(
                Pc98Sound86::OPNA_PORTS,
                Some(PortsCalleeId::Pc98CbusRead(CbusSlotId::SOUND86)),
                Some(PortsCalleeId::Pc98CbusWrite(CbusSlotId::SOUND86)),
            );
            ports.register_ports(
                Pc98Sound86::PCM86_PORTS,
                Some(PortsCalleeId::Pc98CbusRead(CbusSlotId::SOUND86)),
                Some(PortsCalleeId::Pc98CbusWrite(CbusSlotId::SOUND86)),
            );
        }

        // Slot 3: Roland MPU-PC98II MIDI Board (only when enabled)
        if self.mpu98ii_enabled {
            let mpu_ports = self.mpu98ii.io_ports();
            ports.register_ports(
                &mpu_ports,
                Some(PortsCalleeId::Pc98CbusRead(CbusSlotId::MPU98II)),
                Some(PortsCalleeId::Pc98CbusWrite(CbusSlotId::MPU98II)),
            );
        }

        // Slots 4..8: Dynamic custom boards
        for (idx, maybe_dev) in self.custom_slots.iter().enumerate() {
            if let Some(dev) = maybe_dev {
                let slot = CbusSlotId(CbusSlotId::CUSTOM_BASE + idx as u8);
                ports.register_ports(
                    dev.io_ports(),
                    Some(PortsCalleeId::Pc98CbusRead(slot)),
                    Some(PortsCalleeId::Pc98CbusWrite(slot)),
                );
            }
        }
    }

    /// Resets all C-Bus devices and clears shared IRQ router lines.
    /// Keeps mounted HDD images, loaded Sound86 rhythm samples, and attached custom boards.
    pub fn reset(&mut self, cpu_freq_hz: u64) {
        self.irq_router.reset();
        self.sasi.reset();
        self.ide.reset();
        if self.sound86_enabled {
            self.sound86
                .reset_keep_samples(self.sound86_adpcm, cpu_freq_hz);
        }
        if self.mpu98ii_enabled {
            self.mpu98ii.reset_keep_soundfont();
        }
        for dev in self.custom_slots.iter_mut().flatten() {
            dev.reset();
        }
    }

    /// Re-registers extension ROMs owned by attached custom devices into `MemoryMap`.
    pub fn register_custom_ext_roms(&self, mem_map: &mut MemoryMap) {
        for (idx, maybe_dev) in self.custom_slots.iter().enumerate() {
            if let Some(dev) = maybe_dev {
                let slot = CbusSlotId(CbusSlotId::CUSTOM_BASE + idx as u8);
                if let Some((base, bytes)) = dev.ext_rom() {
                    let _ =
                        mem_map.register_ext_rom(slot, base, bytes.to_vec(), "Custom C-Bus ROM");
                }
            }
        }
    }

    /// Dynamically attaches a custom `CbusDevice` into the first free custom slot (`4..8`),
    /// validating port conflicts and extension ROM overlaps before committing.
    pub fn attach_custom(
        &mut self,
        dev: Box<dyn CbusDevice>,
        ports: &mut Ports,
        mem_map: &mut MemoryMap,
    ) -> Result<CbusSlotId, String> {
        let Some(free_idx) = self.custom_slots.iter().position(Option::is_none) else {
            return Err("No free custom C-Bus slots available".to_string());
        };
        let slot = CbusSlotId(CbusSlotId::CUSTOM_BASE + free_idx as u8);

        for &port in dev.io_ports() {
            if ports.callee_id_r8(port).is_some() || ports.callee_id_w8(port).is_some() {
                return Err(format!(
                    "C-Bus port conflict at 0x{:04X} while attaching '{}'",
                    port,
                    dev.name()
                ));
            }
        }

        if let Some((base, bytes)) = dev.ext_rom() {
            mem_map.register_ext_rom(slot, base, bytes.to_vec(), "Custom C-Bus ROM")?;
        }

        ports.register_ports(
            dev.io_ports(),
            Some(PortsCalleeId::Pc98CbusRead(slot)),
            Some(PortsCalleeId::Pc98CbusWrite(slot)),
        );
        self.custom_slots[free_idx] = Some(dev);
        Ok(slot)
    }

    /// Detaches a custom `CbusDevice`, unregistering its ports, extension ROM, and IRQ lines.
    /// Returns the detached device and any IRQs whose wired-OR line dropped to 0.
    pub fn detach_custom(
        &mut self,
        slot: CbusSlotId,
        ports: &mut Ports,
        mem_map: &mut MemoryMap,
    ) -> Option<(Box<dyn CbusDevice>, Vec<u8>)> {
        let idx = slot.custom_index()?;
        let dev = self.custom_slots[idx].take()?;
        ports.unregister_ports(dev.io_ports());
        mem_map.unregister_ext_rom_by_slot(slot);
        let cleared_irqs = self.irq_router.release_slot(slot);
        Some((dev, cleared_irqs))
    }

    pub fn read_io8(&mut self, slot: CbusSlotId, port: u16, ctx: CbusIoCtx) -> (u8, CbusAction) {
        match slot {
            CbusSlotId::SOUND86 => {
                if !self.sound86_enabled {
                    return (0xFF, CbusAction::default());
                }
                let val = self.sound86.read_port(port, ctx.cpu_cycles, ctx.cpu_freq);
                let mut action = CbusAction::default();
                if let Some(irq) = self.sound86.take_pending_irq() {
                    action.sound86 = Some(Sound86Action {
                        raise_irq: Some(irq),
                        ..Default::default()
                    });
                }
                (val, action)
            }
            CbusSlotId::MPU98II => {
                if !self.mpu98ii_enabled {
                    return (0xFF, CbusAction::default());
                }
                let (val, m_act) = self.mpu98ii.read_port(port, ctx.cpu_cycles, ctx.cpu_freq);
                let action = CbusAction {
                    assert_irq: m_act.raise_irq,
                    deassert_irq: m_act.clear_irq,
                    mpu98ii_timer: m_act.timer,
                    ..Default::default()
                };
                (val, action)
            }
            CbusSlotId::SASI => {
                let was_irq = self.sasi.is_irq_asserted();
                let val = self.sasi.read_port(port);
                let mut action = CbusAction {
                    sync_sasi_dma: true,
                    ..Default::default()
                };
                if was_irq && !self.sasi.is_irq_asserted() {
                    action.deassert_irq = Some(SASI_IRQ);
                }
                (val, action)
            }
            CbusSlotId::IDE => {
                let was_irq = self.irq_router.is_slot_asserted(CbusSlotId::IDE, IDE_IRQ);
                let val = self.ide.read_port_u8(port, &mut self.sasi);
                let mut action = CbusAction::default();
                if self.ide.take_irq_request() {
                    action.assert_irq = Some(IDE_IRQ);
                } else if port == 0x064E && was_irq {
                    // Status register read acknowledges IDE IRQ
                    action.deassert_irq = Some(IDE_IRQ);
                }
                (val, action)
            }
            other => {
                if let Some(idx) = other.custom_index() {
                    if let Some(dev) = self.custom_slots[idx].as_mut() {
                        return dev.read_io8(port, ctx);
                    }
                }
                (0xFF, CbusAction::default())
            }
        }
    }

    pub fn write_io8(
        &mut self,
        slot: CbusSlotId,
        port: u16,
        value: u8,
        ctx: CbusIoCtx,
    ) -> CbusAction {
        match slot {
            CbusSlotId::SOUND86 => {
                if !self.sound86_enabled {
                    return CbusAction::default();
                }
                let s86 = self
                    .sound86
                    .write_port(port, value, ctx.cpu_cycles, ctx.cpu_freq);
                CbusAction {
                    sound86: Some(s86),
                    ..Default::default()
                }
            }
            CbusSlotId::MPU98II => {
                if !self.mpu98ii_enabled {
                    return CbusAction::default();
                }
                let m_act = self
                    .mpu98ii
                    .write_port(port, value, ctx.cpu_cycles, ctx.cpu_freq);
                CbusAction {
                    assert_irq: m_act.raise_irq,
                    deassert_irq: m_act.clear_irq,
                    mpu98ii_timer: m_act.timer,
                    ..Default::default()
                }
            }
            CbusSlotId::SASI => {
                if port == SASI_BIOS_TRAP_PORT {
                    self.sasi.write_bios_trap_port(value);
                    CbusAction::default()
                } else {
                    self.sasi.write_port(port, value);
                    CbusAction {
                        pump_sasi_dma: true,
                        ..Default::default()
                    }
                }
            }
            CbusSlotId::IDE => {
                let was_irq = self.irq_router.is_slot_asserted(CbusSlotId::IDE, IDE_IRQ);
                self.ide.write_port_u8(port, value, &mut self.sasi);
                let mut action = CbusAction::default();
                if self.ide.take_irq_request() {
                    action.assert_irq = Some(IDE_IRQ);
                } else if port == 0x074C && was_irq && !self.ide.is_irq_asserted() {
                    action.deassert_irq = Some(IDE_IRQ);
                }
                action
            }
            other => {
                if let Some(idx) = other.custom_index() {
                    if let Some(dev) = self.custom_slots[idx].as_mut() {
                        return dev.write_io8(port, value, ctx);
                    }
                }
                CbusAction::default()
            }
        }
    }

    /// Attempts a native 16-bit C-Bus read. Returns `None` if the slot uses standard 8-bit fallback.
    pub fn read_io16(
        &mut self,
        slot: CbusSlotId,
        port: u16,
        ctx: CbusIoCtx,
    ) -> Option<(u16, CbusAction)> {
        match slot {
            CbusSlotId::IDE if port == IDE_DATA_PORT => {
                let val = self.ide.read_data_u16(&mut self.sasi);
                let mut action = CbusAction::default();
                if self.ide.take_irq_request() {
                    action.assert_irq = Some(IDE_IRQ);
                }
                Some((val, action))
            }
            other => {
                let idx = other.custom_index()?;
                let dev = self.custom_slots[idx].as_mut()?;
                dev.read_io16(port, ctx)
            }
        }
    }

    /// Attempts a native 16-bit C-Bus write. Returns `None` if the slot uses standard 8-bit fallback.
    pub fn write_io16(
        &mut self,
        slot: CbusSlotId,
        port: u16,
        value: u16,
        ctx: CbusIoCtx,
    ) -> Option<CbusAction> {
        match slot {
            CbusSlotId::IDE if port == IDE_DATA_PORT => {
                self.ide.write_data_u16(value, &mut self.sasi);
                let mut action = CbusAction::default();
                if self.ide.take_irq_request() {
                    action.assert_irq = Some(IDE_IRQ);
                }
                Some(action)
            }
            other => {
                let idx = other.custom_index()?;
                let dev = self.custom_slots[idx].as_mut()?;
                dev.write_io16(port, value, ctx)
            }
        }
    }

    /// Builds a structured overview of all logical C-Bus slots (for diagnostics and snapshots).
    pub fn slot_infos(&self, mem_map: &MemoryMap) -> Vec<CbusSlotInfo> {
        let mut out = Vec::new();

        let mut s86_ports = Vec::new();
        if self.sound86_enabled {
            s86_ports.extend_from_slice(Pc98Sound86::OPNA_PORTS);
            s86_ports.extend_from_slice(Pc98Sound86::PCM86_PORTS);
        }
        out.push(CbusSlotInfo {
            slot: CbusSlotId::SOUND86,
            kind: CbusDeviceKind::Sound86,
            name: "PC-9801-86 Sound Board".to_string(),
            enabled: self.sound86_enabled,
            irq: self.sound86_enabled.then_some(self.sound86.irq()),
            dma_channel: None,
            io_ports: s86_ports,
            ext_rom: mem_map.ext_rom_range_for_slot(CbusSlotId::SOUND86),
        });

        let mut sasi_ports = Pc98Sasi::PC98_PORTS.to_vec();
        sasi_ports.push(SASI_BIOS_TRAP_PORT);
        out.push(CbusSlotInfo {
            slot: CbusSlotId::SASI,
            kind: CbusDeviceKind::Sasi,
            name: "PC-9801 SASI HDD I/F".to_string(),
            enabled: true,
            irq: Some(SASI_IRQ),
            dma_channel: Some(SASI_DMACH),
            io_ports: sasi_ports,
            ext_rom: mem_map.ext_rom_range_for_slot(CbusSlotId::SASI),
        });

        out.push(CbusSlotInfo {
            slot: CbusSlotId::IDE,
            kind: CbusDeviceKind::Ide,
            name: "PC-98 IDE (ATA) HDD I/F".to_string(),
            enabled: true,
            irq: Some(IDE_IRQ),
            dma_channel: None,
            io_ports: Pc98Ide::PC98_PORTS.to_vec(),
            ext_rom: mem_map.ext_rom_range_for_slot(CbusSlotId::IDE),
        });

        let mpu_ports = if self.mpu98ii_enabled {
            self.mpu98ii.io_ports().to_vec()
        } else {
            Vec::new()
        };
        out.push(CbusSlotInfo {
            slot: CbusSlotId::MPU98II,
            kind: CbusDeviceKind::Mpu98ii,
            name: "Roland MPU-PC98II MIDI I/F".to_string(),
            enabled: self.mpu98ii_enabled,
            irq: self.mpu98ii_enabled.then_some(self.mpu98ii.irq()),
            dma_channel: None,
            io_ports: mpu_ports,
            ext_rom: None,
        });

        for (idx, maybe_dev) in self.custom_slots.iter().enumerate() {
            if let Some(dev) = maybe_dev {
                let slot = CbusSlotId(CbusSlotId::CUSTOM_BASE + idx as u8);
                out.push(CbusSlotInfo {
                    slot,
                    kind: dev.kind(),
                    name: dev.name().to_string(),
                    enabled: true,
                    irq: dev.irq(),
                    dma_channel: dev.dma_channel(),
                    io_ports: dev.io_ports().to_vec(),
                    ext_rom: mem_map.ext_rom_range_for_slot(slot),
                });
            }
        }

        out
    }

    /// Captures a C-ABI-friendly POD snapshot of all logical C-Bus slots and built-in boards.
    pub fn snapshot(&self, mem_map: &MemoryMap) -> CbusSnapshot {
        let infos = self.slot_infos(mem_map);
        let mut slots = [CbusSlotSnapshot::default(); SNAPSHOT_CBUS_MAX_SLOTS];
        let count = infos.len().min(SNAPSHOT_CBUS_MAX_SLOTS);
        for (dst, info) in slots.iter_mut().take(count).zip(infos.iter()) {
            let port_first = info.io_ports.iter().copied().min().unwrap_or(0);
            let port_last = info.io_ports.iter().copied().max().unwrap_or(0);
            let (ext_rom_base, ext_rom_size) = info.ext_rom.unwrap_or((0, 0));
            *dst = CbusSlotSnapshot {
                slot_id: info.slot.0,
                kind: match info.kind {
                    CbusDeviceKind::Sound86 => CBUS_KIND_SOUND86,
                    CbusDeviceKind::Sasi => CBUS_KIND_SASI,
                    CbusDeviceKind::Ide => CBUS_KIND_IDE,
                    CbusDeviceKind::Mpu98ii => CBUS_KIND_MPU98II,
                    CbusDeviceKind::Custom => CBUS_KIND_CUSTOM,
                },
                enabled: u8::from(info.enabled),
                irq: info.irq.unwrap_or(SNAPSHOT_NONE_U8),
                dma_channel: info.dma_channel.unwrap_or(SNAPSHOT_NONE_U8),
                port_count: info.io_ports.len().min(u8::MAX as usize) as u8,
                _pad: 0,
                port_first,
                port_last,
                ext_rom_base,
                ext_rom_size,
            };
        }

        CbusSnapshot {
            slot_count: count as u8,
            _pad: [0; 7],
            slots,
            irq_lines: self.irq_router.lines_raw(),
            sound86: self.sound86.status_snapshot(self.sound86_enabled),
            mpu98ii: self.mpu98ii.status_snapshot(self.mpu98ii_enabled),
            sasi: self.sasi.status_snapshot(),
            ide: self.ide.status_snapshot(),
        }
    }

    pub fn debug_summary(&self, mem_map: &MemoryMap) -> String {
        let mut s = String::new();
        let _ = write!(
            s,
            "slot0[Sound86 en={} irq={}] slot1[SASI {}] slot2[IDE {}] slot3[MPU98II en={} {}]",
            self.sound86_enabled,
            self.sound86.irq(),
            self.sasi.debug_summary(),
            self.ide.debug_summary(),
            self.mpu98ii_enabled,
            self.mpu98ii.debug_summary(),
        );
        for (idx, maybe_dev) in self.custom_slots.iter().enumerate() {
            if let Some(dev) = maybe_dev {
                let slot = CbusSlotId(CbusSlotId::CUSTOM_BASE + idx as u8);
                let rom = mem_map
                    .ext_rom_range_for_slot(slot)
                    .map(|(b, sz)| format!(" rom={:05X}+{:X}", b, sz))
                    .unwrap_or_default();
                let _ = write!(
                    s,
                    " slot{}[{} irq={:?}{} {}]",
                    slot.0,
                    dev.name(),
                    dev.irq(),
                    rom,
                    dev.debug_summary()
                );
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cbus_irq_router_wired_or_sharing() {
        let mut router = CbusIrqRouter::new();

        // Both SASI (slot 1) and IDE (slot 2) assert shared IRQ 9
        assert!(router.assert(CbusSlotId::SASI, 9));
        assert!(router.assert(CbusSlotId::IDE, 9));
        assert_eq!(router.asserted_slots(9), (1 << 1) | (1 << 2));

        // Deasserting SASI must NOT clear PIC IRQ 9 while IDE still asserts it
        assert!(!router.deassert(CbusSlotId::SASI, 9));
        assert_eq!(router.asserted_slots(9), 1 << 2);

        // Deasserting IDE drops wired-OR line to 0 -> safe to clear PIC IRQ 9
        assert!(router.deassert(CbusSlotId::IDE, 9));
        assert_eq!(router.asserted_slots(9), 0);

        // Re-deasserting an already-low line returns false
        assert!(!router.deassert(CbusSlotId::IDE, 9));
    }

    #[test]
    fn cbus_irq_router_release_slot_clears_only_unshared_irqs() {
        let mut router = CbusIrqRouter::new();
        let custom = CbusSlotId(CbusSlotId::CUSTOM_BASE);

        router.assert(CbusSlotId::SASI, 9);
        router.assert(custom, 9);
        router.assert(custom, 6);

        let cleared = router.release_slot(custom);
        assert_eq!(cleared, vec![6]);
        assert_eq!(router.asserted_slots(9), 1 << CbusSlotId::SASI.0);
        assert_eq!(router.asserted_slots(6), 0);
    }
}
