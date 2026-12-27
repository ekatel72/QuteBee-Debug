// SPDX-License-Identifier: GPL-2.0-or-later

use crate::config::{ConfigChangeSection, MouseInputMode};
use crate::keymap::{KeyAssignOutcome, Pc98KeyCategory};
use eframe::egui;
use qutebee_core::emu_api::{
    CpuModel, DiskActivityKind, DiskImageKind, DiskInitFill, FddDriveStatus, HddGeometry,
    SasiDriveStatus, Sf2Metadata,
};
use qutebee_core::types::{
    format_ext_mem_label, PC98_MPU98II_DEFAULT_IRQ, PC98_MPU98II_DEFAULT_PORT,
};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const CJK_FONT_KEY: &str = "qutebee_cjk_fallback";
const CJK_FONT_ENV_VAR: &str = "QUTEBEE_CJK_FONT";

static CACHED_CJK_FONT: OnceLock<Option<Arc<egui::FontData>>> = OnceLock::new();

/// GUI display language persisted in `config.toml` (`[ui] language = "eng" | "jpn"`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum UiLanguage {
    #[default]
    #[serde(
        rename = "eng",
        alias = "Eng",
        alias = "en",
        alias = "EN",
        alias = "english"
    )]
    Eng,
    #[serde(
        rename = "jpn",
        alias = "Jpn",
        alias = "ja",
        alias = "JA",
        alias = "japanese"
    )]
    Jpn,
}

impl UiLanguage {
    pub const fn config_str(self) -> &'static str {
        match self {
            Self::Eng => "eng",
            Self::Jpn => "jpn",
        }
    }

    pub const fn display_name(self) -> &'static str {
        match self {
            Self::Eng => "English (Eng)",
            Self::Jpn => "日本語 (Jpn)",
        }
    }
}

/// Compile-time exhaustive static UI translation table.
pub struct Texts {
    // --- Top Menu Bar ---
    pub menu_file: &'static str,
    pub menu_save_disk_changes: &'static str,
    pub menu_save_config: &'static str,
    pub menu_create_disk_image: &'static str,
    pub menu_exit: &'static str,
    pub menu_emulate: &'static str,
    pub menu_soft_reset: &'static str,
    pub menu_hard_reset: &'static str,
    pub menu_settings: &'static str,
    pub menu_fdd_open: &'static str,
    pub menu_fdd_eject: &'static str,
    pub menu_fdd_write_protect: &'static str,
    pub menu_fdd_in_memory: &'static str,
    pub menu_fdd_empty: &'static str,
    pub menu_hdd: &'static str,
    pub menu_hdd_not_mounted: &'static str,
    pub menu_hdd_flush_changes: &'static str,
    pub menu_hdd_create_blank: &'static str,
    pub menu_hdd_configure: &'static str,
    pub menu_window: &'static str,
    pub menu_software_keyboard: &'static str,
    pub menu_language: &'static str,
    pub menu_mouse_input_mode: &'static str,
    pub menu_debug_pause: &'static str,
    pub menu_debug_resume: &'static str,
    pub menu_debug_step_frame: &'static str,
    pub menu_debug_step_instruction: &'static str,
    pub btn_dismiss: &'static str,
    pub menu_help: &'static str,
    pub menu_export_diag_text: &'static str,
    pub menu_export_diag_json: &'static str,
    pub menu_export_diag_busy_hover: &'static str,
    pub menu_about: &'static str,
    pub diag_collecting_notice: &'static str,
    pub diag_save_dialog_title_text: &'static str,
    pub diag_save_dialog_title_json: &'static str,
    pub filter_text_files: &'static str,
    pub filter_json_files: &'static str,
    pub about_title: &'static str,
    pub about_tagline: &'static str,
    pub about_license_label: &'static str,
    pub about_privacy_note: &'static str,
    pub btn_close: &'static str,

    // --- Main Viewport & Status Bar ---
    pub waiting_video_signal: &'static str,
    pub title_settings_suffix: &'static str,
    pub title_mouse_captured: &'static str,
    pub title_mouse_free: &'static str,
    pub status_mouse_captured: &'static str,
    pub status_mouse_free: &'static str,
    pub drive_state_idle: &'static str,
    pub drive_state_empty: &'static str,
    pub drive_state_not_mounted: &'static str,
    pub drive_state_reading: &'static str,
    pub drive_state_writing: &'static str,

    // --- Launcher / Running Settings Window / Exit Modal ---
    pub launcher_heading: &'static str,
    pub btn_save_config: &'static str,
    pub btn_revert: &'static str,
    pub btn_start_emulator: &'static str,
    pub btn_exit: &'static str,
    pub settings_window_title: &'static str,
    pub settings_restart_required_banner: &'static str,
    pub settings_apply_disabled_hover: &'static str,
    pub btn_apply: &'static str,
    pub btn_apply_restart: &'static str,
    pub btn_cancel: &'static str,
    pub exit_modal_heading: &'static str,
    pub exit_modal_body: &'static str,
    pub btn_save_and_exit: &'static str,
    pub btn_exit_without_saving: &'static str,

    // --- File Dialog Filters ---
    pub filter_pc98_floppy: &'static str,
    pub filter_pc98_hdd: &'static str,
    pub filter_rom_files: &'static str,
    pub filter_sf2_files: &'static str,
    pub filter_keymap_toml: &'static str,
    pub filter_raw_disk_img: &'static str,
    pub filter_all_files: &'static str,

    // --- Settings Tabs & Shared Controls ---
    pub tab_system: &'static str,
    pub tab_rom_disks: &'static str,
    pub tab_sound: &'static str,
    pub tab_keyboard: &'static str,
    pub tab_switches: &'static str,
    pub status_badge_ok: &'static str,
    pub status_badge_missing: &'static str,
    pub status_badge_required: &'static str,
    pub status_badge_none: &'static str,
    pub btn_browse: &'static str,
    pub btn_clear: &'static str,
    pub btn_reset: &'static str,

    // --- Settings: System Tab ---
    pub sys_cpu_heading: &'static str,
    pub sys_cpu_restart_warn: &'static str,
    pub sys_cpu_v30: &'static str,
    pub sys_cpu_i286: &'static str,
    pub sys_cpu_port_hint: &'static str,
    pub sys_ext_mem_heading: &'static str,
    pub sys_ext_mem_restart_warn: &'static str,
    pub sys_ext_mem_i286_only: &'static str,
    pub sys_ext_mem_capacity: &'static str,
    pub sys_ext_mem_hole_15m: &'static str,
    pub sys_clock_heading: &'static str,
    pub sys_clock_live_hint: &'static str,
    pub sys_clock_range_hint: &'static str,
    pub sys_clock_target: &'static str,
    pub sys_clock_presets: &'static str,
    pub sys_timing_heading: &'static str,
    pub sys_io_wait_checkbox: &'static str,
    pub sys_io_wait_hint: &'static str,
    pub sys_pit_8mhz_checkbox: &'static str,
    pub sys_ui_heading: &'static str,
    pub sys_language_label: &'static str,
    pub sys_language_hint: &'static str,
    pub sys_mouse_sens_label: &'static str,
    pub sys_mouse_mode_label: &'static str,
    pub sys_mouse_mode_auto: &'static str,
    pub sys_mouse_mode_raw: &'static str,
    pub sys_mouse_mode_pointer_delta: &'static str,
    pub sys_mouse_mode_hint: &'static str,
    pub mouse_mode_auto_fallback_tag: &'static str,

    // --- Settings: ROM & Disks Tab ---
    pub rd_fdd_heading: &'static str,
    pub rd_create_blank_btn: &'static str,
    pub rd_fdd_formats: &'static str,
    pub rd_fdd_live_hint: &'static str,
    pub rd_fdd1_dialog_title: &'static str,
    pub rd_fdd2_dialog_title: &'static str,
    pub rd_fdd_wp_checkbox: &'static str,
    pub rd_fdd_wp_hover: &'static str,
    pub rd_hdd_heading: &'static str,
    pub rd_hdd_formats: &'static str,
    pub rd_hdd_restart_warn: &'static str,
    pub rd_hdd1_dialog_title: &'static str,
    pub rd_hdd2_dialog_title: &'static str,
    pub rd_rom_heading: &'static str,
    pub rd_rom_restart_warn: &'static str,
    pub rd_bios_label: &'static str,
    pub rd_bios_dialog: &'static str,
    pub rd_itf_label: &'static str,
    pub rd_itf_dialog: &'static str,
    pub rd_font_label: &'static str,
    pub rd_font_dialog: &'static str,
    pub rd_sound_rom_label: &'static str,
    pub rd_sound_rom_dialog: &'static str,
    pub rd_sasi_rom_label: &'static str,
    pub rd_sasi_rom_dialog: &'static str,

    // --- Settings: Sound Tab ---
    pub snd_vol_heading: &'static str,
    pub snd_vol_reset: &'static str,
    pub snd_vol_live_hint: &'static str,
    pub snd_vol_master: &'static str,
    pub snd_vol_opna: &'static str,
    pub snd_vol_pcm86: &'static str,
    pub snd_vol_midi: &'static str,
    pub snd_vol_beep: &'static str,
    pub snd_86_heading: &'static str,
    pub snd_86_restart_warn: &'static str,
    pub snd_86_enable: &'static str,
    pub snd_86_irq: &'static str,
    pub snd_86_adpcm: &'static str,
    pub snd_mpu_heading: &'static str,
    pub snd_mpu_restart_warn: &'static str,
    pub snd_mpu_enable: &'static str,
    pub snd_mpu_port: &'static str,
    pub snd_mpu_irq: &'static str,
    pub snd_sf2_label: &'static str,
    pub snd_sf2_dialog: &'static str,
    pub snd_sf2_missing_hint: &'static str,

    // --- Settings: Keyboard Tab ---
    pub kbd_heading: &'static str,
    pub kbd_live_hint: &'static str,
    pub kbd_soft_phys_checkbox: &'static str,
    pub kbd_soft_phys_hover: &'static str,
    pub kbd_file_label: &'static str,
    pub kbd_builtin_default: &'static str,
    pub kbd_load_btn: &'static str,
    pub kbd_load_dialog: &'static str,
    pub kbd_save_btn: &'static str,
    pub kbd_save_dialog: &'static str,
    pub kbd_detach_btn: &'static str,
    pub kbd_detach_hover: &'static str,
    pub kbd_detached_msg: &'static str,
    pub kbd_reset_all_btn: &'static str,
    pub kbd_restored_default_msg: &'static str,
    pub kbd_cat_all: &'static str,
    pub kbd_search_label: &'static str,
    pub kbd_search_hint: &'static str,
    pub kbd_swap_on_conflict: &'static str,
    pub kbd_swap_on_conflict_hover: &'static str,
    pub kbd_col_pc98_key: &'static str,
    pub kbd_col_scan: &'static str,
    pub kbd_col_host_keys: &'static str,
    pub kbd_col_actions: &'static str,
    pub kbd_unassigned: &'static str,
    pub kbd_press_any_key: &'static str,
    pub kbd_btn_assign: &'static str,

