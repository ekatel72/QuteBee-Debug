# Third-Party Licenses and Attributions

QuteBee-Debug is distributed as a whole under the **GNU General Public License v2.0 or later (`GPL-2.0-or-later`)** (see [LICENSE](LICENSE)).

Portions of the Rust source code (and historical C sources in Git history) are ported from or derived from the following open-source projects. All upstream and direct dependency licenses are compatible with `GPL-2.0-or-later`.

---

## 1. XTulator

- **Project**: [mikechambers84/XTulator](https://github.com/mikechambers84/XTulator)
- **Original License**: GNU General Public License v2.0 or later (`GPL-2.0-or-later`)
- **Copyright**: Copyright (C) 2020 Mike Chambers
- **Affected Files**:
  - `src-core/src/machine/cpu/*`
  - `src-core/src/machine/chipset/i8237.rs`, `pic8259.rs`, `pit8253.rs`
  - `src-core/src/machine/modules/audio/pcspeaker.rs`
  - `src-core/src/machine/machine_definition.rs`, `machine_impl.rs`, `memory_map.rs`, `ports.rs`, `timing.rs`, `data_bus/*`
  - Historical C source files under `XTulator/` in earlier Git commits

---

## 2. Historical Third-Party Components (Removed)

Earlier Git commits contained IBM PC/XT compatibility modules derived from Bochs (`LGPL-2.0-or-later`), Nuked-OPL3 (`LGPL-2.1-or-later`), and MAME Sound Blaster 16 (`BSD-3-Clause`). These files (`vga.rs`, `vga_core.rs`, `nukedopl.rs`, `envelope.rs`, `processor.rs`, `sb16.rs`, `bios_disk.rs`, `bios_disk_hle.rs`, `mouse.rs`, `uart.rs`, `rtc.rs`) have been completely removed from the current codebase.

---

## 3. Clean-Room Hardware Behavior References

PC-9801 hardware register behaviors, I/O maps, and timings were researched and verified against public documentation and the following reference emulators:

- **Neko Project II / NP2kai** (`MIT` / `GPL-2.0`) — PC-9801 chipset, GDC/GRCG/EGC, uPD765A FDC, keyboard, uPD4990, MPU-PC98II, and PC-9801-86 (OPNA/86PCM) behavior reference.
- **MAME** (`BSD-3-Clause`) — NEC V30 cycle timing table (`devices/cpu/nec/necinstr.hxx`) and PC-98 keyboard reference.

---

## 4. Direct Rust Crate Dependencies

### `qutebee-core` (`src-core`)

| Crate | License | Purpose |
|---|---|---|
| `rustysynth` | `MIT` (ported from MeltySynth by Nobuaki Tanaka) | Pure-Rust SoundFont 2 (`.sf2`) synthesizer for MPU-PC98II GM / GS / XG MIDI output (`sf2_synth.rs`) |
| `encoding_rs` | `(Apache-2.0 OR MIT)` | Shift_JIS / JIS X 0208 decoding for PC-9801 TVRAM-to-UTF-8 text extraction |
| `serde` | `MIT OR Apache-2.0` | Configuration serialization/deserialization |
| `anyhow` | `MIT OR Apache-2.0` | Error handling |
| `chrono` | `MIT OR Apache-2.0` | Host wall-clock provider for uPD4990A RTC (`HostLocal` mode) |
| `log` | `MIT OR Apache-2.0` | Logging facade |

### `qutebee-gui` (`src-gui`)

| Crate | License | Purpose |
|---|---|---|
| `eframe` (`egui`) | `MIT OR Apache-2.0` | Cross-platform desktop windowing and immediate-mode GUI |
| `cpal` | `Apache-2.0` | Cross-platform low-latency audio output |
| `rfd` | `MIT` | Native asynchronous file open/save dialogs |
| `icns` | `MIT` | Embedded macOS `.icns` icon decoding for window icon |
| `directories` | `MIT OR Apache-2.0` | Platform-standard config directory resolution |
| `toml` / `toml_edit` | `MIT OR Apache-2.0` | Comment-preserving `config.toml` reading and atomic writing |
| `chrono` | `MIT OR Apache-2.0` | Diagnostic report timestamps |
| `env_logger` | `MIT OR Apache-2.0` | Runtime log filter backend |
| `winresource` | `MIT` | Windows build-time `.ico` icon and version resource embedding (`src-gui/build.rs`, Windows build dependency only) |

### `qutebee-debug` (`src-debug`)

| Crate | License | Purpose |
|---|---|---|
| `iced-x86` | `MIT` | Pure-Rust 16-bit x86 / 80286 instruction decoder & Intel syntax disassembler (`disasm.rs`) |
| `anyhow` | `MIT OR Apache-2.0` | Error handling |
| `serde` / `toml` | `MIT OR Apache-2.0` | Headless `config.toml` parsing |
| `log` | `MIT OR Apache-2.0` | Logging facade |

---

## 5. Optional Bundled CJK UI Fonts

By default, QuteBee-Debug discovers standard OS Japanese/CJK fonts at runtime and does **not** ship font binaries in this repository.
If a downstream packager bundles a CJK font under `assets/fonts/` (e.g., **Noto Sans JP** under `OFL-1.1`, **M+ 1p** under `OFL-1.1`, or **IPAexGothic** under the `IPA Font License Agreement v1.0`), include the corresponding font license notice alongside the redistributed package.
