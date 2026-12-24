// SPDX-License-Identifier: GPL-2.0-or-later

use super::{
    IPC_ERR_INVALID_ARG, IPC_HEADER_SIZE, IPC_MAGIC, IPC_MAX_PAYLOAD_BYTES, IPC_OK, IPC_VERSION,
};
use qutebee_core::emu_api::{CpuRegPatch, SystemSnapshot, SNAPSHOT_ABI_VERSION};
use std::io::{self, Read, Write};
use std::mem::size_of;

/// Length-prefixed binary IPC message frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IpcFrame {
    pub opcode: u16,
    pub status: i32,
    pub payload: Vec<u8>,
}

impl IpcFrame {
    pub fn request(opcode: u16, payload: Vec<u8>) -> Self {
        Self {
            opcode,
            status: IPC_OK,
            payload,
        }
    }

    pub fn ok(opcode: u16, payload: Vec<u8>) -> Self {
        Self {
            opcode,
            status: IPC_OK,
            payload,
        }
    }

    pub fn err(opcode: u16, status: i32, message: impl Into<String>) -> Self {
        Self {
            opcode,
            status,
            payload: message.into().into_bytes(),
        }
    }
}

/// Control state payload returned directly by `OP_PING` / `OP_GET_CONTROL_STATE` /
/// `OP_PAUSE` / `OP_RESUME` (32 bytes little-endian), and appended after a 1-byte `reached`
/// flag in `OP_WAIT_FOR_PAUSE` (33 bytes total).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct IpcControlState {
    pub mode: u8,
    pub client_connected: u8,
    pub cs: u16,
    pub ip: u16,
    pub last_stop_reason: u32,
    pub last_break_id: u32,
    pub frame_number: u64,
    pub total_cycles: u64,
}

impl IpcControlState {
    pub const WIRE_SIZE: usize = 32;

    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(Self::WIRE_SIZE);
        out.push(self.mode);
        out.push(self.client_connected);
        out.extend_from_slice(&self.cs.to_le_bytes());
        out.extend_from_slice(&self.ip.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&self.last_stop_reason.to_le_bytes());
        out.extend_from_slice(&self.last_break_id.to_le_bytes());
        out.extend_from_slice(&self.frame_number.to_le_bytes());
        out.extend_from_slice(&self.total_cycles.to_le_bytes());
        out
    }

    pub fn decode(data: &[u8]) -> Result<Self, (i32, String)> {
        if data.len() != Self::WIRE_SIZE {
            return Err((
                IPC_ERR_INVALID_ARG,
                format!(
                    "Expected {} bytes for IpcControlState, got {}",
                    Self::WIRE_SIZE,
                    data.len()
                ),
            ));
        }
        let mut r = PayloadReader::new(data);
        let mode = r.read_u8()?;
        let client_connected = r.read_u8()?;
        let cs = r.read_u16()?;
        let ip = r.read_u16()?;
        r.skip(2)?;
        let last_stop_reason = r.read_u32()?;
        let last_break_id = r.read_u32()?;
        let frame_number = r.read_u64()?;
        let total_cycles = r.read_u64()?;
        Ok(Self {
            mode,
            client_connected,
            cs,
            ip,
            last_stop_reason,
            last_break_id,
            frame_number,
            total_cycles,
        })
    }
}