    // --- Settings: Switches Tab ---
    pub sw_dip_heading: &'static str,
    pub sw_reset_vx21: &'static str,
    pub sw_dip_boot_note: &'static str,
    pub sw_hex_value: &'static str,
    pub sw_binary_prefix: &'static str,
    pub sw_mem_heading: &'static str,
    pub sw_mem_note: &'static str,
    pub sw_msw1_line200: &'static str,
    pub sw_msw1_smooth: &'static str,
    pub sw_msw3_ndp_v30: &'static str,
    pub sw_msw3_ndp_v30_hover: &'static str,
    pub sw_msw3_ndp_286: &'static str,
    pub sw_msw3_ndp_286_hover: &'static str,
    pub sw_msw4_sound_rom: &'static str,
    pub sw_msw4_sound_rom_hover: &'static str,
    pub dipsw1_bits: [&'static str; 8],
    pub dipsw2_bits: [&'static str; 8],
    pub dipsw3_bits: [&'static str; 8],
    pub memsw_descs: [&'static str; 8],

    // --- Disk Creator Dialog ---
    pub dc_window_title: &'static str,
    pub dc_intro: &'static str,
    pub dc_tab_fdd: &'static str,
    pub dc_tab_sasi: &'static str,
    pub dc_tab_ide: &'static str,
    pub dc_fdd_preset_label: &'static str,
    pub dc_sasi_preset_label: &'static str,
    pub dc_sasi_over40_note: &'static str,
    pub dc_ide_preset_label: &'static str,
    pub dc_ide_zero_tip: &'static str,
    pub dc_after_creation: &'static str,
    pub dc_do_not_mount: &'static str,
    pub dc_mount_fdd1: &'static str,
    pub dc_mount_fdd2: &'static str,
    pub dc_do_not_assign: &'static str,
    pub dc_assign_hdd1: &'static str,
    pub dc_assign_hdd2: &'static str,
    pub dc_hdd_restart_warn: &'static str,
    pub dc_initial_fill_label: &'static str,
    pub dc_btn_create_save: &'static str,

    // --- Software Keyboard ---
    pub sk_viewport_title: &'static str,
    pub sk_embedded_title: &'static str,
    pub sk_physical_input: &'static str,
    pub sk_physical_input_hover: &'static str,
    pub sk_modifiers_label: &'static str,
    pub sk_mode_oneshot: &'static str,
    pub sk_mode_oneshot_hover: &'static str,
    pub sk_mode_lock: &'static str,
    pub sk_mode_lock_hover: &'static str,
    pub sk_hold_mode: &'static str,
    pub sk_hold_mode_hover: &'static str,
    pub sk_release_all: &'static str,
}

pub const TEXTS_ENG: Texts = Texts {
    // --- Top Menu Bar ---
    menu_file: "File",
    menu_save_disk_changes: "Save Disk Changes",
    menu_save_config: "Save Config",
    menu_create_disk_image: "Create Disk Image...",
    menu_exit: "Exit",
    menu_emulate: "Emulate",
    menu_soft_reset: "Soft Reset",
    menu_hard_reset: "Hard Reset",
    menu_settings: "Settings...",
    menu_fdd_open: "Open...",
    menu_fdd_eject: "Eject",
    menu_fdd_write_protect: "Write Protect",
    menu_fdd_in_memory: "(In-memory image)",
    menu_fdd_empty: "(Empty)",
    menu_hdd: "HDD",
    menu_hdd_not_mounted: "(Not mounted)",
    menu_hdd_flush_changes: "Flush HDD Changes",
    menu_hdd_create_blank: "Create Blank Disk Image...",
    menu_hdd_configure: "Configure HDD in Settings...",
    menu_window: "Window",
    menu_software_keyboard: "Software Keyboard",
    menu_language: "Language",
    menu_mouse_input_mode: "Mouse Input Mode",
    btn_dismiss: "Dismiss",
    menu_help: "Help",
    menu_export_diag_text: "Export Diagnostic Report (Text)...",
    menu_export_diag_json: "Export Diagnostic Report (JSON)...",
    menu_export_diag_busy_hover: "Diagnostic capture is already in progress...",
    menu_about: "About QuteBee-Debug...",
    menu_debug_pause: "Pause",
    menu_debug_resume: "Resume",
    menu_debug_step_frame: "Step Frame",
    menu_debug_step_instruction: "Step Instruction",
    diag_collecting_notice: "Collecting diagnostic report (30 frames)...",
    diag_save_dialog_title_text: "Export Diagnostic Report (Text)",
    diag_save_dialog_title_json: "Export Diagnostic Report (JSON)",
    filter_text_files: "Text Files (*.txt)",
    filter_json_files: "JSON Files (*.json)",
    about_title: "About QuteBee-Debug",
    about_tagline: "NEC PC-9801VX21 Emulator & Debugger written in Rust",
    about_license_label: "License: GNU General Public License v2.0 or later (GPL-2.0-or-later)",
    about_privacy_note:
        "Diagnostic reports redact all local ROM/disk/SoundFont file paths before saving.",
    btn_close: "Close",

    // --- Main Viewport & Status Bar ---
    waiting_video_signal: "Waiting for video signal...",
    title_settings_suffix: "Settings",
    title_mouse_captured: "mouse: captured (Ctrl+Alt+Click / middle-click releases)",
    title_mouse_free: "mouse: free (click screen to capture)",
    status_mouse_captured: "Mouse Captured (Ctrl+Alt+Click or Middle Click to release)",
    status_mouse_free: "Click screen to capture mouse",
    drive_state_idle: "Idle",
    drive_state_empty: "Empty",
    drive_state_not_mounted: "Not mounted",
    drive_state_reading: "Reading",
    drive_state_writing: "Writing",

    // --- Launcher / Running Settings Window / Exit Modal ---
    launcher_heading: "QuteBee-Debug — PC-9801VX21 Settings",
    btn_save_config: "Save Config",
    btn_revert: "Revert",
    btn_start_emulator: "  Start Emulator  ",
    btn_exit: "Exit",
    settings_window_title: "Settings",
    settings_restart_required_banner:
        "Some modified settings require restarting the emulator to take effect.",
    settings_apply_disabled_hover:
        "Some modified settings require restarting the emulator. Use 'Apply & Restart'.",
    btn_apply: "Apply",
    btn_apply_restart: "Apply & Restart",
    btn_cancel: "Cancel",
    exit_modal_heading: "Save configuration changes?",
    exit_modal_body: "The following settings were modified during this session:",
    btn_save_and_exit: "Save & Exit",
    btn_exit_without_saving: "Exit Without Saving",

    // --- File Dialog Filters ---
    filter_pc98_floppy: "PC-98 Floppy Images",
    filter_pc98_hdd: "PC-98 SASI/IDE HDD Images",
    filter_rom_files: "ROM Files",
    filter_sf2_files: "SoundFont 2 Files",
    filter_keymap_toml: "Keymap TOML",
    filter_raw_disk_img: "Raw Disk Image (*.img)",
    filter_all_files: "All Files",

    // --- Settings Tabs & Shared Controls ---
    tab_system: "System / Clock",
    tab_rom_disks: "ROM & Disks",
    tab_sound: "Sound",
    tab_keyboard: "Keyboard",
    tab_switches: "DIPSW & Memory SW",
    status_badge_ok: "[OK]",
    status_badge_missing: "[Missing]",
    status_badge_required: "[Required]",
    status_badge_none: "(None)",
    btn_browse: "Browse...",
    btn_clear: "Clear",
    btn_reset: "Reset",

    // --- Settings: System Tab ---
    sys_cpu_heading: "CPU Model",
    sys_cpu_restart_warn:
        "Changing the CPU model requires restarting the emulator (use 'Apply & Restart').",
    sys_cpu_v30: "NEC V30 (Real Mode only)",
    sys_cpu_i286: "Intel 80286 (Real/Protected Mode)",
    sys_cpu_port_hint:
        "Port 0x42 bit1 (V30=1 / 80286=0) and A20 control port 0xF6 follow this selection.",
    sys_ext_mem_heading: "Extended Memory (Protected RAM)",
    sys_ext_mem_restart_warn:
        "Changing extended memory requires restarting the emulator (use 'Apply & Restart').",
    sys_ext_mem_i286_only: "Extended memory (>1MB) is only active when Intel 80286 is selected.",
    sys_ext_mem_capacity: "Capacity:",
    sys_ext_mem_hole_15m:
        "Enable 15MB–16MB memory hole (port 0x043B bit2=1; caps extended RAM at 14.0 MB)",
    sys_clock_heading: "CPU Clock",
    sys_clock_live_hint: "Clock changes can be applied live (range: 5.0–100.0 MHz).",
    sys_clock_range_hint: "Adjustable range: 5.0–100.0 MHz.",
    sys_clock_target: "Target CPU clock:",
    sys_clock_presets: "Presets:",
    sys_timing_heading: "Timing & Hardware Accuracy",
    sys_io_wait_checkbox:
        "Enable PC-9801 I/O wait states (OUT 5Fh ~0.6us, C-Bus wait, DMA bus hold)",
    sys_io_wait_hint: "Can be toggled live to test timing-sensitive software.",
    sys_pit_8mhz_checkbox:
        "Use 8MHz-series PIT base clock (1.9968 MHz, port 0x42 bit5=1; restart required)",
    sys_ui_heading: "Input / UI",
    sys_language_label: "Display language:",
    sys_language_hint: "Applies immediately without restarting.",
    sys_mouse_sens_label: "Bus mouse sensitivity:",
    sys_mouse_mode_label: "Mouse input mode:",
    sys_mouse_mode_auto: "Auto (Guard RDP/VM)",
    sys_mouse_mode_raw: "Raw Input",
    sys_mouse_mode_pointer_delta: "Pointer Delta (RDP/VM)",
    sys_mouse_mode_hint:
        "Use 'Pointer Delta (RDP/VM)' if the mouse sticks to a corner under Remote Desktop or Tart/VM guests.",
    mouse_mode_auto_fallback_tag: "Auto (Fallback: Delta)",

    // --- Settings: ROM & Disks Tab ---
    rd_fdd_heading: "Floppy Disk Images (FDD)",
    rd_create_blank_btn: "Create Blank Disk Image (*.img)...",
    rd_fdd_formats:
        "Supported formats: FDI, D88/D98, NFD (R0/R1), FDD (VFD), FIX, FIM, DCU/DCP, DIP, \
         HDM, FLP, BIN, IMG, TFD, DSK, 2HD (raw), HD5, HDB.",
    rd_fdd_live_hint: "FDD image and write-protect changes applied here take effect immediately.",
    rd_fdd1_dialog_title: "Select FDD1 (A:) Image",
    rd_fdd2_dialog_title: "Select FDD2 (B:) Image",
    rd_fdd_wp_checkbox: "Write Protect (read-only)",
    rd_fdd_wp_hover:
        "Prevents the guest OS/software from writing to this floppy image. \
         Host read-only files and D88 header flags are also respected.",
    rd_hdd_heading: "Hard Disk Images (SASI <=40MB / IDE >40MB..=2GB)",
    rd_hdd_formats:
        "Supported formats: HDI, NHD, THD, VHD/HDD, IMG (SASI 256B/sec or IDE 256B/512B/sec up to 2GB).",
    rd_hdd_restart_warn:
        "Changing HDD images requires restarting the emulator (use 'Apply & Restart').",
    rd_hdd1_dialog_title: "Select HDD1 (#0) Image",
    rd_hdd2_dialog_title: "Select HDD2 (#1) Image",
    rd_rom_heading: "PC-9801 ROM Images",
    rd_rom_restart_warn:
        "Changing ROM paths requires restarting the emulator (use 'Apply & Restart').",
    rd_bios_label: "BIOS ROM (96KB, required)",
    rd_bios_dialog: "Select PC-98 BIOS ROM (96KB)",
    rd_itf_label: "ITF ROM (32KB, required)",
    rd_itf_dialog: "Select PC-98 ITF ROM (32KB)",
    rd_font_label: "Font ROM (optional)",
    rd_font_dialog: "Select PC-98 Font ROM",
    rd_sound_rom_label: "Sound ROM (16KB, optional)",
    rd_sound_rom_dialog: "Select PC-9801-86 Sound ROM (16KB)",
    rd_sasi_rom_label: "SASI BIOS ROM (4KB, optional — built-in stub used when omitted)",
    rd_sasi_rom_dialog: "Select PC-98 SASI Extension BIOS ROM (4KB)",

    // --- Settings: Sound Tab ---
    snd_vol_heading: "Volume Balance",
    snd_vol_reset: "Reset (100%)",
    snd_vol_live_hint: "Volume sliders take effect immediately on Apply.",
    snd_vol_master: "Master:",
    snd_vol_opna: "FM / SSG / Rhythm (OPNA):",
    snd_vol_pcm86: "86PCM (FIFO PCM):",
    snd_vol_midi: "MIDI (SF2 Synth):",
    snd_vol_beep: "PC-98 BEEP:",
    snd_86_heading: "PC-9801-86 Sound Board (YM2608 OPNA + 86PCM)",
    snd_86_restart_warn:
        "Changing Sound86 enable/IRQ/ADPCM requires restarting the emulator ('Apply & Restart').",
    snd_86_enable: "Enable PC-9801-86 Sound Board",
    snd_86_irq: "Sound86 IRQ:",
    snd_86_adpcm: "Enable OPNA ADPCM (256KB RAM)",
    snd_mpu_heading: "Roland MPU-PC98II MIDI & SoundFont 2 (GM / GS / XG)",
    snd_mpu_restart_warn:
        "Changing MPU-PC98II enable/port/IRQ requires restarting ('Apply & Restart'). \
         Changing the SoundFont (.sf2) file applies live without restart.",
    snd_mpu_enable: "Enable MPU-PC98II MIDI Board (C-Bus Slot 3)",
    snd_mpu_port: "Base I/O Port:",
    snd_mpu_irq: "MPU IRQ:",
    snd_sf2_label: "SoundFont 2 (.sf2):",
    snd_sf2_dialog: "Select SoundFont 2 (.sf2) File",
    snd_sf2_missing_hint:
        "No SoundFont (.sf2) selected: MPU-PC98II I/O will respond, but MIDI audio will be silent.",

    // --- Settings: Keyboard Tab ---
    kbd_heading: "PC-9801 Keyboard Mapping (Key Swapping)",
    kbd_live_hint: "Keymap changes take effect immediately on Apply.",
    kbd_soft_phys_checkbox:
        "Software Keyboard: Enable physical keyboard coexistence by default",
    kbd_soft_phys_hover:
        "Forward physical keyboard input even while the Software Keyboard window has focus. \
         Mutually exclusive with Lock / Hold Mode.",
    kbd_file_label: "Keymap file:",
    kbd_builtin_default: "(Built-in Default)",
    kbd_load_btn: "Load Keymap...",
    kbd_load_dialog: "Load Keymap TOML",
    kbd_save_btn: "Save Keymap...",
    kbd_save_dialog: "Save Keymap TOML",
    kbd_detach_btn: "Detach File",
    kbd_detach_hover:
        "Stop referencing external keymap file (keeps current edits inline in config.toml).",
    kbd_detached_msg: "Detached keymap file (stored inline)",
    kbd_reset_all_btn: "Reset All to Default",
    kbd_restored_default_msg: "Restored built-in default keymap",
    kbd_cat_all: "All",
    kbd_search_label: "Search:",
    kbd_search_hint: "e.g. HELP, XFER, Shift, F1",
    kbd_swap_on_conflict: "Swap on conflict",
    kbd_swap_on_conflict_hover:
        "When checked, assigning a host key already bound to another PC-98 key \
         swaps the two bindings automatically.",
    kbd_col_pc98_key: "PC-98 Key",
    kbd_col_scan: "Scan",
    kbd_col_host_keys: "Host Key(s)",
    kbd_col_actions: "Actions",
    kbd_unassigned: "(Unassigned)",
    kbd_press_any_key: "Press any host key...",
    kbd_btn_assign: "Assign",

    // --- Settings: Switches Tab ---
    sw_dip_heading: "DIP Switches (SW1 / SW2 / SW3)",
    sw_reset_vx21: "Reset to VX21 Default",
    sw_dip_boot_note:
        "Note: BIOS reads most DIP switches at boot. Reset after applying if needed.",
    sw_hex_value: "Hex value:",
    sw_binary_prefix: "binary:",
    sw_mem_heading: "Memory Switch (SW1-SW8, Battery-Backed SRAM)",
    sw_mem_note:
        "Persisted in config.toml. You can also hold End (PC-98 HELP) at boot to edit \
         Memory Switches inside the BIOS setup screen; changes made there are synced automatically.",
    sw_msw1_line200: "MSW1 bit1: 200-line CRT",
    sw_msw1_smooth: "MSW1 bit3: Smooth text scroll",
    sw_msw3_ndp_v30: "MSW3 bit3: NDP/FPU (V30)",
    sw_msw3_ndp_v30_hover:
        "Numeric Data Processor (8087) present flag for V30. Keep OFF if game audio breaks.",
    sw_msw3_ndp_286: "MSW3 bit4: NDP/FPU (286/386+)",
    sw_msw3_ndp_286_hover:
        "Numeric Data Processor (80287/387) present flag. Keep OFF if game audio breaks.",
    sw_msw4_sound_rom: "MSW4 bit3: Sound ROM (0xCC000)",
    sw_msw4_sound_rom_hover:
        "Enables the PC-9801-26K/86 Sound ROM at 0xCC000 for N88-BASIC(86). Turn OFF if the PC-9801-86 board is disabled.",
    dipsw1_bits: [
        "bit0: Scan freq (0=24kHz Hi-Res / 1=15kHz)",
        "bit1: BASIC / GDC mode (SW1-2)",
        "bit2: System / Printer ID bit4 (SW1-3)",
        "bit3: FDD 1MB/2HD mode (SW1-4)",
        "bit4: Bus mouse I/F (SW1-5)",
        "bit5: Bus mouse / Display (SW1-6)",
        "bit6: Display / 24kHz flag (SW1-7)",
        "bit7: GDC / Printer ID bit3 (SW1-8)",
    ],
    dipsw2_bits: [
        "bit0: Mode (1=Normal / 0=Terminal)",
        "bit1: Text columns (1=80 / 0=40)",
        "bit2: Text lines (0=25 / 1=20)",
        "bit3: Memory SW init (0=Preserve / 1=Reset)",
        "bit4: Extended BIOS / System mode (SW2-5)",
        "bit5: Fixed disk (SASI) boot enable (SW2-6)",
        "bit6: FDD mode (1=Fixed 2HD / 0=Auto)",
        "bit7: GDC clock (1=2.5MHz / 0=5.0MHz)",
    ],
    dipsw3_bits: [
        "bit0: FDD 640KB / 1MB (SW3-1)",
        "bit1: FDD motor control (SW3-2)",
        "bit2: DMA wait (SW3-3)",
        "bit3: RS-232C mode (SW3-4)",
        "bit4: System bus mode (SW3-5)",
        "bit5: Internal HDD / Mouse Port C (SW3-6)",
        "bit6: Extended ROM / BIOS (SW3-7)",
        "bit7: CPU mode (0=80286 / 1=V30)",
    ],
    memsw_descs: [
        "Display / Text scroll / CRT scan",
        "RS-232C speed, parity & stop bits",
        "RAM size & NDP/FPU (bit3:V30, bit4:286+)",
        "Extended ROM / N88-BASIC (bit3: Sound ROM 0xCC000)",
        "Boot device & drive priority",
        "Modem / Hardcopy / Monitor mode",
        "RAM drive / Expansion / Reserved",
        "System compatibility / Checksum",
    ],

    // --- Disk Creator Dialog ---
    dc_window_title: "Create Blank Disk Image (*.img)",
    dc_intro: "Creates a raw sector image (*.img) for PC-9801.",
    dc_tab_fdd: "Floppy Disk (FDD)",
    dc_tab_sasi: "Hard Disk (SASI HDD <=40MB)",
    dc_tab_ide: "IDE HDD (>40MB)",
    dc_fdd_preset_label: "Floppy capacity preset:",
    dc_sasi_preset_label: "SASI HDD capacity preset (256B/sector):",
    dc_sasi_over40_note:
        "Note: For capacities over 40MB (512B/sector), select the 'IDE HDD (>40MB)' tab.",
    dc_ide_preset_label: "IDE HDD capacity preset (512B/sector, >40MB):",
    dc_ide_zero_tip: "Tip: '0x00 (Zero-filled)' initializes large images instantaneously.",
    dc_after_creation: "After creation:",
    dc_do_not_mount: "Do not mount",
    dc_mount_fdd1: "Mount to FDD1 (A:)",
    dc_mount_fdd2: "Mount to FDD2 (B:)",
    dc_do_not_assign: "Do not assign",
    dc_assign_hdd1: "Assign to HDD1 (#0)",
    dc_assign_hdd2: "Assign to HDD2 (#1)",
    dc_hdd_restart_warn:
        "HDD assignment updates configuration; restart the emulator to boot/detect the new HDD.",
    dc_initial_fill_label: "Initial fill byte:",
    dc_btn_create_save: "Create & Save As...",

    // --- Software Keyboard ---
    sk_viewport_title: "QuteBee-Debug — PC-9801 Software Keyboard",
    sk_embedded_title: "PC-9801 Software Keyboard",
    sk_physical_input: "Physical Input",
    sk_physical_input_hover:
        "Accept physical keyboard input while this window is focused.\n\
         Mutually exclusive with Modifier Lock, Hold Mode, and right-click key lock \
         (enabling releases all held/locked keys to prevent stuck keys).",
    sk_modifiers_label: "Modifiers:",
    sk_mode_oneshot: "One-Shot",
    sk_mode_oneshot_hover:
        "Clicking SHIFT/CTRL/GRPH arms a one-shot modifier (auto-released after the next key).",
    sk_mode_lock: "Lock",
    sk_mode_lock_hover:
        "Clicking SHIFT/CTRL/GRPH toggles persistent lock.\n\
         Mutually exclusive with Physical Input (turns Physical Input OFF automatically).",
    sk_hold_mode: "Hold Mode",
    sk_hold_mode_hover:
        "Clicking any key toggles hold-lock (e.g. HELP + Reset).\n\
         Mutually exclusive with Physical Input (turns Physical Input OFF automatically).",
    sk_release_all: "Release All",
};

pub const TEXTS_JPN: Texts = Texts {
    // --- Top Menu Bar ---
    menu_file: "ファイル",
    menu_save_disk_changes: "ディスク変更を保存",
    menu_save_config: "設定を保存",
    menu_create_disk_image: "空ディスクイメージを作成...",
    menu_exit: "終了",
    menu_emulate: "エミュレート",
    menu_soft_reset: "ソフトリセット",
    menu_hard_reset: "ハードリセット",
    menu_settings: "設定...",
    menu_fdd_open: "開く...",
    menu_fdd_eject: "取り出し",
    menu_fdd_write_protect: "ライトプロテクト",
    menu_fdd_in_memory: "(メモリ上のイメージ)",
    menu_fdd_empty: "(空)",
    menu_hdd: "HDD",
    menu_hdd_not_mounted: "(未接続)",
    menu_hdd_flush_changes: "HDD 変更を書き出し",
    menu_hdd_create_blank: "空ディスクイメージを作成...",
    menu_hdd_configure: "設定画面で HDD を構成...",
    menu_window: "ウィンドウ",
    menu_software_keyboard: "ソフトウェアキーボード",
    menu_language: "言語 / Language",
    menu_mouse_input_mode: "マウス入力モード",
    btn_dismiss: "閉じる",
    menu_help: "ヘルプ",
    menu_export_diag_text: "診断レポートを出力 (テキスト)...",
    menu_export_diag_json: "診断レポートを出力 (JSON)...",
    menu_export_diag_busy_hover: "診断レポートを収集中です...",
    menu_about: "QuteBee-Debug について...",
    menu_debug_pause: "一時停止",
    menu_debug_resume: "再開",
    menu_debug_step_frame: "1 フレーム実行",
    menu_debug_step_instruction: "1 命令ステップ",
    diag_collecting_notice: "診断レポートを収集中 (30 フレーム)...",
    diag_save_dialog_title_text: "診断レポートを保存 (テキスト)",
    diag_save_dialog_title_json: "診断レポートを保存 (JSON)",
    filter_text_files: "テキストファイル (*.txt)",
    filter_json_files: "JSON ファイル (*.json)",
    about_title: "QuteBee-Debug について",
    about_tagline: "Rust 製 NEC PC-9801VX21 エミュレータ・デバッガ",
    about_license_label: "ライセンス: GNU General Public License v2.0 or later (GPL-2.0-or-later)",
    about_privacy_note:
        "診断レポート出力時、ローカルの ROM・ディスク・SoundFont パスはすべて伏字化されます。",
    btn_close: "閉じる",

    // --- Main Viewport & Status Bar ---
    waiting_video_signal: "映像信号を待機中...",
    title_settings_suffix: "設定",
    title_mouse_captured: "マウス: キャプチャ中 (Ctrl+Alt+クリック / 中クリックで解除)",
    title_mouse_free: "マウス: 解放 (画面クリックでキャプチャ)",
    status_mouse_captured: "マウスキャプチャ中 (Ctrl+Alt+クリック または中クリックで解除)",
    status_mouse_free: "画面をクリックしてマウスをキャプチャ",
    drive_state_idle: "待機中",
    drive_state_empty: "空",
    drive_state_not_mounted: "未接続",
    drive_state_reading: "読込中",
    drive_state_writing: "書込中",

    // --- Launcher / Running Settings Window / Exit Modal ---
    launcher_heading: "QuteBee-Debug — PC-9801VX21 設定",
    btn_save_config: "設定を保存",
    btn_revert: "変更を元に戻す",
    btn_start_emulator: "  エミュレータを起動  ",
    btn_exit: "終了",
    settings_window_title: "設定",
    settings_restart_required_banner: "一部の変更を反映するにはエミュレータの再起動が必要です。",
    settings_apply_disabled_hover:
        "再起動が必要な項目が変更されています。「適用して再起動」を使用してください。",
    btn_apply: "適用",
    btn_apply_restart: "適用して再起動",
    btn_cancel: "キャンセル",
    exit_modal_heading: "設定の変更を保存しますか？",
    exit_modal_body: "このセッションで以下の設定が変更されました:",
    btn_save_and_exit: "保存して終了",
    btn_exit_without_saving: "保存せず終了",

    // --- File Dialog Filters ---
    filter_pc98_floppy: "PC-98 フロッピーイメージ",
    filter_pc98_hdd: "PC-98 SASI/IDE HDD イメージ",
    filter_rom_files: "ROM ファイル",
    filter_sf2_files: "SoundFont 2 ファイル",
    filter_keymap_toml: "キーマップ TOML",
    filter_raw_disk_img: "ベタイメージ (*.img)",
    filter_all_files: "すべてのファイル",

    // --- Settings Tabs & Shared Controls ---
    tab_system: "システム / クロック",
    tab_rom_disks: "ROM・ディスク",
    tab_sound: "サウンド",
    tab_keyboard: "キーボード",
    tab_switches: "DIPSW・メモリSW",
    status_badge_ok: "[OK]",
    status_badge_missing: "[未検出]",
    status_badge_required: "[必須]",
    status_badge_none: "(未設定)",
    btn_browse: "参照...",
    btn_clear: "クリア",
    btn_reset: "初期化",

    // --- Settings: System Tab ---
    sys_cpu_heading: "CPU モデル",
    sys_cpu_restart_warn:
        "CPU モデルの変更を反映するには再起動が必要です（「適用して再起動」を使用）。",
    sys_cpu_v30: "NEC V30 (リアルモードのみ)",
    sys_cpu_i286: "Intel 80286 (リアル/プロテクトモード)",
    sys_cpu_port_hint:
        "ポート 0x42 bit1 (V30=1 / 80286=0) および A20 制御ポート 0xF6 が連動します。",
    sys_ext_mem_heading: "拡張メモリ (プロテクト RAM)",
    sys_ext_mem_restart_warn:
        "拡張メモリ容量の変更を反映するには再起動が必要です（「適用して再起動」を使用）。",
    sys_ext_mem_i286_only: "拡張メモリ (>1MB) は Intel 80286 選択時のみ有効です。",
    sys_ext_mem_capacity: "容量:",
    sys_ext_mem_hole_15m:
        "15MB–16MB メモリホールを有効化 (ポート 0x043B bit2=1、拡張 RAM 上限 14.0 MB)",
    sys_clock_heading: "CPU クロック",
    sys_clock_live_hint: "クロック変更は実行中に即時反映できます (範囲: 5.0–100.0 MHz)。",
    sys_clock_range_hint: "設定可能範囲: 5.0–100.0 MHz。",
    sys_clock_target: "動作クロック:",
    sys_clock_presets: "プリセット:",
    sys_timing_heading: "タイミング & 実機精度",
    sys_io_wait_checkbox:
        "PC-9801 I/O ウェイトを有効化 (OUT 5Fh 約0.6us、Cバスウェイト、DMA バスホールド)",
    sys_io_wait_hint: "タイミング依存ソフトの検証用に実行中でも切替できます。",
    sys_pit_8mhz_checkbox:
        "8MHz 系 PIT ベースクロックを使用 (1.9968 MHz、ポート 0x42 bit5=1、再起動が必要)",
    sys_ui_heading: "入力 / 表示 UI",
    sys_language_label: "表示言語:",
    sys_language_hint: "再起動なしで即時反映されます。",
    sys_mouse_sens_label: "バスマウス感度:",
    sys_mouse_mode_label: "マウス入力モード:",
    sys_mouse_mode_auto: "自動 (RDP/VM 異常値ガード)",
    sys_mouse_mode_raw: "Raw Input (標準相対入力)",
    sys_mouse_mode_pointer_delta: "ポインタ差分 (RDP/VM 互換)",
    sys_mouse_mode_hint:
        "リモートデスクトップや Tart 等の仮想マシンでカーソルが端に張り付く場合は「ポインタ差分」を選択してください。",
    mouse_mode_auto_fallback_tag: "自動 (差分へ切替済)",

    // --- Settings: ROM & Disks Tab ---
    rd_fdd_heading: "フロッピーディスクイメージ (FDD)",
    rd_create_blank_btn: "空ディスクイメージを作成 (*.img)...",
    rd_fdd_formats:
        "対応形式: FDI, D88/D98, NFD (R0/R1), FDD (VFD), FIX, FIM, DCU/DCP, DIP, \
         HDM, FLP, BIN, IMG, TFD, DSK, 2HD (raw), HD5, HDB。",
    rd_fdd_live_hint: "ここで行った FDD イメージ変更およびライトプロテクト変更は即時反映されます。",
    rd_fdd1_dialog_title: "FDD1 (A:) イメージを選択",
    rd_fdd2_dialog_title: "FDD2 (B:) イメージを選択",
    rd_fdd_wp_checkbox: "ライトプロテクト (書込禁止)",
    rd_fdd_wp_hover:
        "ゲスト OS / ソフトからの書き込みを禁止します。\
         ホスト側の読取専用属性および D88 ヘッダの保護フラグも尊重されます。",
    rd_hdd_heading: "ハードディスクイメージ (SASI <=40MB / IDE >40MB..=2GB)",
    rd_hdd_formats:
        "対応形式: HDI, NHD, THD, VHD/HDD, IMG (SASI 256B/セクタ、または IDE 256B/512B/セクタ 最大 2GB)。",
    rd_hdd_restart_warn:
        "HDD イメージの変更を反映するには再起動が必要です（「適用して再起動」を使用）。",
    rd_hdd1_dialog_title: "HDD1 (#0) イメージを選択",
    rd_hdd2_dialog_title: "HDD2 (#1) イメージを選択",
    rd_rom_heading: "PC-9801 ROM イメージ",
    rd_rom_restart_warn:
        "ROM パスの変更を反映するには再起動が必要です（「適用して再起動」を使用）。",
    rd_bios_label: "BIOS ROM (96KB、必須)",
    rd_bios_dialog: "PC-98 BIOS ROM (96KB) を選択",
    rd_itf_label: "ITF ROM (32KB、必須)",
    rd_itf_dialog: "PC-98 ITF ROM (32KB) を選択",
    rd_font_label: "フォント ROM (任意)",
    rd_font_dialog: "PC-98 フォント ROM を選択",
    rd_sound_rom_label: "サウンド ROM (16KB、任意)",
    rd_sound_rom_dialog: "PC-9801-86 サウンド ROM (16KB) を選択",
    rd_sasi_rom_label: "SASI BIOS ROM (4KB、任意 — 未指定時は内蔵スタブを使用)",
    rd_sasi_rom_dialog: "PC-98 SASI 拡張 BIOS ROM (4KB) を選択",

    // --- Settings: Sound Tab ---
    snd_vol_heading: "音量バランス",
    snd_vol_reset: "リセット (100%)",
    snd_vol_live_hint: "音量スライダーは「適用」で即時反映されます。",
    snd_vol_master: "マスター:",
    snd_vol_opna: "FM / SSG / リズム (OPNA):",
    snd_vol_pcm86: "86PCM (FIFO PCM):",
    snd_vol_midi: "MIDI (SF2 シンセ):",
    snd_vol_beep: "PC-98 BEEP:",
    snd_86_heading: "PC-9801-86 サウンドボード (YM2608 OPNA + 86PCM)",
    snd_86_restart_warn:
        "86 音源の有効/無効・IRQ・ADPCM 変更を反映するには再起動が必要です（「適用して再起動」）。",
    snd_86_enable: "PC-9801-86 サウンドボードを有効化",
    snd_86_irq: "86 音源 IRQ:",
    snd_86_adpcm: "OPNA ADPCM を有効化 (256KB RAM)",
    snd_mpu_heading: "Roland MPU-PC98II MIDI & SoundFont 2 (GM / GS / XG)",
    snd_mpu_restart_warn:
        "MPU-PC98II の有効/無効・ポート・IRQ 変更には再起動が必要です（「適用して再起動」）。\
         SoundFont (.sf2) の変更は再起動なしで即時反映されます。",
    snd_mpu_enable: "MPU-PC98II MIDI ボードを有効化 (Cバス スロット 3)",
    snd_mpu_port: "ベース I/O ポート:",
    snd_mpu_irq: "MPU IRQ:",
    snd_sf2_label: "SoundFont 2 (.sf2):",
    snd_sf2_dialog: "SoundFont 2 (.sf2) ファイルを選択",
    snd_sf2_missing_hint:
        "SoundFont (.sf2) 未選択: MPU-PC98II の I/O は応答しますが、MIDI 音声は無音になります。",

    // --- Settings: Keyboard Tab ---
    kbd_heading: "PC-9801 キーボードマッピング (キー割当変更)",
    kbd_live_hint: "キーマップの変更は「適用」で即時反映されます。",
    kbd_soft_phys_checkbox:
        "ソフトウェアキーボード: 起動時から物理キーボード入力併用モードを有効化",
    kbd_soft_phys_hover:
        "ソフトウェアキーボード表示・フォーカス中でも物理キーボード入力をエミュレータへ転送します。\n\
         修飾キー Lock モードおよび Hold Mode とは排他動作になります。",
    kbd_file_label: "キーマップファイル:",
    kbd_builtin_default: "(内蔵デフォルト)",
    kbd_load_btn: "キーマップ読込...",
    kbd_load_dialog: "キーマップ TOML を読み込む",
    kbd_save_btn: "キーマップ保存...",
    kbd_save_dialog: "キーマップ TOML を保存",
    kbd_detach_btn: "ファイル参照解除",
    kbd_detach_hover:
        "外部キーマップファイルの参照を解除します（現在の編集内容は config.toml 内に保持されます）。",
    kbd_detached_msg: "キーマップファイルの参照を解除しました (config.toml 内に保持)",
    kbd_reset_all_btn: "すべて初期化",
    kbd_restored_default_msg: "内蔵デフォルトのキーマップを復元しました",
    kbd_cat_all: "すべて",
    kbd_search_label: "検索:",
    kbd_search_hint: "例: HELP, XFER, Shift, F1",
    kbd_swap_on_conflict: "重複時に割当を入れ替える",
    kbd_swap_on_conflict_hover:
        "オンにすると、別の PC-98 キーに割当済みのホストキーを指定した際、2 つの割当を自動で入れ替えます。",
    kbd_col_pc98_key: "PC-98 キー",
    kbd_col_scan: "スキャン",
    kbd_col_host_keys: "ホストキー",
    kbd_col_actions: "操作",
    kbd_unassigned: "(未割当)",
    kbd_press_any_key: "割り当てるキーを押してください...",
    kbd_btn_assign: "割当",

    // --- Settings: Switches Tab ---
    sw_dip_heading: "ディップスイッチ (SW1 / SW2 / SW3)",
    sw_reset_vx21: "VX21 既定値に戻す",
    sw_dip_boot_note:
        "注意: 多くのディップスイッチは起動時に BIOS が読み込みます。適用後、必要に応じてリセットしてください。",
    sw_hex_value: "16進値:",
    sw_binary_prefix: "2進:",
    sw_mem_heading: "メモリスイッチ (SW1〜SW8、バッテリバックアップ SRAM)",
    sw_mem_note:
        "config.toml に保存されます。起動時に End (PC-98 HELP) キーを押したまま起動して \
         BIOS のシステムセットアップ画面から変更することもでき、変更内容は自動同期されます。",
    sw_msw1_line200: "MSW1 bit1: 200 ライン CRT",
    sw_msw1_smooth: "MSW1 bit3: テキストスムーススクロール",
    sw_msw3_ndp_v30: "MSW3 bit3: 数値演算プロセッサ (V30)",
    sw_msw3_ndp_v30_hover:
        "V30 用 NDP (8087) 搭載フラグ。ゲームの音声がおかしい場合は OFF のままにしてください。",
    sw_msw3_ndp_286: "MSW3 bit4: 数値演算プロセッサ (286/386+)",
    sw_msw3_ndp_286_hover:
        "286/386+ 用 NDP (80287/387) 搭載フラグ。ゲームの音声がおかしい場合は OFF のままにしてください。",
    sw_msw4_sound_rom: "MSW4 bit3: サウンド ROM (0xCC000)",
    sw_msw4_sound_rom_hover:
        "N88-BASIC(86) 向けに 0xCC000 のサウンドボード拡張 ROM を有効化します。PC-9801-86 を無効にする場合は OFF にしてください。",
    dipsw1_bits: [
        "bit0: 水平走査周波数 (0=24kHz 高解像 / 1=15kHz)",
        "bit1: BASIC / GDC モード (SW1-2)",
        "bit2: システム / プリンタ ID bit4 (SW1-3)",
        "bit3: FDD 1MB/2HD モード (SW1-4)",
        "bit4: バスマウス I/F (SW1-5)",
        "bit5: バスマウス / ディスプレイ (SW1-6)",
        "bit6: ディスプレイ / 24kHz フラグ (SW1-7)",
        "bit7: GDC / プリンタ ID bit3 (SW1-8)",
    ],
    dipsw2_bits: [
        "bit0: 動作モード (1=通常 / 0=端末)",
        "bit1: テキスト桁数 (1=80桁 / 0=40桁)",
        "bit2: テキスト行数 (0=25行 / 1=20行)",
        "bit3: メモリスイッチ初期化 (0=保持 / 1=初期化)",
        "bit4: 拡張 BIOS / システムモード (SW2-5)",
        "bit5: 固定ディスク (SASI) 起動許可 (SW2-6)",
        "bit6: FDD モード (1=2HD 固定 / 0=自動)",
        "bit7: GDC クロック (1=2.5MHz / 0=5.0MHz)",
    ],
    dipsw3_bits: [
        "bit0: FDD 640KB / 1MB 切替 (SW3-1)",
        "bit1: FDD モータ制御 (SW3-2)",
        "bit2: DMA ウェイト (SW3-3)",
        "bit3: RS-232C モード (SW3-4)",
        "bit4: システムバスモード (SW3-5)",
        "bit5: 内蔵 HDD / マウス Port C (SW3-6)",
        "bit6: 拡張 ROM / BIOS (SW3-7)",
        "bit7: CPU モード (0=80286 / 1=V30)",
    ],
    memsw_descs: [
        "画面表示・テキストスクロール・CRT 走査",
        "RS-232C 通信速度・パリティ・ストップビット",
        "RAM 容量・NDP/FPU (bit3:V30, bit4:286+)",
        "拡張 ROM・N88-BASIC (bit3: サウンド ROM 0xCC000)",
        "起動デバイス・ドライブ優先順位",
        "モデム・ハードコピー・モニタモード",
        "RAM ドライブ・拡張・予約領域",
        "システム互換性・チェックサム",
    ],

    // --- Disk Creator Dialog ---
    dc_window_title: "空ディスクイメージを作成 (*.img)",
    dc_intro: "PC-9801 用のベタセクタイメージ (*.img) を新規作成します。",
    dc_tab_fdd: "フロッピー (FDD)",
    dc_tab_sasi: "ハードディスク (SASI <=40MB)",
    dc_tab_ide: "IDE HDD (>40MB)",
    dc_fdd_preset_label: "フロッピー容量プリセット:",
    dc_sasi_preset_label: "SASI HDD 容量プリセット (256B/セクタ):",
    dc_sasi_over40_note:
        "注意: 40MB を超える容量 (512B/セクタ) は「IDE HDD (>40MB)」タブを選択してください。",
    dc_ide_preset_label: "IDE HDD 容量プリセット (512B/セクタ, >40MB):",
    dc_ide_zero_tip:
        "ヒント: 大容量イメージは「0x00 (ゼロ埋め)」を選ぶと瞬時に初期化されます。",
    dc_after_creation: "作成後の動作:",
    dc_do_not_mount: "セットしない",
    dc_mount_fdd1: "FDD1 (A:) にセット",
    dc_mount_fdd2: "FDD2 (B:) にセット",
    dc_do_not_assign: "割り当てない",
    dc_assign_hdd1: "HDD1 (#0) に割当",
    dc_assign_hdd2: "HDD2 (#1) に割当",
    dc_hdd_restart_warn:
        "HDD 割当は設定に反映されます。新しい HDD を認識/起動するにはエミュレータを再起動してください。",
    dc_initial_fill_label: "初期埋めバイト:",
    dc_btn_create_save: "作成して名前を付けて保存...",

    // --- Software Keyboard ---
    sk_viewport_title: "QuteBee-Debug — PC-9801 ソフトウェアキーボード",
    sk_embedded_title: "PC-9801 ソフトウェアキーボード",
    sk_physical_input: "物理キー併用",
    sk_physical_input_hover:
        "ソフトウェアキーボードにフォーカス中も物理キーボード入力を受け付けます。\n\
         修飾キー「Lock」・ホールド固定・右クリック固定とは排他です\n\
         （オンにするとキー張り付き防止のため固定中キーをすべて解放します）。",
    sk_modifiers_label: "修飾キー:",
    sk_mode_oneshot: "ワンショット",
    sk_mode_oneshot_hover:
        "SHIFT/CTRL/GRPH クリックで 1 回限り押下状態にします（次のキー解放時に自動解除）。",
    sk_mode_lock: "Lock",
    sk_mode_lock_hover:
        "SHIFT/CTRL/GRPH クリックで押下固定をトグルします。\n\
         「物理キー併用」とは排他です（選択すると物理キー併用は自動でオフになります）。",
    sk_hold_mode: "ホールド固定",
    sk_hold_mode_hover:
        "任意のキーをクリックで押下固定トグルします（例: HELP + リセット）。\n\
         「物理キー併用」とは排他です（オンにすると物理キー併用は自動でオフになります）。",
    sk_release_all: "全キー解放",
};

/// Applies language-appropriate CJK font configuration to `ctx` (cached after first load).
/// Returns `true` if a usable CJK font is available.
pub fn apply_ui_fonts(ctx: &egui::Context, lang: UiLanguage) -> bool {
    let Some(cjk_font) = load_cjk_font_once() else {
        return false;
    };
    ctx.set_fonts(build_font_definitions(lang, cjk_font));
    true
}

pub const fn texts(lang: UiLanguage) -> &'static Texts {
    match lang {
        UiLanguage::Eng => &TEXTS_ENG,
        UiLanguage::Jpn => &TEXTS_JPN,
    }
}

// --- Dynamic formatting helpers ---

pub fn fmt_cpu_clock_menu(lang: UiLanguage, clock_mhz: f64) -> String {
    match lang {
        UiLanguage::Eng => format!("CPU Clock ({clock_mhz:.1} MHz)"),
        UiLanguage::Jpn => format!("CPU クロック ({clock_mhz:.1} MHz)"),
    }
}

pub fn fmt_fdd_open_title(lang: UiLanguage, drive: usize) -> String {
    let letter = if drive == 0 { 'A' } else { 'B' };
    let num = drive + 1;
    match lang {
        UiLanguage::Eng => format!("Open FDD{num} ({letter}:) Image"),
        UiLanguage::Jpn => format!("FDD{num} ({letter}:) イメージを開く"),
    }
}

pub fn fmt_missing_config_hint(lang: UiLanguage, config_path: &Path) -> String {
    match lang {
        UiLanguage::Eng => format!(
            "No existing config.toml found. Select your PC-98 ROM files and click Start \
             (will save to {}).",
            config_path.display()
        ),
        UiLanguage::Jpn => format!(
            "既存の config.toml が見つかりません。PC-98 ROM ファイルを選択して「エミュレータを起動」をクリックしてください \
             (保存先: {})。",
            config_path.display()
        ),
    }
}

pub fn fmt_launcher_config_path(lang: UiLanguage, config_path: &Path) -> String {
    match lang {
        UiLanguage::Eng => format!("Config: {}", config_path.display()),
        UiLanguage::Jpn => format!("設定ファイル: {}", config_path.display()),
    }
}

pub fn fmt_exit_target_file(lang: UiLanguage, config_path: &Path) -> String {
    match lang {
        UiLanguage::Eng => format!("Target file: {}", config_path.display()),
        UiLanguage::Jpn => format!("保存先ファイル: {}", config_path.display()),
    }
}

pub fn fmt_save_failed(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Save failed: {err}"),
        UiLanguage::Jpn => format!("保存に失敗しました: {err}"),
    }
}

pub fn fmt_failed_save_config(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Failed to save config: {err}"),
        UiLanguage::Jpn => format!("設定ファイルの保存に失敗しました: {err}"),
    }
}

pub fn fmt_failed_read_path(lang: UiLanguage, path: &Path, err: &std::io::Error) -> String {
    match lang {
        UiLanguage::Eng => format!("Failed to read {}: {err}", path.display()),
        UiLanguage::Jpn => format!("{} の読み込みに失敗しました: {err}", path.display()),
    }
}

pub fn fmt_autostart_failed(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Autostart failed: {err}"),
        UiLanguage::Jpn => format!("自動起動に失敗しました: {err}"),
    }
}

