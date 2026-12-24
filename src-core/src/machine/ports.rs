// SPDX-License-Identifier: GPL-2.0-or-later
//
// Ported to Rust and modified from XTulator (`XTulator/ports.c`).
// Original work: Copyright (C) 2020 Mike Chambers (GPL-2.0-or-later).

use crate::machine::cbus::CbusSlotId;
use crate::machine::chipset::pc98_sys::Pc98DipSw;
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortsCalleeId {
    Pc98PicRead,
    Pc98PicWrite,
    Pc98PitRead,
    Pc98PitWrite,
    Pc98DmacReadPort,
    Pc98DmacWritePort,
    Pc98DmacReadPage,
    Pc98DmacWritePage,
    Pc98DmacWriteBound,
    Pc98SysPortRead,
    Pc98SysPortWrite,
    Pc98PrinterRead,
    Pc98PrinterWrite,
    Pc98RtcWrite,
    Pc98NmiWrite,
    Pc98CpuCtrlRead,
    Pc98CpuCtrlWrite,
    Pc98DipSwRead,
    Pc98DipSwWrite,
    Pc98NecIoRead,
    Pc98NecIoWrite,
    Pc98ArticRead,
    Pc98ArticWrite,
    Pc98GdcRead,
    Pc98GdcWrite,
    Pc98GrcgRead,
    Pc98GrcgWrite,
    Pc98EgcWrite,
    Pc98CrtcWrite,
    Pc98CgRomRead,
    Pc98CgRomWrite,
    Pc98KbdRead,
    Pc98KbdWrite,
    Pc98MouseRead,
    Pc98MouseWrite,
    Pc98FdcRead,
    Pc98FdcWrite,
    Pc98CbusRead(CbusSlotId),
    Pc98CbusWrite(CbusSlotId),

    // --- PC-98 RS-232C stub (out of scope) ---
    Pc98Rs232cStubRead,
    Pc98Rs232cStubWrite,
}

pub struct Ports {
    low_read8: [Option<PortsCalleeId>; 256],
    low_write8: [Option<PortsCalleeId>; 256],
    high_read8: HashMap<u16, PortsCalleeId>,
    high_write8: HashMap<u16, PortsCalleeId>,
}

impl Ports {
    pub fn new() -> Ports {
        Ports {
            low_read8: [None; 256],
            low_write8: [None; 256],
            high_read8: HashMap::new(),
            high_write8: HashMap::new(),
        }
    }

    pub fn clear(&mut self) {
        self.low_read8 = [None; 256];
        self.low_write8 = [None; 256];
        self.high_read8.clear();
        self.high_write8.clear();
    }

    pub fn register_port(
        &mut self,
        portnum: u16,
        read_id: Option<PortsCalleeId>,
        write_id: Option<PortsCalleeId>,
    ) {
        if portnum < 256 {
            if let Some(id) = read_id {
                self.low_read8[portnum as usize] = Some(id);
            }
            if let Some(id) = write_id {
                self.low_write8[portnum as usize] = Some(id);
            }
        } else {
            if let Some(id) = read_id {
                self.high_read8.insert(portnum, id);
            }
            if let Some(id) = write_id {
                self.high_write8.insert(portnum, id);
            }
        }
    }

    pub fn register_ports(
        &mut self,
        ports: &[u16],
        read_id: Option<PortsCalleeId>,
        write_id: Option<PortsCalleeId>,
    ) {
        for &port in ports {
            self.register_port(port, read_id, write_id);
        }
    }

    pub fn callee_id_r8(&self, portnum: u16) -> Option<PortsCalleeId> {
        if portnum < 256 {
            self.low_read8[portnum as usize]
        } else if let Some(&id) = self.high_read8.get(&portnum) {
            Some(id)
        } else if Pc98DipSw::matches_port(portnum) {
            Some(PortsCalleeId::Pc98DipSwRead)
        } else {
            None
        }
    }

    pub fn callee_id_w8(&self, portnum: u16) -> Option<PortsCalleeId> {
        if portnum < 256 {
            self.low_write8[portnum as usize]
        } else if let Some(&id) = self.high_write8.get(&portnum) {
            Some(id)
        } else if Pc98DipSw::matches_port(portnum) {
            Some(PortsCalleeId::Pc98DipSwWrite)
        } else {
            None
        }
    }

    pub fn unregister_port(&mut self, portnum: u16) {
        if portnum < 256 {
            self.low_read8[portnum as usize] = None;
            self.low_write8[portnum as usize] = None;
        } else {
            self.high_read8.remove(&portnum);
            self.high_write8.remove(&portnum);
        }
    }

    pub fn unregister_ports(&mut self, ports: &[u16]) {
        for &port in ports {
            self.unregister_port(port);
        }
    }
}

impl Default for Ports {
    fn default() -> Self {
        Self::new()
    }
}
