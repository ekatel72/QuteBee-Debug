mod cpu_state;
mod i286_pm;
mod i286_types;
mod instruction_set;
mod opcodes_00_7f;
mod opcodes_286_0f;
mod opcodes_80_ff;
mod opcodes_v30_0f;

#[cfg(test)]
mod i286_tests;
#[cfg(test)]
mod v30_tests;

pub use cpu_state::*;
pub(crate) use i286_types::CpuFault;
pub use i286_types::CpuModel;
pub use instruction_set::BYTE_REG_TABLE;
