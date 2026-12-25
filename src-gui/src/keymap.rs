// SPDX-License-Identifier: GPL-2.0-or-later

use anyhow::{Context, Result};
use eframe::egui;
use qutebee_core::types::generate_temp_path_for;
#[cfg(test)]
use qutebee_core::types::generate_temp_path_in;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::path::Path;

const KEYMAP_HEADER_COMMENT: &str =
    "# QuteBee-Debug PC-9801 custom keymap. Maps PC-98 key IDs to host egui::Key names.\n\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pc98KeyCategory {
    Main,
    Function,
    EditCursor,
    Tenkey,
    Modifier,
}

impl Pc98KeyCategory {
    pub fn label(self) -> &'static str {
        match self {
            Self::Main => "Main",
            Self::Function => "Function",
            Self::EditCursor => "Edit / Cursor",
            Self::Tenkey => "Tenkey",
            Self::Modifier => "Modifiers",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAssignOutcome {
    UnknownKey(String),
    Swapped {
        target_label: &'static str,
        host_key: String,
        other_label: &'static str,
    },
    Assigned {
        target_label: &'static str,
        host_key: String,
        removed_from: Vec<&'static str>,
    },
}

#[derive(Debug, Clone, Copy)]
pub struct Pc98KeyDef {
    pub id: &'static str,
    pub scan_code: u8,
    pub label: &'static str,
    pub category: Pc98KeyCategory,
}

/// Complete NEC PC-9801VX key catalog (make scan codes `0x00..=0x74`).
/// Referenced from NEC PC-9800 Technical Data Book, NP2 (`sdlkbd.c`), and MAME (`pc98_kbd.cpp`).
pub const PC98_KEY_CATALOG: &[Pc98KeyDef] = &[
    // Main typing block
    Pc98KeyDef {
        id: "esc",
        scan_code: 0x00,
        label: "ESC",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num1",
        scan_code: 0x01,
        label: "1 (!)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num2",
        scan_code: 0x02,
        label: "2 (\")",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num3",
        scan_code: 0x03,
        label: "3 (#)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num4",
        scan_code: 0x04,
        label: "4 ($)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num5",
        scan_code: 0x05,
        label: "5 (%)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num6",
        scan_code: 0x06,
        label: "6 (&)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num7",
        scan_code: 0x07,
        label: "7 (')",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num8",
        scan_code: 0x08,
        label: "8 (()",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num9",
        scan_code: 0x09,
        label: "9 ())",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "num0",
        scan_code: 0x0A,
        label: "0",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "minus",
        scan_code: 0x0B,
        label: "- (=)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "caret",
        scan_code: 0x0C,
        label: "^ (~)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "yen",
        scan_code: 0x0D,
        label: "\\ (|)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "bs",
        scan_code: 0x0E,
        label: "BS",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "tab",
        scan_code: 0x0F,
        label: "TAB",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "q",
        scan_code: 0x10,
        label: "Q",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "w",
        scan_code: 0x11,
        label: "W",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "e",
        scan_code: 0x12,
        label: "E",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "r",
        scan_code: 0x13,
        label: "R",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "t",
        scan_code: 0x14,
        label: "T",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "y",
        scan_code: 0x15,
        label: "Y",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "u",
        scan_code: 0x16,
        label: "U",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "i",
        scan_code: 0x17,
        label: "I",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "o",
        scan_code: 0x18,
        label: "O",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "p",
        scan_code: 0x19,
        label: "P",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "at",
        scan_code: 0x1A,
        label: "@ (`)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "lbracket",
        scan_code: 0x1B,
        label: "[ ({)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "return",
        scan_code: 0x1C,
        label: "RETURN",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "a",
        scan_code: 0x1D,
        label: "A",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "s",
        scan_code: 0x1E,
        label: "S",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "d",
        scan_code: 0x1F,
        label: "D",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "f",
        scan_code: 0x20,
        label: "F",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "g",
        scan_code: 0x21,
        label: "G",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "h",
        scan_code: 0x22,
        label: "H",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "j",
        scan_code: 0x23,
        label: "J",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "k",
        scan_code: 0x24,
        label: "K",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "l",
        scan_code: 0x25,
        label: "L",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "semicolon",
        scan_code: 0x26,
        label: "; (+)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "colon",
        scan_code: 0x27,
        label: ": (*)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "rbracket",
        scan_code: 0x28,
        label: "] (})",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "z",
        scan_code: 0x29,
        label: "Z",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "x",
        scan_code: 0x2A,
        label: "X",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "c",
        scan_code: 0x2B,
        label: "C",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "v",
        scan_code: 0x2C,
        label: "V",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "b",
        scan_code: 0x2D,
        label: "B",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "n",
        scan_code: 0x2E,
        label: "N",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "m",
        scan_code: 0x2F,
        label: "M",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "comma",
        scan_code: 0x30,
        label: ", (<)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "period",
        scan_code: 0x31,
        label: ". (>)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "slash",
        scan_code: 0x32,
        label: "/ (?)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "underscore",
        scan_code: 0x33,
        label: "_ (ろ)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "space",
        scan_code: 0x34,
        label: "SPACE",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "xfer",
        scan_code: 0x35,
        label: "XFER (変換)",
        category: Pc98KeyCategory::Main,
    },
    Pc98KeyDef {
        id: "nfer",
        scan_code: 0x51,
        label: "NFER (無変換)",
        category: Pc98KeyCategory::Main,
    },
    // Function & system keys
    Pc98KeyDef {
        id: "stop",
        scan_code: 0x60,
        label: "STOP",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "copy",
        scan_code: 0x61,
        label: "COPY",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f1",
        scan_code: 0x62,
        label: "f.1",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f2",
        scan_code: 0x63,
        label: "f.2",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f3",
        scan_code: 0x64,
        label: "f.3",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f4",
        scan_code: 0x65,
        label: "f.4",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f5",
        scan_code: 0x66,
        label: "f.5",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f6",
        scan_code: 0x67,
        label: "f.6",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f7",
        scan_code: 0x68,
        label: "f.7",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f8",
        scan_code: 0x69,
        label: "f.8",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f9",
        scan_code: 0x6A,
        label: "f.9",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "f10",
        scan_code: 0x6B,
        label: "f.10",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "vf1",
        scan_code: 0x52,
        label: "vf.1",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "vf2",
        scan_code: 0x53,
        label: "vf.2",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "vf3",
        scan_code: 0x54,
        label: "vf.3",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "vf4",
        scan_code: 0x55,
        label: "vf.4",
        category: Pc98KeyCategory::Function,
    },
    Pc98KeyDef {
        id: "vf5",
        scan_code: 0x56,
        label: "vf.5",
        category: Pc98KeyCategory::Function,
    },
    // Edit & cursor keys
    Pc98KeyDef {
        id: "roll_up",
        scan_code: 0x36,
        label: "ROLL UP",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "roll_down",
        scan_code: 0x37,
        label: "ROLL DOWN",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "ins",
        scan_code: 0x38,
        label: "INS",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "del",
        scan_code: 0x39,
        label: "DEL",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "up",
        scan_code: 0x3A,
        label: "Up (↑)",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "left",
        scan_code: 0x3B,
        label: "Left (←)",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "right",
        scan_code: 0x3C,
        label: "Right (→)",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "down",
        scan_code: 0x3D,
        label: "Down (↓)",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "home_clr",
        scan_code: 0x3E,
        label: "HOME CLR",
        category: Pc98KeyCategory::EditCursor,
    },
    Pc98KeyDef {
        id: "help",
        scan_code: 0x3F,
        label: "HELP",
        category: Pc98KeyCategory::EditCursor,
    },
    // Tenkey (numeric keypad)
    Pc98KeyDef {
        id: "kp_minus",
        scan_code: 0x40,
        label: "Tenkey -",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_slash",
        scan_code: 0x41,
        label: "Tenkey /",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_7",
        scan_code: 0x42,
        label: "Tenkey 7",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_8",
        scan_code: 0x43,
        label: "Tenkey 8",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_9",
        scan_code: 0x44,
        label: "Tenkey 9",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_star",
        scan_code: 0x45,
        label: "Tenkey *",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_4",
        scan_code: 0x46,
        label: "Tenkey 4",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_5",
        scan_code: 0x47,
        label: "Tenkey 5",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_6",
        scan_code: 0x48,
        label: "Tenkey 6",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_plus",
        scan_code: 0x49,
        label: "Tenkey +",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_1",
        scan_code: 0x4A,
        label: "Tenkey 1",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_2",
        scan_code: 0x4B,
        label: "Tenkey 2",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_3",
        scan_code: 0x4C,
        label: "Tenkey 3",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_eq",
        scan_code: 0x4D,
        label: "Tenkey =",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_0",
        scan_code: 0x4E,
        label: "Tenkey 0",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_comma",
        scan_code: 0x4F,
        label: "Tenkey ,",
        category: Pc98KeyCategory::Tenkey,
    },
    Pc98KeyDef {
        id: "kp_dot",
        scan_code: 0x50,
        label: "Tenkey .",
        category: Pc98KeyCategory::Tenkey,
    },
    // Modifiers
    Pc98KeyDef {
        id: "shift",
        scan_code: 0x70,
        label: "SHIFT",
        category: Pc98KeyCategory::Modifier,
    },
    Pc98KeyDef {
        id: "caps",
        scan_code: 0x71,
        label: "CAPS",
        category: Pc98KeyCategory::Modifier,
    },
    Pc98KeyDef {
        id: "kana",
        scan_code: 0x72,
        label: "カナ (KANA)",
        category: Pc98KeyCategory::Modifier,
    },
    Pc98KeyDef {
        id: "grph",
        scan_code: 0x73,
        label: "GRPH",
        category: Pc98KeyCategory::Modifier,
    },
    Pc98KeyDef {
        id: "ctrl",
        scan_code: 0x74,
        label: "CTRL",
        category: Pc98KeyCategory::Modifier,
    },
];

/// Data-driven host `egui::Key` -> PC-98 make scan code (`0x00..=0x74`) mapping.
#[derive(Debug, Clone)]
pub struct KeyMapConfig {
    /// PC-98 key ID -> bound host key name(s).
    pub bindings: BTreeMap<String, Vec<String>>,
    /// Fast reverse lookup table rebuilt whenever `bindings` changes.
    reverse: HashMap<egui::Key, u8>,
}

impl KeyMapConfig {
    /// Builds the built-in default PC-9801VX host key mapping.
    pub fn default_pc98() -> Self {
        let mut bindings = BTreeMap::new();
        for def in PC98_KEY_CATALOG {
            bindings.insert(def.id.to_string(), Vec::new());
        }

        let mut bind = |pc98_id: &str, keys: &[egui::Key]| {
            let names = keys.iter().map(|&k| host_key_name(k).to_string()).collect();
            bindings.insert(pc98_id.to_string(), names);
        };

        bind("esc", &[egui::Key::Escape]);
        bind("num1", &[egui::Key::Num1]);
        bind("num2", &[egui::Key::Num2]);
        bind("num3", &[egui::Key::Num3]);
        bind("num4", &[egui::Key::Num4]);
        bind("num5", &[egui::Key::Num5]);
        bind("num6", &[egui::Key::Num6]);
        bind("num7", &[egui::Key::Num7]);
        bind("num8", &[egui::Key::Num8]);
        bind("num9", &[egui::Key::Num9]);
        bind("num0", &[egui::Key::Num0]);
        bind("minus", &[egui::Key::Minus]);
        bind("caret", &[egui::Key::Equals]);
        bind("yen", &[egui::Key::Backslash]);
        bind("bs", &[egui::Key::Backspace]);
        bind("tab", &[egui::Key::Tab]);
        bind("q", &[egui::Key::Q]);
        bind("w", &[egui::Key::W]);
        bind("e", &[egui::Key::E]);
        bind("r", &[egui::Key::R]);
        bind("t", &[egui::Key::T]);
        bind("y", &[egui::Key::Y]);
        bind("u", &[egui::Key::U]);
        bind("i", &[egui::Key::I]);
        bind("o", &[egui::Key::O]);
        bind("p", &[egui::Key::P]);
        bind("at", &[egui::Key::Backtick]);
        bind("lbracket", &[egui::Key::OpenBracket]);
        bind("return", &[egui::Key::Enter]);
        bind("a", &[egui::Key::A]);
        bind("s", &[egui::Key::S]);
        bind("d", &[egui::Key::D]);
        bind("f", &[egui::Key::F]);
        bind("g", &[egui::Key::G]);
        bind("h", &[egui::Key::H]);
        bind("j", &[egui::Key::J]);
        bind("k", &[egui::Key::K]);
        bind("l", &[egui::Key::L]);
        bind("semicolon", &[egui::Key::Semicolon]);
        bind("colon", &[egui::Key::Quote, egui::Key::Colon]);
        bind("rbracket", &[egui::Key::CloseBracket]);
        bind("z", &[egui::Key::Z]);
        bind("x", &[egui::Key::X]);
        bind("c", &[egui::Key::C]);
        bind("v", &[egui::Key::V]);
        bind("b", &[egui::Key::B]);
        bind("n", &[egui::Key::N]);
        bind("m", &[egui::Key::M]);
        bind("comma", &[egui::Key::Comma]);
        bind("period", &[egui::Key::Period]);
        bind("slash", &[egui::Key::Slash]);
        bind("space", &[egui::Key::Space]);
        bind("roll_up", &[egui::Key::PageDown]);
        bind("roll_down", &[egui::Key::PageUp]);
        bind("ins", &[egui::Key::Insert]);
        bind("del", &[egui::Key::Delete]);
        bind("up", &[egui::Key::ArrowUp]);
        bind("left", &[egui::Key::ArrowLeft]);
        bind("right", &[egui::Key::ArrowRight]);
        bind("down", &[egui::Key::ArrowDown]);
        bind("home_clr", &[egui::Key::Home]);
        bind("help", &[egui::Key::End]);
        bind("kp_plus", &[egui::Key::Plus]);
        bind("stop", &[egui::Key::Pause]);
        bind("copy", &[egui::Key::PrintScreen]);
        bind("f1", &[egui::Key::F1]);
        bind("f2", &[egui::Key::F2]);
        bind("f3", &[egui::Key::F3]);
        bind("f4", &[egui::Key::F4]);
        bind("f5", &[egui::Key::F5]);
        bind("f6", &[egui::Key::F6]);
        bind("f7", &[egui::Key::F7]);
        bind("f8", &[egui::Key::F8]);
        bind("f9", &[egui::Key::F9]);
        bind("f10", &[egui::Key::F10]);
        bind("shift", &[egui::Key::ShiftLeft, egui::Key::ShiftRight]);
        bind("caps", &[egui::Key::CapsLock]);
        bind("kana", &[egui::Key::ScrollLock]);
        bind("grph", &[egui::Key::AltLeft, egui::Key::AltRight]);
        bind("ctrl", &[egui::Key::ControlLeft, egui::Key::ControlRight]);

        let mut cfg = Self {
            bindings,
            reverse: HashMap::new(),
        };
        cfg.rebuild_lookup();
        cfg
    }

    /// Rebuilds the internal `egui::Key -> PC-98 scan code` table.
    pub fn rebuild_lookup(&mut self) {
        self.reverse.clear();
        for def in PC98_KEY_CATALOG {
            if let Some(names) = self.bindings.get(def.id) {
                for name in names {
                    if let Some(host_key) = parse_host_key(name) {
                        self.reverse.entry(host_key).or_insert(def.scan_code);
                    }
                }
            }
        }
    }

    /// Translates a host `egui::Key` into a PC-98 make scan code (`0x00..=0x74`).
    pub fn lookup_host_key(&self, key: egui::Key) -> Option<u8> {
        self.reverse.get(&key).copied()
    }

    /// Returns the bound host key names for `pc98_id`.
    pub fn host_keys_for(&self, pc98_id: &str) -> &[String] {
        self.bindings.get(pc98_id).map(Vec::as_slice).unwrap_or(&[])
    }

    /// Applies sparse `pc98_id -> [host_key_names]` overrides on top of `self`.
    pub fn apply_overrides(&mut self, overrides: &BTreeMap<String, Vec<String>>) {
        for (id, raw_keys) in overrides {
            if pc98_key_def(id).is_some() {
                self.bindings
                    .insert(id.clone(), normalize_host_key_list(raw_keys));
            }
        }
        self.rebuild_lookup();
    }

    /// Computes minimal sparse overrides relative to `base` (for compact `config.toml` storage).
    pub fn diff_against(&self, base: &Self) -> BTreeMap<String, Vec<String>> {
        let mut diff = BTreeMap::new();
        for def in PC98_KEY_CATALOG {
            let cur = self.host_keys_for(def.id);
            let orig = base.host_keys_for(def.id);
            if cur != orig {
                diff.insert(def.id.to_string(), cur.to_vec());
            }
        }
        diff
    }

    /// Assigns `host_key` to `target_id`, returning a structured outcome for localized status display.
    /// - When `swap_on_conflict` is `true` and another PC-98 key already owns `host_key`,
    ///   swaps `target_id`'s previous binding(s) into that conflicting key.
    /// - When `swap_on_conflict` is `false`, removes `host_key` from any other PC-98 key.
    pub fn assign_primary_outcome(
        &mut self,
        target_id: &str,
        host_key: egui::Key,
        swap_on_conflict: bool,
    ) -> KeyAssignOutcome {
        let Some(target_def) = pc98_key_def(target_id) else {
            return KeyAssignOutcome::UnknownKey(target_id.to_string());
        };
        let new_name = host_key_name(host_key).to_string();
        let prev_target_keys = self.host_keys_for(target_id).to_vec();

        // Find all other PC-98 keys currently referencing `host_key`.
        let conflicting_ids: Vec<String> = PC98_KEY_CATALOG
            .iter()
            .filter(|d| d.id != target_id)
            .filter(|d| {
                self.host_keys_for(d.id)
                    .iter()
                    .any(|k| parse_host_key(k) == Some(host_key))
            })
            .map(|d| d.id.to_string())
            .collect();

        let outcome = if swap_on_conflict && conflicting_ids.len() == 1 {
            let other_id = &conflicting_ids[0];
            let other_label = pc98_key_def(other_id).map(|d| d.label).unwrap_or("Unknown");
            let mut other_keys = self.host_keys_for(other_id).to_vec();
            other_keys.retain(|k| parse_host_key(k) != Some(host_key));
            for pk in &prev_target_keys {
                if !other_keys.contains(pk) && pk != &new_name {
                    other_keys.push(pk.clone());
                }
            }
            self.bindings.insert(other_id.clone(), other_keys);
            self.bindings
                .insert(target_id.to_string(), vec![new_name.clone()]);
            KeyAssignOutcome::Swapped {
                target_label: target_def.label,
                host_key: new_name,
                other_label,
            }
        } else {
            let mut unbound_labels = Vec::new();
            for other_id in &conflicting_ids {
                if let Some(entry) = self.bindings.get_mut(other_id) {
                    entry.retain(|k| parse_host_key(k) != Some(host_key));
                }
                if let Some(def) = pc98_key_def(other_id) {
                    unbound_labels.push(def.label);
                }
            }
            self.bindings
                .insert(target_id.to_string(), vec![new_name.clone()]);
            KeyAssignOutcome::Assigned {
                target_label: target_def.label,
                host_key: new_name,
                removed_from: unbound_labels,
            }
        };

        self.rebuild_lookup();
        outcome
    }

    /// Assigns `host_key` to `target_id` and returns an English status message.
    #[cfg(test)]
    pub fn assign_primary(
        &mut self,
        target_id: &str,
        host_key: egui::Key,
        swap_on_conflict: bool,
    ) -> String {
        let outcome = self.assign_primary_outcome(target_id, host_key, swap_on_conflict);
        crate::i18n::fmt_key_assign_outcome(crate::i18n::UiLanguage::Eng, &outcome)
    }

    pub fn clear_binding(&mut self, pc98_id: &str) {
        if pc98_key_def(pc98_id).is_some() {
            self.bindings.insert(pc98_id.to_string(), Vec::new());
            self.rebuild_lookup();
        }
    }

    pub fn reset_key(&mut self, pc98_id: &str) {
        let def_map = Self::default_pc98();
        if let Some(orig) = def_map.bindings.get(pc98_id) {
            self.bindings.insert(pc98_id.to_string(), orig.clone());
            self.rebuild_lookup();
        }
    }

    /// Detects duplicate host key bindings across different PC-98 keys.
    /// Returns `(host_key_name, vec_of_pc98_labels)` for any host key bound to 2+ PC-98 keys.
    pub fn find_conflicts(&self) -> Vec<(String, Vec<&'static str>)> {
        let mut by_host: BTreeMap<String, Vec<&'static str>> = BTreeMap::new();
        for def in PC98_KEY_CATALOG {
            for raw in self.host_keys_for(def.id) {
                if let Some(k) = parse_host_key(raw) {
                    by_host
                        .entry(host_key_name(k).to_string())
                        .or_default()
                        .push(def.label);
                }
            }
        }
        by_host
            .into_iter()
            .filter(|(_, owners)| owners.len() > 1)
            .collect()
    }

    /// Exports the full keymap atomically to a standalone `.toml` file.
    pub fn save_to_file(&self, path: &Path) -> Result<()> {
        let mut file_bindings = BTreeMap::new();
        for def in PC98_KEY_CATALOG {
            let keys = normalize_host_key_list(self.host_keys_for(def.id));
            if !keys.is_empty() {
                file_bindings.insert(def.id.to_string(), keys);
            }
        }
        let body = toml::to_string_pretty(&KeyMapFile {
            bindings: file_bindings,
        })
        .context("Failed to serialize keymap to TOML")?;
        let content = format!("{KEYMAP_HEADER_COMMENT}{body}");

        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create directory: {}", parent.display()))?;
        let tmp = generate_temp_path_for(path, "keymap");
        fs::write(&tmp, content)
            .with_context(|| format!("Failed to write temp keymap: {}", tmp.display()))?;
        fs::rename(&tmp, path).with_context(|| {
            let _ = fs::remove_file(&tmp);
            format!("Failed to replace keymap file: {}", path.display())
        })?;
        Ok(())
    }

    /// Loads a standalone `.toml` keymap file.
    /// Keys omitted from `[bindings]` are treated as unassigned.
    pub fn load_from_file(path: &Path) -> Result<Self> {
        let raw = fs::read_to_string(path)
            .with_context(|| format!("Failed to read keymap file: {}", path.display()))?;
        let parsed: KeyMapFile = toml::from_str(&raw)
            .with_context(|| format!("Failed to parse keymap file: {}", path.display()))?;

        let mut bindings = BTreeMap::new();
        for def in PC98_KEY_CATALOG {
            let keys = parsed
                .bindings
                .get(def.id)
                .map(|v| normalize_host_key_list(v))
                .unwrap_or_default();
            bindings.insert(def.id.to_string(), keys);
        }
        let mut cfg = Self {
            bindings,
            reverse: HashMap::new(),
        };
        cfg.rebuild_lookup();
        Ok(cfg)
    }
}

impl PartialEq for KeyMapConfig {
    fn eq(&self, other: &Self) -> bool {
        self.bindings == other.bindings
    }
}

impl Eq for KeyMapConfig {}

impl Default for KeyMapConfig {
    fn default() -> Self {
        Self::default_pc98()
    }
}

/// Standalone `.toml` file container for export/import.
#[derive(Debug, Serialize, Deserialize, Clone, Default)]
#[serde(default)]
struct KeyMapFile {
    bindings: BTreeMap<String, Vec<String>>,
}

pub fn pc98_key_def(id: &str) -> Option<&'static Pc98KeyDef> {
    PC98_KEY_CATALOG.iter().find(|d| d.id == id)
}

pub fn pc98_label_by_scan(scan_code: u8) -> &'static str {
    PC98_KEY_CATALOG
        .iter()
        .find(|d| d.scan_code == scan_code)
        .map(|d| d.label)
        .unwrap_or("Unknown")
}

