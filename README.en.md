[日本語](README.md) | English

# QuteBee-Debug

**QuteBee-Debug** is a cross-platform **NEC PC-9801VX21** emulator-debugger built on top of **QuteBee**, adding dynamic analysis, scripted automation, and remote debugging capabilities.

> For details on the base emulator capabilities (NEC V30 / Intel 80286, up to 14.6 MB RAM, GDC/GRCG/EGC, FDD/HDD formats, PC-9801-86 Sound + MPU-PC98II MIDI/SoundFont 2, and `egui` GUI), please refer to the upstream **QuteBee** documentation.

## Demo Video

[![QuteBee-Debug Demo Video](./QuteBee-Debug_demo.jpg)](https://youtu.be/0P2OB_qKBds)

- **[YouTube Demo Video: `06_mouse_figure8_plot.py`](https://youtu.be/0P2OB_qKBds)**
  An end-to-end live GUI (FreeRun) automation demo: booting MS-DOS, hot-inserting `mouse_test.img`, launching `MDEMO.EXE`, automatically discovering guest bus-mouse `(x, y)` RAM addresses via differential 640 KB RAM scanning, and plotting a figure-8 using closed-loop mouse control.

## Key Additions (Over QuteBee)

### 1. Unified Headless (FFI) & GUI (IPC) Session API

- **Headless Mode (`QuteBee.headless`)**: Drives `qutebee-ffi` directly via C ABI for high-speed off-screen automation and batch analysis without rendering overhead.
- **GUI Remote Control & Handoff (`QuteBee.launch_gui` / `QuteBee.attach_gui`)**: Connects to the `qutebee-debug` GUI over local IPC (Unix domain socket or `127.0.0.1` TCP with token authentication), allowing seamless transitions between scripted automation and live human interaction (FreeRun ↔ Pause).
- **Non-Destructive & Deterministic Execution**: Enforces copy-on-write read-only disks (`--disk-readonly` / `disk_readonly=True`, no host disk writes) and fixed RTC epochs (`--deterministic-rtc`) for reproducible runs.

### 2. Native Rust Debugging & Dynamic Analysis Engine (`qutebee-debug`)

- **Breakpoints & Watchpoints**:
  - Execution breakpoints (`CS:IP` or physical address)
  - Memory watchpoints (physical address range: Read / Write / ReadWrite)
  - I/O port breakpoints (port range, R/W, optional C-Bus slot filter)
  - Software interrupts (`INT` number with optional `AH` / `AX` filter) and hardware IRQs
- **High-Speed Ring-Buffer Tracing**: Native Rust recording for `EXEC`, `IO`, `INT`, and `DMA` events.
- **CPU / Memory Inspection & Disassembly**:
  - Read/write 16-bit CPU registers and FLAGS, single-instruction step (`step_instruction`), and step-over (`CALL` / `INT` / `REP`)
  - Physical and `SEG:OFF` memory read/write, masked byte-pattern search, and CP932 (Shift_JIS) string search
  - Pure-Rust 16-bit x86 / 80286 + NEC V30 disassembler powered by `iced-x86`
- **Deterministic Capture & I/O**:
  - UTF-8 TVRAM text extraction, PNG/PPM framebuffer screenshots, 48 kHz stereo WAV recording (`AudioRecorder`), `FrameArchive` ring buffer, floppy hot-swap, and keyboard/mouse input injection

### 3. PC-98 Bus Mouse Discovery & Closed-Loop Control (`mouse_helper`)

- **Differential RAM Scanning (`find_mouse_xy_addresses`)**: Scans 640 KB conventional RAM to automatically locate guest mouse `(x, y)` coordinate variables.
- **Additional Discovery Methods**: Mouse I/O port (`0x7FD9`–`0x7FDF`) reader tracing (`trace_mouse_port_readers`), framebuffer/TVRAM micro-movement cursor diffing (`detect_cursor_by_diff`), and `INT 33h` coordinate reads.
- **Target Positioning (`move_mouse_to` / `click_at`)**: Feedback-controlled convergence and clicking for relative-only PC-98 bus mouse hardware.

### 4. GDB Remote Serial Protocol (RSP) Server

- Zero-dependency Python GDB RSP server for `i8086` (16-bit Real Mode) (`qutebee-gdb-rsp` / `python3 -m qutebee_debug.gdb_rsp`).
- Compatible with **GNU GDB**, **Ghidra Debugger**, **IDA Pro**, and **Radare2 / Rizin** across Headless, GUI, and `--attach` modes.

### 5. MCP Server for AI Agents

- Zero-dependency Model Context Protocol (MCP) stdio server implementing JSON-RPC 2.0 (`2025-03-26` / `2024-11-05`) (`qutebee-mcp` / `python3 -m qutebee_debug.mcp_server`).
- Exposes **24 tools** covering session lifecycle, stepping, inline PNG screenshots, UTF-8 text screen capture, keyboard/mouse control, floppy management, CPU registers, memory read/write/search, disassembly, breakpoints, and trace buffers.

### 6. GUI Debugger Controls & Extended CLI

- Adds **Pause / Resume / Step Frame / Step Instruction** controls and an IPC connection badge to the `egui` desktop UI.
- Extends CLI flags with IPC endpoint, initial pause, non-destructive disk, deterministic RTC, audio/SF2 skip, and archive capacity options.

## Architecture

| Path | Crate / Package | Role |
|---|---|---|
| `src-core/` | `qutebee-core` | Headless deterministic PC-9801 core (`ExecutionObserver`, `SystemSnapshot`, `FrameOutput`) |
| `src-debug/` | `qutebee-debug` | Breakpoints, trace buffers, disassembler, memory search, `FrameArchive`, local IPC protocol |
| `src-ffi/` | `qutebee-ffi` | C ABI shared library (`libqutebee_ffi.{dylib,so}` / `qutebee_ffi.dll`, `include/qutebee_ffi.h`) |
| `src-gui/` | `qutebee-gui` (`qutebee-debug`) | `egui` desktop GUI + debug step/pause controls + local IPC server |
| `python/` | `qutebee_debug` | Zero-dependency Python 3 SDK (optional NumPy/Pillow acceleration), `mouse_helper`, GDB RSP, MCP server |

## Quick Start

### 1. ROM Files & Configuration (Bundled Default & Optional Hardware ROMs)

QuteBee-Debug bundles a clean-room alternative ROM set (**QB-BIOS Rom Set**) under `qb-bios/` and configures it as the default in `config.example.toml` (and the GUI auto-detects `qb-bios/` when starting without a `config.toml`), so FreeDOS(98) and patched NEC MS-DOS can boot out of the box without real NEC hardware ROMs.

Proprietary NEC PC-9801 ROMs, SoundFont (`.sf2`) files, and MS-DOS boot disks are **not** bundled. If you need genuine N88-BASIC(86) or strict original-ROM compatibility, you can replace these paths in Settings or `config.toml` with ROM dumps from your own hardware:

| Default File (`qb-bios/`) | Size | Role |
|---|---|---|
| `qb_bios.rom` (`bios.rom`) | 96 KB (`0x18000`) | Required (System BIOS) |
| `qb_itf.rom` (`itf.rom`) | 32 KB (`0x08000`) | Required (ITF ROM) |
| `qb_font.rom` (`font.rom`) | 288,768 bytes (`0x46800`) | Recommended (required for Japanese glyphs) |
| `qb_sound.rom` (`sound.rom`) | 16 KB (`0x04000`) | Optional (PC-9801-26K / 86 compatible Sound ROM) |
| `sasi.rom` *(user-supplied)* | 4 KB (`0x01000`) | Optional (built-in stub used when omitted) |
| `2608_*.wav` *(user-supplied)* | 6 WAV files | Optional (auto-detected next to `sound_rom` / `bios_rom` for OPNA rhythm) |

```bash
cp config.example.toml config.toml
# Edit fd0 / hd0 or replace ROM paths in config.toml as needed
```

### 2. Build Rust Artifacts

Build both the FFI library and the GUI binary:

```bash
cargo build --release -p qutebee-ffi -p qutebee-gui
```

### 3. Python Setup (Optional)

`qutebee_debug` requires Python 3.10+ with no mandatory third-party dependencies. Use `PYTHONPATH=python` directly or install in editable mode:

```bash
# Run directly without installing
PYTHONPATH=python python3 -c "import qutebee_debug; print(qutebee_debug.__file__)"

# Or install editable (also registers `qutebee-gdb-rsp` and `qutebee-mcp` commands)
pip install -e ./python

# Optional: install NumPy & Pillow for faster RAM scanning and image encoding
pip install -e "./python[media]"
```

### 4. Minimal Python Example

```python
from qutebee_debug import QuteBee, StopReason

with QuteBee.headless(
    "config.toml",
    deterministic_rtc=(1995, 1, 1, 0, 0, 0),
    disk_readonly=True,
    skip_sf2=True,
) as emu:
    # Break on DOS INT 21h AH=3Dh (Open File)
    bp_id = emu.breakpoints.add_soft_int(0x21, ah=0x3D)
    res = emu.run_until_break(max_frames=1800, render=False)
    if res.stop_reason == StopReason.OBSERVER_BREAK:
        path = emu.mem.read_cstr(emu.regs.ds, emu.regs.dx, encoding="cp932")
        print(f"INT 21h/3Dh @ {emu.regs.cs:04X}:{emu.regs.ip:04X} -> {path}")
        for line in emu.disassemble(emu.regs.cs, emu.regs.ip, count=5):
            print(f"  {line.cs:04X}:{line.ip:04X}  {line.text}")
```

### 5. GUI CLI Options

```text
qutebee-debug [OPTIONS]
  -c, --config <PATH>                Path to config.toml (no fallback search)
  -a, --autostart                    Skip settings window and start emulation immediately
  --control-socket <PATH>            Listen for local IPC on Unix domain socket (macOS/Linux)
  --control-port <PORT>              Listen for local IPC on 127.0.0.1:<PORT> (0 = ephemeral)
  --control-token <TOKEN>            Shared auth token for IPC (auto-generated for --control-port if omitted)
  --paused                           Start emulation paused at frame 0 waiting for GUI/IPC control
  --disk-readonly                    Force non-destructive FDD/HDD CoW mode (no host disk writes)
  --deterministic-rtc <DATETIME>     Fix RTC epoch (YYYY-MM-DDTHH:MM:SS)
  --skip-sf2                         Skip MIDI SoundFont (.sf2) loading
  --disable-audio-synth              Disable Sound86/MPU-PC98II synthesis
  --archive-capacity <N>             Initial FrameArchive ring capacity (default: 0)
  -h, --help                         Show this help
```

### 6. Running GDB RSP & MCP Servers

```bash
# GDB RSP server (Headless, GUI, or attach to running GUI)
PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp config.toml --port 1234
PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp config.toml --gui --port 1234
PYTHONPATH=python python3 -m qutebee_debug.gdb_rsp --attach tcp://127.0.0.1:54321 --token <TOKEN> --port 1234

# Connect from GDB:
# (gdb) set architecture i8086
# (gdb) target remote 127.0.0.1:1234

# MCP server (stdio JSON-RPC 2.0)
PYTHONPATH=python python3 -m qutebee_debug.mcp_server
```

## Patching NEC MS-DOS Images (`tools/qb_dospatch.py`)

Because the bundled clean-room `qb-bios/qb_bios.rom` intentionally omits NEC copyright strings, genuine NEC MS-DOS (`3.10–3.30C`, `3.30D`, `5.00A`, `5.00A-H`) fails its `IO.SYS` machine check on boot. Use `tools/qb_dospatch.py` to create a **non-destructive patched copy** of your own MS-DOS floppy or HDD image (the source image is never modified):

```bash
# Inspect IO.SYS without modifying anything
python3 tools/qb_dospatch.py --check path/to/dos.img

# Create a patched copy (source image remains untouched)
python3 tools/qb_dospatch.py path/to/dos.img -o path/to/dos_patched.img
```

- **Supported containers**: Raw `.img` (FDD/HDD), Anex86 `.fdi` / `.hdi`, T98-Next `.nhd`, T98 `.thd`, Virtual98 `.vhd`.
- **Extra options**: `--partition N` selects a FAT volume on multi-partition HDD images; `--force` overwrites an existing `--output` file (refuses to overwrite the input file).

## Example Scripts (`python/examples/`)

| Script | Description |
|---|---|
| `01_boot_and_capture.py` | Automated MS-DOS boot, command execution, PNG / UTF-8 text / WAV capture |
| `02_int21_tracer.py` | `INT 21h` / `INT 18h` call tracer with CP932 argument decoding and JSONL export |
| `03_memory_watch_reverse.py` | Reverse-engineer memory/VRAM writers with disassembly (`--auto-mouse` supported) |
| `04_gui_handoff.py` | Automated navigation, mouse click, and BP setup followed by live GUI FreeRun handoff & REPL |
| `05_mimpi_batch_record.py` | Hot-insert `mimpi.img` into FDD2 and batch-record `play` / `play5` / `play8.bat` to WAV |
| `06_mouse_figure8_plot.py` | Launch `MDEMO.EXE` from `mouse_test.img`, auto-discover mouse RAM coords, and plot a figure-8 ([Demo Video](https://youtu.be/0P2OB_qKBds)) |

Example commands:

```bash
# 06: Bus mouse figure-8 plot (live GUI mode)
PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py config.toml

# 06: Headless run with screenshot output
PYTHONPATH=python python3 python/examples/06_mouse_figure8_plot.py config.toml --headless --save-screenshot figure8.png
```

## Running Tests

Run the unified Rust + `cbindgen` header freshness + Python regression test suite:

```bash
python3 scripts/run_ci_tests.py
# or
./scripts/run_ci_tests.sh
```

## License & Third-Party Attributions

- **QuteBee-Debug** (Rust crates and Python package) is licensed under the **GNU General Public License v2.0 or later (`GPL-2.0-or-later`)**. See [LICENSE](LICENSE) for the full text and [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for upstream attributions, dependency notices, and bundled `qb-bios/qb_font.rom` bitmap font licenses (Shinonome and Misaki).
- **Third-Party DOS Software in Sample Disk Images** (`python/examples/mouse_test.img` and `python/examples/mimpi.img`) is **not** covered by `GPL-2.0-or-later` and remains subject to the respective authors' copyright notices and distribution terms (including non-commercial / free-of-charge restrictions):
  - **LSI C-86 Ver 3.30 Trial Edition (試食版)** (LSI Japan Co., Ltd., [Vector](https://www.vector.co.jp/soft/maker/lsi/se001169.html)) — Used to build the DOS sample executables (`MDEMO.EXE`, `GTEST.EXE`) inside `mouse_test.img`.
  - **Kyodo Seisaku Graphic Library (共同製作 Graphic Library)** (Misick, Priss, Riddle ][ / 謎の二面相, Kem / けむ, [Vector](https://www.vector.co.jp/soft/dos/prog/se008423.html)) — Linked into the DOS sample executables and included inside `mouse_test.img`.
  - **MIMPI** (Saito / ［斎　藤］, [Vector](https://www.vector.co.jp/soft/dos/art/se003886.html)) — Included inside `mimpi.img` for the audio batch-recording example.

See the "Third-Party DOS Software in Example Disk Images" section in [THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md) for full details.