pub fn fmt_midi_sf2_error(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("MIDI SoundFont error: {err}"),
        UiLanguage::Jpn => format!("MIDI SoundFont エラー: {err}"),
    }
}

pub fn fmt_sf2_thread_error(lang: UiLanguage, err: &std::io::Error) -> String {
    match lang {
        UiLanguage::Eng => format!("Failed to spawn SoundFont loader thread: {err}"),
        UiLanguage::Jpn => format!("SoundFont 読込スレッドの起動に失敗しました: {err}"),
    }
}

pub fn fmt_not_found(lang: UiLanguage, path: &Path) -> String {
    match lang {
        UiLanguage::Eng => format!("Not found: {}", path.display()),
        UiLanguage::Jpn => format!("見つかりません: {}", path.display()),
    }
}

pub fn fmt_effective_ext_ram(lang: UiLanguage, effective_kb: u32) -> String {
    match lang {
        UiLanguage::Eng => format!(
            "Effective extended RAM: {} ({} KB, BIOS 0000:0401h = 0x{:02X} × 128KB).",
            format_ext_mem_label(effective_kb),
            effective_kb,
            effective_kb / 128
        ),
        UiLanguage::Jpn => format!(
            "有効な拡張 RAM: {} ({} KB、BIOS 0000:0401h = 0x{:02X} × 128KB)。",
            format_ext_mem_label(effective_kb),
            effective_kb,
            effective_kb / 128
        ),
    }
}