/// Bounds-checked sequential cursor for decoding little-endian IPC request payloads.
pub(crate) struct PayloadReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> PayloadReader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub(crate) fn read_u8(&mut self) -> Result<u8, (i32, String)> {
        let v = *self.buf.get(self.pos).ok_or_else(|| {
            (
                IPC_ERR_INVALID_ARG,
                "Truncated u8 field in IPC payload".to_string(),
            )
        })?;
        self.pos += 1;
        Ok(v)
    }

    pub(crate) fn read_bool(&mut self) -> Result<bool, (i32, String)> {
        Ok(self.read_u8()? != 0)
    }

    pub(crate) fn read_u16(&mut self) -> Result<u16, (i32, String)> {
        let s = self.read_exact(2, "u16")?;
        Ok(u16::from_le_bytes([s[0], s[1]]))
    }

    pub(crate) fn read_u32(&mut self) -> Result<u32, (i32, String)> {
        let s = self.read_exact(4, "u32")?;
        Ok(u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_i32(&mut self) -> Result<i32, (i32, String)> {
        let s = self.read_exact(4, "i32")?;
        Ok(i32::from_le_bytes([s[0], s[1], s[2], s[3]]))
    }

    pub(crate) fn read_u64(&mut self) -> Result<u64, (i32, String)> {
        let s = self.read_exact(8, "u64")?;
        Ok(u64::from_le_bytes([
            s[0], s[1], s[2], s[3], s[4], s[5], s[6], s[7],
        ]))
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<(), (i32, String)> {
        let _ = self.read_exact(n, "padding")?;
        Ok(())
    }

    pub(crate) fn read_bytes(
        &mut self,
        len: usize,
        label: &str,
    ) -> Result<&'a [u8], (i32, String)> {
        let end = self.pos.checked_add(len).ok_or_else(|| {
            (
                IPC_ERR_INVALID_ARG,
                format!("Overflow reading {label} in IPC payload"),
            )
        })?;
        let s = self.buf.get(self.pos..end).ok_or_else(|| {
            (
                IPC_ERR_INVALID_ARG,
                format!("Truncated {label} in IPC payload"),
            )
        })?;
        self.pos = end;
        Ok(s)
    }

    pub(crate) fn rest(&self) -> &'a [u8] {
        &self.buf[self.pos..]
    }

    fn read_exact(&mut self, n: usize, ty: &str) -> Result<&'a [u8], (i32, String)> {
        let end = self.pos.checked_add(n).ok_or_else(|| {
            (
                IPC_ERR_INVALID_ARG,
                format!("Truncated {ty} field in IPC payload"),
            )
        })?;
        let s = self.buf.get(self.pos..end).ok_or_else(|| {
            (
                IPC_ERR_INVALID_ARG,
                format!("Truncated {ty} field in IPC payload"),
            )
        })?;
        self.pos = end;
        Ok(s)
    }
}

/// Encodes the `OP_HELLO` response payload (16 bytes):
/// `ipc_version (u16), _pad (u16), snapshot_abi_version (u32), snapshot_size (u32), cpu_patch_size (u32)`.
pub fn encode_hello_response() -> Vec<u8> {
    let mut out = Vec::with_capacity(16);
    out.extend_from_slice(&IPC_VERSION.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&SNAPSHOT_ABI_VERSION.to_le_bytes());
    out.extend_from_slice(&(size_of::<SystemSnapshot>() as u32).to_le_bytes());
    out.extend_from_slice(&(size_of::<CpuRegPatch>() as u32).to_le_bytes());
    out
}

/// Writes a framed IPC message to `writer` and flushes.
pub fn write_frame<W: Write>(writer: &mut W, frame: &IpcFrame) -> io::Result<()> {
    if frame.payload.len() > IPC_MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("IPC payload exceeds limit: {} bytes", frame.payload.len()),
        ));
    }
    let mut header = [0u8; IPC_HEADER_SIZE];
    header[0..4].copy_from_slice(&IPC_MAGIC);
    header[4..6].copy_from_slice(&IPC_VERSION.to_le_bytes());
    header[6..8].copy_from_slice(&frame.opcode.to_le_bytes());
    header[8..12].copy_from_slice(&frame.status.to_le_bytes());
    header[12..16].copy_from_slice(&(frame.payload.len() as u32).to_le_bytes());
    writer.write_all(&header)?;
    if !frame.payload.is_empty() {
        writer.write_all(&frame.payload)?;
    }
    writer.flush()
}

/// Reads a single framed IPC message from `reader`. Returns `Ok(None)` on clean EOF.
pub fn read_frame<R: Read>(reader: &mut R) -> io::Result<Option<IpcFrame>> {
    let mut header = [0u8; IPC_HEADER_SIZE];
    let mut read_so_far = 0usize;
    while read_so_far < IPC_HEADER_SIZE {
        match reader.read(&mut header[read_so_far..]) {
            Ok(0) => {
                if read_so_far == 0 {
                    return Ok(None);
                }
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "Truncated IPC frame header",
                ));
            }
            Ok(n) => {
                read_so_far += n;
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }

    if header[0..4] != IPC_MAGIC {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Invalid IPC magic: {:?}", &header[0..4]),
        ));
    }
    let version = u16::from_le_bytes([header[4], header[5]]);
    if version != IPC_VERSION {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Unsupported IPC protocol version: {version} (expected {IPC_VERSION})"),
        ));
    }
    let opcode = u16::from_le_bytes([header[6], header[7]]);
    let status = i32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    let payload_len = u32::from_le_bytes([header[12], header[13], header[14], header[15]]) as usize;
    if payload_len > IPC_MAX_PAYLOAD_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("IPC payload too large: {payload_len} bytes"),
        ));
    }
    let mut payload = vec![0u8; payload_len];
    if payload_len > 0 {
        reader.read_exact(&mut payload)?;
    }
    Ok(Some(IpcFrame {
        opcode,
        status,
        payload,
    }))
}