/// Canonical string name for a host `egui::Key` used in TOML serialization.
pub fn host_key_name(key: egui::Key) -> &'static str {
    key.name()
}

/// Parses a serialized host key name back to `egui::Key` with guaranteed round-trip over `Key::ALL`.
pub fn parse_host_key(name: &str) -> Option<egui::Key> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return None;
    }
    egui::Key::ALL
        .iter()
        .copied()
        .find(|k| k.name().eq_ignore_ascii_case(trimmed))
        .or_else(|| egui::Key::from_name(trimmed))
}

/// Canonicalizes a list of host key names (dropping invalid/duplicate entries).
pub fn normalize_host_key_list(names: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for raw in names {
        if let Some(key) = parse_host_key(raw) {
            let canon = host_key_name(key).to_string();
            if !out.contains(&canon) {
                out.push(canon);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_keymap_matches_core_pc98_scancodes_without_conflicts() {
        let map = KeyMapConfig::default_pc98();
        assert!(map.find_conflicts().is_empty());
        assert_eq!(map.lookup_host_key(egui::Key::Escape), Some(0x00));
        assert_eq!(map.lookup_host_key(egui::Key::A), Some(0x1D));
        assert_eq!(map.lookup_host_key(egui::Key::End), Some(0x3F)); // HELP
        assert_eq!(map.lookup_host_key(egui::Key::Pause), Some(0x60)); // STOP
        assert_eq!(map.lookup_host_key(egui::Key::ShiftLeft), Some(0x70));
        assert_eq!(map.lookup_host_key(egui::Key::ShiftRight), Some(0x70));
        assert_eq!(map.lookup_host_key(egui::Key::ControlLeft), Some(0x74));
        assert_eq!(map.lookup_host_key(egui::Key::F11), None);
    }

    #[test]
    fn assign_primary_swaps_keys_when_swap_on_conflict_enabled() {
        let mut map = KeyMapConfig::default_pc98();
        let msg = map.assign_primary("z", egui::Key::X, true);
        assert!(msg.contains("Swapped"));
        assert_eq!(map.lookup_host_key(egui::Key::X), Some(0x29)); // PC-98 Z
        assert_eq!(map.lookup_host_key(egui::Key::Z), Some(0x2A)); // PC-98 X
        assert!(map.find_conflicts().is_empty());
    }

    #[test]
    fn assign_primary_steals_key_when_swap_disabled() {
        let mut map = KeyMapConfig::default_pc98();
        let _ = map.assign_primary("z", egui::Key::X, false);
        assert_eq!(map.lookup_host_key(egui::Key::X), Some(0x29)); // PC-98 Z
        assert_eq!(map.lookup_host_key(egui::Key::Z), None);
        assert!(map.host_keys_for("x").is_empty());
        assert!(map.find_conflicts().is_empty());
    }

    #[test]
    fn diff_and_override_roundtrip() {
        let base = KeyMapConfig::default_pc98();
        let mut edited = base.clone();
        edited.assign_primary("help", egui::Key::F12, true);
        edited.assign_primary("z", egui::Key::X, true);

        let diff = edited.diff_against(&base);
        assert_eq!(diff.len(), 3); // help, z, x

        let mut reconstructed = base.clone();
        reconstructed.apply_overrides(&diff);
        assert_eq!(reconstructed, edited);
    }

    #[test]
    fn save_and_load_keymap_file_roundtrip() {
        let tmp = generate_temp_path_in(&std::env::temp_dir(), "keymap_roundtrip");
        let mut map = KeyMapConfig::default_pc98();
        map.assign_primary("z", egui::Key::X, true);
        map.assign_primary("xfer", egui::Key::F11, false);
        map.clear_binding("copy");

        map.save_to_file(&tmp).unwrap();
        let loaded = KeyMapConfig::load_from_file(&tmp).unwrap();
        let _ = fs::remove_file(&tmp);

        assert_eq!(loaded, map);
        assert_eq!(loaded.lookup_host_key(egui::Key::F11), Some(0x35)); // XFER
        assert_eq!(loaded.lookup_host_key(egui::Key::PrintScreen), None);
    }
}