pub fn fmt_machine_arch(lang: UiLanguage, cpu: CpuModel, effective_kb: u32) -> String {
    match lang {
        UiLanguage::Eng => {
            let cpu_desc = match cpu {
                CpuModel::V30 => "NEC V30 (uPD70116), 640KB conventional RAM".to_string(),
                CpuModel::I286 if effective_kb > 0 => format!(
                    "Intel 80286 (6-byte PIQ + Protected Mode), 640KB + {} extended RAM",
                    format_ext_mem_label(effective_kb)
                ),
                CpuModel::I286 => {
                    "Intel 80286 (6-byte PIQ + Protected Mode), 640KB conventional RAM".to_string()
                }
            };
            format!("Machine architecture: NEC PC-9801VX21 ({cpu_desc}).")
        }
        UiLanguage::Jpn => {
            let cpu_desc = match cpu {
                CpuModel::V30 => "NEC V30 (uPD70116)、通常 RAM 640KB".to_string(),
                CpuModel::I286 if effective_kb > 0 => format!(
                    "Intel 80286 (6バイト PIQ + プロテクトモード)、通常 640KB + 拡張 RAM {}",
                    format_ext_mem_label(effective_kb)
                ),
                CpuModel::I286 => {
                    "Intel 80286 (6バイト PIQ + プロテクトモード)、通常 RAM 640KB".to_string()
                }
            };
            format!("マシン構成: NEC PC-9801VX21 ({cpu_desc})。")
        }
    }
}

pub fn fmt_hdd_ok(lang: UiLanguage, geom: &HddGeometry) -> String {
    match lang {
        UiLanguage::Eng => format!(
            "{} OK: {} {} ({}C x {}H x {}S x {}B)",
            geom.interface.label(),
            geom.format.label(),
            geom.capacity_label(),
            geom.cylinders,
            geom.surfaces,
            geom.sectors,
            geom.sector_size
        ),
        UiLanguage::Jpn => format!(
            "{} 認識 OK: {} {} ({}C × {}H × {}S × {}B)",
            geom.interface.label(),
            geom.format.label(),
            geom.capacity_label(),
            geom.cylinders,
            geom.surfaces,
            geom.sectors,
            geom.sector_size
        ),
    }
}

pub fn fmt_hdd_incompatible(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("HDD incompatible: {err}"),
        UiLanguage::Jpn => format!("非対応の HDD イメージ: {err}"),
    }
}

pub fn fmt_default_suffix(lang: UiLanguage) -> &'static str {
    match lang {
        UiLanguage::Eng => " (Default)",
        UiLanguage::Jpn => " (既定)",
    }
}

pub fn fmt_sound86_irq_label(lang: UiLanguage, irq: u8) -> String {
    if irq == 12 {
        format!("IRQ {irq}{}", fmt_default_suffix(lang))
    } else {
        format!("IRQ {irq}")
    }
}

pub fn fmt_mpu_port_label(lang: UiLanguage, port: u16) -> String {
    if port == PC98_MPU98II_DEFAULT_PORT {
        format!(
            "0x{port:04X} / 0x{:04X}{}",
            port.wrapping_add(2),
            fmt_default_suffix(lang)
        )
    } else {
        format!("0x{port:04X} / 0x{:04X}", port.wrapping_add(2))
    }
}

pub fn fmt_mpu_irq_label(lang: UiLanguage, irq: u8) -> String {
    if irq == PC98_MPU98II_DEFAULT_IRQ {
        format!("IRQ {irq}{}", fmt_default_suffix(lang))
    } else {
        format!("IRQ {irq}")
    }
}

pub fn fmt_sf2_ok(lang: UiLanguage, meta: &Sf2Metadata) -> String {
    match lang {
        UiLanguage::Eng => {
            let sm24_note = if meta.has_sm24 {
                " [24-bit -> 16-bit stream]"
            } else {
                ""
            };
            format!(
                "SF2 v{}.{} OK: \"{}\" ({}, {} presets, {} banks){}",
                meta.version_major,
                meta.version_minor,
                meta.name,
                meta.size_label(),
                meta.preset_count,
                meta.bank_count,
                sm24_note
            )
        }
        UiLanguage::Jpn => {
            let sm24_note = if meta.has_sm24 {
                " [24-bit -> 16-bit 変換]"
            } else {
                ""
            };
            format!(
                "SF2 v{}.{} OK: \"{}\" ({}、{} プリセット、{} バンク){}",
                meta.version_major,
                meta.version_minor,
                meta.name,
                meta.size_label(),
                meta.preset_count,
                meta.bank_count,
                sm24_note
            )
        }
    }
}

pub fn fmt_sf2_invalid(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("SF2 invalid: {err}"),
        UiLanguage::Jpn => format!("無効な SF2 ファイル: {err}"),
    }
}

pub fn fmt_key_category(lang: UiLanguage, cat: Pc98KeyCategory) -> &'static str {
    match lang {
        UiLanguage::Eng => cat.label(),
        UiLanguage::Jpn => match cat {
            Pc98KeyCategory::Main => "メイン",
            Pc98KeyCategory::Function => "ファンクション",
            Pc98KeyCategory::EditCursor => "編集・カーソル",
            Pc98KeyCategory::Tenkey => "テンキー",
            Pc98KeyCategory::Modifier => "修飾キー",
        },
    }
}

pub fn fmt_keymap_loaded(lang: UiLanguage, rel: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Loaded keymap: {rel}"),
        UiLanguage::Jpn => format!("キーマップを読み込みました: {rel}"),
    }
}

pub fn fmt_keymap_load_failed(lang: UiLanguage, err: &anyhow::Error) -> String {
    match lang {
        UiLanguage::Eng => format!("Load failed: {err:#}"),
        UiLanguage::Jpn => format!("読み込みに失敗しました: {err:#}"),
    }
}

pub fn fmt_keymap_saved(lang: UiLanguage, rel: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Saved keymap: {rel}"),
        UiLanguage::Jpn => format!("キーマップを保存しました: {rel}"),
    }
}

pub fn fmt_keymap_save_failed(lang: UiLanguage, err: &anyhow::Error) -> String {
    match lang {
        UiLanguage::Eng => format!("Save failed: {err:#}"),
        UiLanguage::Jpn => format!("保存に失敗しました: {err:#}"),
    }
}

pub fn fmt_keymap_duplicates(lang: UiLanguage, details: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Duplicate host key bindings detected: {details}"),
        UiLanguage::Jpn => format!("重複するホストキー割当を検出しました: {details}"),
    }
}

pub fn fmt_keymap_cleared(lang: UiLanguage, label: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Cleared binding for '{label}'"),
        UiLanguage::Jpn => format!("'{label}' の割当をクリアしました"),
    }
}

pub fn fmt_keymap_reset(lang: UiLanguage, label: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Reset '{label}' to default"),
        UiLanguage::Jpn => format!("'{label}' をデフォルトに戻しました"),
    }
}

pub fn fmt_key_assign_outcome(lang: UiLanguage, outcome: &KeyAssignOutcome) -> String {
    match (lang, outcome) {
        (UiLanguage::Eng, KeyAssignOutcome::UnknownKey(id)) => format!("Unknown PC-98 key: {id}"),
        (UiLanguage::Jpn, KeyAssignOutcome::UnknownKey(id)) => {
            format!("不明な PC-98 キー: {id}")
        }
        (
            UiLanguage::Eng,
            KeyAssignOutcome::Swapped {
                target_label,
                host_key,
                other_label,
            },
        ) => format!("Swapped '{target_label}' ({host_key}) with '{other_label}'"),
        (
            UiLanguage::Jpn,
            KeyAssignOutcome::Swapped {
                target_label,
                host_key,
                other_label,
            },
        ) => format!("'{target_label}' ({host_key}) と '{other_label}' の割当を入れ替えました"),
        (
            UiLanguage::Eng,
            KeyAssignOutcome::Assigned {
                target_label,
                host_key,
                removed_from,
            },
        ) => {
            if removed_from.is_empty() {
                format!("Assigned '{target_label}' -> {host_key}")
            } else {
                format!(
                    "Assigned '{target_label}' -> {host_key} (removed from: {})",
                    removed_from.join(", ")
                )
            }
        }
        (
            UiLanguage::Jpn,
            KeyAssignOutcome::Assigned {
                target_label,
                host_key,
                removed_from,
            },
        ) => {
            if removed_from.is_empty() {
                format!("'{target_label}' に {host_key} を割り当てました")
            } else {
                format!(
                    "'{target_label}' に {host_key} を割り当てました ({} から解除)",
                    removed_from.join(", ")
                )
            }
        }
    }
}

pub fn fmt_disk_kind_label(lang: UiLanguage, kind: DiskImageKind) -> &'static str {
    match lang {
        UiLanguage::Eng => kind.label(),
        UiLanguage::Jpn => match kind {
            DiskImageKind::Floppy2Hd125 => "2HD 1.25MB (PC-98 標準)",
            DiskImageKind::Floppy2Dd640 => "2DD 640KB",
            DiskImageKind::Floppy2Hd144 => "2HD 1.44MB",
            DiskImageKind::SasiHdd5Mb => "SASI 5MB",
            DiskImageKind::SasiHdd10Mb => "SASI 10MB",
            DiskImageKind::SasiHdd15Mb => "SASI 15MB",
            DiskImageKind::SasiHdd20Mb => "SASI 20MB",
            DiskImageKind::SasiHdd30Mb => "SASI 30MB",
            DiskImageKind::SasiHdd40Mb => "SASI 40MB (SASI 最大)",
            DiskImageKind::IdeHdd64Mb => "IDE 64MB",
            DiskImageKind::IdeHdd128Mb => "IDE 128MB",
            DiskImageKind::IdeHdd256Mb => "IDE 256MB",
            DiskImageKind::IdeHdd512Mb => "IDE 512MB",
            DiskImageKind::IdeHdd1Gb => "IDE 1GB",
        },
    }
}

pub fn fmt_disk_fill_label(lang: UiLanguage, fill: DiskInitFill) -> &'static str {
    match lang {
        UiLanguage::Eng => fill.label(),
        UiLanguage::Jpn => match fill {
            DiskInitFill::Zero => "0x00 (ゼロ埋め)",
            DiskInitFill::FormatE5 => "0xE5 (未フォーマット / DOS 標準)",
        },
    }
}

pub fn fmt_disk_geometry(lang: UiLanguage, kind: DiskImageKind) -> String {
    match lang {
        UiLanguage::Eng => format!("Geometry: {}", kind.geometry_desc()),
        UiLanguage::Jpn => format!("ジオメトリ: {}", kind.geometry_desc()),
    }
}

pub fn fmt_disk_created(lang: UiLanguage, path: &Path) -> String {
    match lang {
        UiLanguage::Eng => format!("Created: {}", path.display()),
        UiLanguage::Jpn => format!("作成しました: {}", path.display()),
    }
}

pub fn fmt_disk_create_failed(lang: UiLanguage, err: &anyhow::Error) -> String {
    match lang {
        UiLanguage::Eng => format!("Create failed: {err:#}"),
        UiLanguage::Jpn => format!("作成に失敗しました: {err:#}"),
    }
}

pub fn fmt_disk_save_dialog_title(lang: UiLanguage, kind: DiskImageKind) -> String {
    let label = fmt_disk_kind_label(lang, kind);
    match lang {
        UiLanguage::Eng => format!("Create {label} Image (*.img)"),
        UiLanguage::Jpn => format!("{label} イメージを作成 (*.img)"),
    }
}

pub fn fmt_soft_kbd_held(lang: UiLanguage, summary: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Held: {summary}"),
        UiLanguage::Jpn => format!("押下中: {summary}"),
    }
}

pub fn fmt_fdd_tooltip(
    lang: UiLanguage,
    title: &str,
    info: &FddDriveStatus,
    act: DiskActivityKind,
) -> String {
    let tr = texts(lang);
    let state = match act {
        DiskActivityKind::Idle => {
            if info.inserted {
                tr.drive_state_idle
            } else {
                tr.drive_state_empty
            }
        }
        DiskActivityKind::Read => tr.drive_state_reading,
        DiskActivityKind::Write => tr.drive_state_writing,
    };
    match info
        .path
        .as_ref()
        .and_then(|p| p.file_name())
        .and_then(|n| n.to_str())
    {
        Some(name) => format!("{title}: {name} [{state}]"),
        None => format!("{title}: [{state}]"),
    }
}

pub fn fmt_hdd_tooltip(
    lang: UiLanguage,
    title: &str,
    info: &SasiDriveStatus,
    act: DiskActivityKind,
) -> String {
    let tr = texts(lang);
    let state = match act {
        DiskActivityKind::Idle => {
            if info.mounted {
                tr.drive_state_idle
            } else {
                tr.drive_state_not_mounted
            }
        }
        DiskActivityKind::Read => tr.drive_state_reading,
        DiskActivityKind::Write => tr.drive_state_writing,
    };
    match (
        info.path
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str()),
        info.geometry,
    ) {
        (Some(name), Some(geom)) => format!(
            "{title}: {name} ({} {} {}) [{state}]",
            geom.interface.label(),
            geom.format.label(),
            geom.capacity_label()
        ),
        _ => format!("{title}: [{state}]"),
    }
}

pub fn fmt_hdd_menu_detail(lang: UiLanguage, unit: usize, info: &SasiDriveStatus) -> String {
    let title = format!("HDD{} (#{unit})", unit + 1);
    match (info.path.as_ref(), info.geometry) {
        (Some(path), Some(geom)) => {
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("(unnamed)");
            let dirty_mark = if info.dirty { " *" } else { "" };
            let ro_mark = if info.write_protected { " [RO]" } else { "" };
            format!(
                "{title}: {name}{dirty_mark}{ro_mark} ({} {} {})",
                geom.interface.label(),
                geom.format.label(),
                geom.capacity_label()
            )
        }
        _ => format!("{title}: {}", texts(lang).menu_hdd_not_mounted),
    }
}

pub fn fmt_diag_exported(lang: UiLanguage, path: &Path) -> String {
    match lang {
        UiLanguage::Eng => format!("Diagnostic report saved: {}", path.display()),
        UiLanguage::Jpn => format!("診断レポートを保存しました: {}", path.display()),
    }
}

pub fn fmt_diag_export_failed(lang: UiLanguage, err: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Failed to export diagnostic report: {err}"),
        UiLanguage::Jpn => format!("診断レポートの出力に失敗しました: {err}"),
    }
}

pub fn fmt_diag_cancelled(lang: UiLanguage) -> String {
    match lang {
        UiLanguage::Eng => {
            "Diagnostic capture was cancelled (emulator reset or stopped).".to_string()
        }
        UiLanguage::Jpn => "診断レポートの収集が中断されました (リセットまたは停止)。".to_string(),
    }
}

pub fn fmt_about_version(lang: UiLanguage, version: &str, profile: &str) -> String {
    match lang {
        UiLanguage::Eng => format!("Version {version} ({profile} build)"),
        UiLanguage::Jpn => format!("バージョン {version} ({profile} ビルド)"),
    }
}

pub const fn fmt_mouse_input_mode(
    lang: UiLanguage,
    mode: MouseInputMode,
    auto_fallback_active: bool,
) -> &'static str {
    let tr = texts(lang);
    match mode {
        MouseInputMode::Auto if auto_fallback_active => tr.mouse_mode_auto_fallback_tag,
        MouseInputMode::Auto => tr.sys_mouse_mode_auto,
        MouseInputMode::Raw => tr.sys_mouse_mode_raw,
        MouseInputMode::PointerDelta => tr.sys_mouse_mode_pointer_delta,
    }
}

pub const fn fmt_change_section(lang: UiLanguage, section: ConfigChangeSection) -> &'static str {
    match lang {
        UiLanguage::Eng => match section {
            ConfigChangeSection::ExtendedMemory => "Extended Memory (RAM)",
            ConfigChangeSection::CpuModel => "CPU Model (V30 / 80286)",
            ConfigChangeSection::CpuClock => "CPU Clock",
            ConfigChangeSection::IoWait => "Hardware I/O Wait States",
            ConfigChangeSection::PitClock => "PIT Base Clock (10MHz / 8MHz)",
            ConfigChangeSection::RomPaths => "ROM Paths",
            ConfigChangeSection::Fdd1Image => "FDD1 (A:) Image",
            ConfigChangeSection::Fdd1WriteProtect => "FDD1 (A:) Write Protect",
            ConfigChangeSection::Fdd2Image => "FDD2 (B:) Image",
            ConfigChangeSection::Fdd2WriteProtect => "FDD2 (B:) Write Protect",
            ConfigChangeSection::Hdd1Image => "HDD1 (#0) Image",
            ConfigChangeSection::Hdd2Image => "HDD2 (#1) Image",
            ConfigChangeSection::DipSwitches => "DIP Switches (SW1-SW3)",
            ConfigChangeSection::MemorySwitches => "Memory Switches (MSW1-MSW8)",
            ConfigChangeSection::Sound86 => "PC-9801-86 Sound Board",
            ConfigChangeSection::Mpu98ii => "MPU-PC98II MIDI Board",
            ConfigChangeSection::MidiSf2 => "MIDI SoundFont (.sf2)",
            ConfigChangeSection::AudioVolume => "Audio Volume Balance",
            ConfigChangeSection::DisplayLanguage => "Display Language",
            ConfigChangeSection::MouseSensitivity => "Mouse Sensitivity",
            ConfigChangeSection::MouseInputMode => "Mouse Input Mode",
            ConfigChangeSection::SoftKeyboardPhysicalInput => "Software Keyboard Physical Input",
            ConfigChangeSection::KeyboardMapping => "Keyboard Mapping",
        },
        UiLanguage::Jpn => match section {
            ConfigChangeSection::ExtendedMemory => "拡張メモリ (RAM)",
            ConfigChangeSection::CpuModel => "CPU モデル (V30 / 80286)",
            ConfigChangeSection::CpuClock => "CPU クロック",
            ConfigChangeSection::IoWait => "ハードウェア I/O ウェイト",
            ConfigChangeSection::PitClock => "PIT ベースクロック (10MHz / 8MHz)",
            ConfigChangeSection::RomPaths => "ROM パス",
            ConfigChangeSection::Fdd1Image => "FDD1 (A:) イメージ",
            ConfigChangeSection::Fdd1WriteProtect => "FDD1 (A:) ライトプロテクト",
            ConfigChangeSection::Fdd2Image => "FDD2 (B:) イメージ",
            ConfigChangeSection::Fdd2WriteProtect => "FDD2 (B:) ライトプロテクト",
            ConfigChangeSection::Hdd1Image => "HDD1 (#0) イメージ",
            ConfigChangeSection::Hdd2Image => "HDD2 (#1) イメージ",
            ConfigChangeSection::DipSwitches => "ディップスイッチ (SW1〜SW3)",
            ConfigChangeSection::MemorySwitches => "メモリスイッチ (MSW1〜MSW8)",
            ConfigChangeSection::Sound86 => "PC-9801-86 サウンドボード",
            ConfigChangeSection::Mpu98ii => "MPU-PC98II MIDI ボード",
            ConfigChangeSection::MidiSf2 => "MIDI SoundFont (.sf2)",
            ConfigChangeSection::AudioVolume => "音量バランス",
            ConfigChangeSection::DisplayLanguage => "表示言語",
            ConfigChangeSection::MouseSensitivity => "マウス感度",
            ConfigChangeSection::MouseInputMode => "マウス入力モード",
            ConfigChangeSection::SoftKeyboardPhysicalInput => "ソフトキーボード物理入力併用",
            ConfigChangeSection::KeyboardMapping => "キーボードマッピング",
        },
    }
}

fn load_cjk_font_once() -> Option<Arc<egui::FontData>> {
    CACHED_CJK_FONT
        .get_or_init(|| {
            for path in cjk_font_candidates() {
                if !path.is_file() {
                    continue;
                }
                let Ok(bytes) = fs::read(&path) else {
                    continue;
                };
                if !is_supported_font_blob(&bytes) {
                    log::warn!(
                        "Skipping unsupported font format for CJK font: {}",
                        path.display()
                    );
                    continue;
                }
                log::info!("Loaded CJK UI font: {}", path.display());
                return Some(Arc::new(egui::FontData::from_owned(bytes)));
            }

            log::warn!(
                "No Japanese/CJK font found; set {CJK_FONT_ENV_VAR} to a .ttf/.otf/.ttc path \
                 if Japanese characters appear as boxes."
            );
            None
        })
        .clone()
}

/// Builds `FontDefinitions` for `lang`.
///
/// - In `UiLanguage::Jpn`, places the CJK font first in `Proportional` so both ASCII/digits
///   and Japanese glyphs are rendered from the same font face with a unified baseline on every OS
///   (macOS, Windows, Linux) without font-specific magic vertical offsets.
/// - In `UiLanguage::Eng`, keeps `egui`'s default Latin font first and appends the CJK font
///   as a fallback so English typography is unchanged while Japanese labels (`カナ`, `日本語`)
///   still render cleanly.
/// - `Monospace` always keeps `egui`'s built-in monospace font first with CJK appended as fallback.
fn build_font_definitions(
    lang: UiLanguage,
    cjk_font: Arc<egui::FontData>,
) -> egui::FontDefinitions {
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(CJK_FONT_KEY.to_owned(), cjk_font);

    let prop = fonts
        .families
        .entry(egui::FontFamily::Proportional)
        .or_default();
    match lang {
        UiLanguage::Jpn => prop.insert(0, CJK_FONT_KEY.to_owned()),
        UiLanguage::Eng => prop.push(CJK_FONT_KEY.to_owned()),
    }

    fonts
        .families
        .entry(egui::FontFamily::Monospace)
        .or_default()
        .push(CJK_FONT_KEY.to_owned());

    fonts
}

fn cjk_font_candidates() -> Vec<PathBuf> {
    let mut candidates = Vec::new();

    // 1. Explicit user/packager override via environment variable.
    if let Some(env_path) = std::env::var_os(CJK_FONT_ENV_VAR) {
        if !env_path.is_empty() {
            candidates.push(PathBuf::from(env_path));
        }
    }

    // 2. Optional bundled font next to the executable or working directory.
    let bundled_names = [
        "assets/fonts/NotoSansJP-Regular.ttf",
        "assets/fonts/NotoSansJP-Regular.otf",
        "assets/fonts/MPLUS1p-Regular.ttf",
        "assets/fonts/ipagp.ttf",
    ];
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for rel in bundled_names {
                candidates.push(dir.join(rel));
            }
        }
    }
    for rel in bundled_names {
        candidates.push(PathBuf::from(rel));
    }

    // 3. OS standard Japanese / CJK system fonts.
    #[cfg(target_os = "macos")]
    {
        for path in [
            "/System/Library/Fonts/ヒラギノ角ゴシック W3.ttc",
            "/System/Library/Fonts/ヒラキ\u{3099}ノ角コ\u{3099}シック W3.ttc",
            "/System/Library/Fonts/ヒラギノ角ゴシック W4.ttc",
            "/System/Library/Fonts/ヒラキ\u{3099}ノ角コ\u{3099}シック W4.ttc",
            "/System/Library/Fonts/ヒラギノ丸ゴ ProN W4.ttc",
            "/System/Library/Fonts/ヒラキ\u{3099}ノ丸コ\u{3099} ProN W4.ttc",
            "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
            "/Library/Fonts/Arial Unicode.ttf",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
        ] {
            candidates.push(PathBuf::from(path));
        }
    }

    #[cfg(target_os = "windows")]
    {
        let windir = std::env::var_os("WINDIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let fonts_dir = windir.join("Fonts");
        for file in [
            "YuGothM.ttc",
            "YuGothR.ttc",
            "meiryo.ttc",
            "BIZ-UDGothicR.ttc",
            "msgothic.ttc",
        ] {
            candidates.push(fonts_dir.join(file));
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for path in [
            "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/google-noto-cjk/NotoSansCJK-Regular.ttc",
            "/usr/share/fonts/opentype/noto/NotoSansJP-Regular.otf",
            "/usr/share/fonts/truetype/noto/NotoSansJP-Regular.ttf",
            "/usr/share/fonts/opentype/ipafont-gothic/ipagp.ttf",
            "/usr/share/fonts/truetype/fonts-japanese-gothic.ttf",
            "/usr/share/fonts/OTF/IPAexGothic.ttf",
            "/usr/share/fonts/TTF/VL-PGothic-Regular.ttf",
            "/usr/share/fonts/truetype/takao-gothic/TakaoPGothic.ttf",
        ] {
            candidates.push(PathBuf::from(path));
        }
    }

    candidates
}

/// Validates that `bytes` starts with an SFNT (`.ttf`/`.otf`) or TrueType Collection (`.ttc`) header.
fn is_supported_font_blob(bytes: &[u8]) -> bool {
    if bytes.len() < 12 {
        return false;
    }
    matches!(
        &bytes[..4],
        b"\x00\x01\x00\x00" | b"OTTO" | b"true" | b"ttcf"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ui_language_serde_roundtrip_and_aliases() {
        #[derive(Serialize, Deserialize)]
        struct Wrapper {
            language: UiLanguage,
        }

        let eng: Wrapper = toml::from_str("language = \"eng\"").unwrap();
        assert_eq!(eng.language, UiLanguage::Eng);
        assert_eq!(eng.language.config_str(), "eng");

        let jpn: Wrapper = toml::from_str("language = \"jpn\"").unwrap();
        assert_eq!(jpn.language, UiLanguage::Jpn);
        assert_eq!(jpn.language.config_str(), "jpn");

        let alias_jpn: Wrapper = toml::from_str("language = \"Jpn\"").unwrap();
        assert_eq!(alias_jpn.language, UiLanguage::Jpn);

        let encoded = toml::to_string(&Wrapper {
            language: UiLanguage::Jpn,
        })
        .unwrap();
        assert!(encoded.contains("language = \"jpn\""));
    }

    #[test]
    fn font_blob_header_validation() {
        assert!(is_supported_font_blob(b"\x00\x01\x00\x00xxxxxxxx"));
        assert!(is_supported_font_blob(b"OTTOxxxxxxxx"));
        assert!(is_supported_font_blob(b"ttcfxxxxxxxx"));
        assert!(!is_supported_font_blob(b"NOTAFONT1234"));
        assert!(!is_supported_font_blob(b"ttcf"));
    }

    #[test]
    fn font_definitions_prioritize_cjk_in_jpn_and_keep_latin_first_in_eng() {
        let dummy = Arc::new(egui::FontData::from_static(b"ttcf00000000"));

        let jpn = build_font_definitions(UiLanguage::Jpn, Arc::clone(&dummy));
        let jpn_prop = &jpn.families[&egui::FontFamily::Proportional];
        assert_eq!(jpn_prop.first().map(String::as_str), Some(CJK_FONT_KEY));
        let jpn_mono = &jpn.families[&egui::FontFamily::Monospace];
        assert_eq!(jpn_mono.last().map(String::as_str), Some(CJK_FONT_KEY));
        assert_ne!(jpn_mono.first().map(String::as_str), Some(CJK_FONT_KEY));

        let eng = build_font_definitions(UiLanguage::Eng, dummy);
        let eng_prop = &eng.families[&egui::FontFamily::Proportional];
        assert_eq!(eng_prop.last().map(String::as_str), Some(CJK_FONT_KEY));
        assert_ne!(eng_prop.first().map(String::as_str), Some(CJK_FONT_KEY));
    }

    #[test]
    fn jpn_proportional_layout_keeps_ascii_and_japanese_aligned() {
        let ctx = egui::Context::default();
        if !apply_ui_fonts(&ctx, UiLanguage::Jpn) {
            return;
        }
        ctx.begin_pass(Default::default());
        let galley = ctx.fonts_mut(|f| {
            f.layout_no_wrap(
                "CPU クロック 20.0 MHz".to_string(),
                egui::FontId::proportional(14.0),
                egui::Color32::WHITE,
            )
        });
        let mut out = ctx.end_pass();
        out.textures_delta.clear();

        assert_eq!(galley.rows.len(), 1);
        let row = &galley.rows[0];
        let mut ascii_baseline = None;
        let mut jpn_baseline = None;
        for g in &row.glyphs {
            if g.chr == 'C' {
                ascii_baseline = Some((g.pos.y, g.font_ascent));
            } else if g.chr == 'ク' {
                jpn_baseline = Some((g.pos.y, g.font_ascent));
            }
        }
        assert!(ascii_baseline.is_some());
        assert_eq!(
            ascii_baseline, jpn_baseline,
            "ASCII and Japanese glyphs must share identical baseline in Jpn mode"
        );
    }

    #[test]
    fn static_translation_tables_have_non_empty_entries() {
        for lang in [UiLanguage::Eng, UiLanguage::Jpn] {
            let tr = texts(lang);
            assert!(!tr.menu_file.is_empty());
            assert!(!tr.sk_physical_input.is_empty());
            assert!(tr.dipsw1_bits.iter().all(|s| !s.is_empty()));
            assert!(tr.dipsw2_bits.iter().all(|s| !s.is_empty()));
            assert!(tr.dipsw3_bits.iter().all(|s| !s.is_empty()));
            assert!(tr.memsw_descs.iter().all(|s| !s.is_empty()));
            assert!(!tr.menu_help.is_empty());
            assert!(!tr.menu_export_diag_text.is_empty());
            assert!(!tr.menu_export_diag_json.is_empty());
            assert!(!tr.about_title.is_empty());
            assert!(!tr.menu_mouse_input_mode.is_empty());
            assert!(!tr.sys_mouse_mode_pointer_delta.is_empty());
        }
    }
}
