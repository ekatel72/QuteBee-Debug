// SPDX-License-Identifier: GPL-2.0-or-later
//
// NEC PC-9801 Keyboard interface (i8251A USART at ports 0x41/0x43, IRQ1).
// Behavior referenced from NP2 (`io/serial.c`, `keystat.c`).

use std::collections::VecDeque;

const KB_CTR_CAP: usize = 8;
const KB_BUF_CAP: usize = 128;

const STAT_RXRDY: u8 = 0x02;
const STAT_OE: u8 = 0x10;
const STAT_ERR_MASK: u8 = 0x38; // PE | OE | FE
const STAT_IDLE_MASK: u8 = 0x85; // DSR | TxE | TxRDY

const CMD_TXEN: u8 = 0x01;
const CMD_SBRK: u8 = 0x08;
const CMD_ER: u8 = 0x10;

pub const PC98_KEY_SHIFT: u8 = 0x70;
pub const PC98_KEY_CAPS: u8 = 0x71;
pub const PC98_KEY_KANA: u8 = 0x72;
pub const PC98_KEY_GRPH: u8 = 0x73;
pub const PC98_KEY_CTRL: u8 = 0x74;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pc98KbdAction {
    pub enable_timer: bool,
    pub disable_timer: bool,
}

impl Pc98KbdAction {
    #[inline]
    pub fn merge(self, other: Self) -> Self {
        if other.enable_timer {
            Self {
                enable_timer: true,
                disable_timer: false,
            }
        } else {
            Self {
                enable_timer: self.enable_timer,
                disable_timer: self.disable_timer || other.disable_timer,
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pc98KbdTickResult {
    pub raise_irq1: bool,
    pub keep_timer: bool,
}

#[derive(Debug, Clone)]
pub struct Pc98Keyboard {
    data: u8,
    cmd: u8,
    mode: u8,
    status: u8,
    ctr: VecDeque<u8>,
    buf: VecDeque<u8>,
    timer_active: bool,
    // Keyboard MCU control state (NP2 `KEYCTRL`)
    ctrl_mode: u8,
    req_param: bool,
    key_repeat_rate: u8,
    caps_lock: bool,
    kana_lock: bool,
    pressed_keys: [bool; 0x80],
}

impl Default for Pc98Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

impl Pc98Keyboard {
    pub const PC98_PORTS: &'static [u16] = &[0x41, 0x43];

    pub fn new() -> Self {
        Self {
            data: 0xFF,
            cmd: 0x00,
            mode: 0x5E,
            status: 0x00,
            ctr: VecDeque::with_capacity(KB_CTR_CAP),
            buf: VecDeque::with_capacity(KB_BUF_CAP),
            timer_active: false,
            ctrl_mode: 0x00,
            req_param: false,
            key_repeat_rate: 0x21,
            caps_lock: false,
            kana_lock: false,
            pressed_keys: [false; 0x80],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Read from port 0x41 (data) or 0x43 (status).
    /// Returns `(value, clear_irq1)`.
    pub fn read_port(&mut self, portnum: u16) -> (u8, bool) {
        match portnum {
            0x41 => {
                self.status &= !STAT_RXRDY;
                (self.data, true)
            }
            0x43 => (self.status | STAT_IDLE_MASK, false),
            _ => (0xFF, false),
        }
    }

    /// Write to port 0x41 (data/mode) or 0x43 (command).
    pub fn write_port(&mut self, portnum: u16, value: u8) -> Pc98KbdAction {
        match portnum {
            0x41 => {
                if (self.cmd & CMD_TXEN) != 0 {
                    self.handle_ctrl_send(value)
                } else {
                    self.mode = value;
                    Pc98KbdAction::default()
                }
            }
            0x43 => {
                let mut action = Pc98KbdAction::default();
                // Falling edge on SBRK (bit 3: 1 -> 0) triggers keyboard hardware reset signal.
                if (value & CMD_SBRK) == 0 && (self.cmd & CMD_SBRK) != 0 {
                    action = self.reset_signal();
                }
                if (value & CMD_ER) != 0 {
                    self.status &= !STAT_ERR_MASK;
                }
                self.cmd = value;
                action
            }
            _ => Pc98KbdAction::default(),
        }
    }

    /// Enqueue a host key press/release using PC-98 scan codes (0x00..=0x7F make, | 0x80 break).
    pub fn key_event(&mut self, scan_code: u8, pressed: bool) -> Pc98KbdAction {
        let code = scan_code & 0x7F;
        let idx = code as usize;
        let mut action = Pc98KbdAction::default();

        if pressed {
            if code < 0x70 {
                if self.pressed_keys[idx] {
                    // Key repeat: send break then make (NP2 `keystat_down`).
                    action = action.merge(self.push_key(code | 0x80));
                }
                self.pressed_keys[idx] = true;
                action = action.merge(self.push_key(code));
            } else if code <= PC98_KEY_CTRL && !self.pressed_keys[idx] {
                self.pressed_keys[idx] = true;
                self.sync_lock_leds(code, true);
                action = action.merge(self.push_key(code));
            }
        } else if self.pressed_keys[idx] {
            self.pressed_keys[idx] = false;
            self.sync_lock_leds(code, false);
            action = action.merge(self.push_key(code | 0x80));
        }
        action
    }

    /// Periodic 1920 Hz serial transfer callback (NP2 `keyboard_callback`).
    pub fn tick(&mut self) -> Pc98KbdTickResult {
        if !self.ctr.is_empty() || !self.buf.is_empty() {
            if (self.status & STAT_RXRDY) == 0 {
                self.status |= STAT_RXRDY;
                if let Some(byte) = self.ctr.pop_front().or_else(|| self.buf.pop_front()) {
                    self.data = byte;
                }
            }
            Pc98KbdTickResult {
                raise_irq1: true,
                keep_timer: true,
            }
        } else {
            self.timer_active = false;
            Pc98KbdTickResult {
                raise_irq1: false,
                keep_timer: false,
            }
        }
    }

    pub fn debug_summary(&self) -> String {
        format!(
            "stat={:02X} cmd={:02X} mode={:02X} data={:02X} buf={} ctr={} timer={} ctrl_mode={:02X} req_param={}",
            self.status,
            self.cmd,
            self.mode,
            self.data,
            self.buf.len(),
            self.ctr.len(),
            self.timer_active,
            self.ctrl_mode,
            self.req_param,
        )
    }

    fn led_stat(&self) -> u8 {
        let mut ret = 0u8;
        if self.kana_lock {
            ret |= 0x08;
        }
        if self.caps_lock {
            ret |= 0x04;
        }
        ret
    }

    fn sync_lock_leds(&mut self, code: u8, active: bool) {
        match code {
            PC98_KEY_CAPS => self.caps_lock = active,
            PC98_KEY_KANA => self.kana_lock = active,
            _ => {}
        }
    }

    fn reset_signal(&mut self) -> Pc98KbdAction {
        let was_active = self.timer_active;
        self.timer_active = false;
        self.cmd = 0;
        self.status = 0;
        self.ctr.clear();
        self.buf.clear();
        self.req_param = false;
        self.pressed_keys[PC98_KEY_CAPS as usize] = self.caps_lock;
        self.pressed_keys[PC98_KEY_KANA as usize] = self.kana_lock;

        let mut action = Pc98KbdAction {
            enable_timer: false,
            disable_timer: was_active,
        };
        // Resend currently held keys (NP2 `keystat_resendstat`).
        for code in 0..0x80u8 {
            if self.pressed_keys[code as usize] {
                action = action.merge(self.push_key(code));
            }
        }
        action
    }

    fn handle_ctrl_send(&mut self, dat: u8) -> Pc98KbdAction {
        let mut action = Pc98KbdAction::default();
        if !self.req_param {
            self.ctrl_mode = dat;
            match dat {
                0x9C | 0x9D => {
                    self.req_param = true;
                    action = action.merge(self.push_ctrl(0xFA));
                }
                0x9F => {
                    action = action.merge(self.push_ctrl(0xFA));
                    action = action.merge(self.push_ctrl(0xA0));
                    action = action.merge(self.push_ctrl(0x80));
                }
                _ => {
                    action = action.merge(self.push_ctrl(0xFC));
                }
            }
        } else {
            match self.ctrl_mode {
                0x9C => {
                    self.key_repeat_rate = dat;
                    action = action.merge(self.push_ctrl(0xFA));
                }
                0x9D => {
                    if dat == 0x60 {
                        action = action.merge(self.push_ctrl(0xFA));
                        let led = 0x70 | self.led_stat();
                        action = action.merge(self.push_ctrl(led));
                    } else if (dat & 0xF0) == 0x70 {
                        action = action.merge(self.push_ctrl(0xFA));
                        self.kana_lock = (dat & 0x08) != 0;
                        self.caps_lock = (dat & 0x04) != 0;
                        self.pressed_keys[PC98_KEY_KANA as usize] = self.kana_lock;
                        self.pressed_keys[PC98_KEY_CAPS as usize] = self.caps_lock;
                    }
                }
                _ => {}
            }
            self.req_param = false;
        }
        action
    }

    fn push_ctrl(&mut self, data: u8) -> Pc98KbdAction {
        if data == 0xFA || data == 0xFC {
            self.ctr.clear();
        }
        if self.ctr.len() < KB_CTR_CAP {
            self.ctr.push_back(data);
            if !self.timer_active {
                self.timer_active = true;
                return Pc98KbdAction {
                    enable_timer: true,
                    disable_timer: false,
                };
            }
        }
        Pc98KbdAction::default()
    }

    fn push_key(&mut self, data: u8) -> Pc98KbdAction {
        if self.buf.len() < KB_BUF_CAP {
            self.buf.push_back(data);
            if !self.timer_active {
                self.timer_active = true;
                return Pc98KbdAction {
                    enable_timer: true,
                    disable_timer: false,
                };
            }
        } else {
            self.status |= STAT_OE;
        }
        Pc98KbdAction::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kbd_idle_status_and_make_break_irq1_flow() {
        let mut kbd = Pc98Keyboard::new();
        assert_eq!(kbd.read_port(0x43), (0x85, false));
        assert_eq!(kbd.read_port(0x41), (0xFF, true));

        // ESC make (0x00) -> arms timer
        let act = kbd.key_event(0x00, true);
        assert!(act.enable_timer);
        assert!(!act.disable_timer);

        // Tick delivers 0x00, sets RxRDY (bit1), raises IRQ1
        let t1 = kbd.tick();
        assert!(t1.raise_irq1);
        assert!(t1.keep_timer);
        assert_eq!(kbd.read_port(0x43), (0x87, false));
        assert_eq!(kbd.read_port(0x41), (0x00, true));
        assert_eq!(kbd.read_port(0x43), (0x85, false));

        // Next tick with empty queue stops timer
        let t2 = kbd.tick();
        assert!(!t2.raise_irq1);
        assert!(!t2.keep_timer);

        // ESC break (0x80)
        let act_up = kbd.key_event(0x80, false);
        assert!(act_up.enable_timer);
        let t3 = kbd.tick();
        assert!(t3.raise_irq1);
        assert_eq!(kbd.read_port(0x41), (0x80, true));
    }

    #[test]
    fn kbd_key_repeat_sends_break_then_make() {
        let mut kbd = Pc98Keyboard::new();
        let _ = kbd.key_event(0x1D, true); // 'A' make
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41), (0x1D, true));

        // Repeated press while already held -> sends break (0x9D) then make (0x1D)
        let _ = kbd.key_event(0x1D, true);
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41), (0x9D, true));
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41), (0x1D, true));
    }

    #[test]
    fn kbd_ctrl_commands_and_reset_signal() {
        let mut kbd = Pc98Keyboard::new();
        // Enable TxEN via port 0x43
        let _ = kbd.write_port(0x43, 0x17);

        // 0x9F: Identify keyboard -> 0xFA, 0xA0, 0x80
        let act = kbd.write_port(0x41, 0x9F);
        assert!(act.enable_timer);
        let mut resp = Vec::new();
        for _ in 0..3 {
            assert!(kbd.tick().raise_irq1);
            resp.push(kbd.read_port(0x41).0);
        }
        assert_eq!(resp, vec![0xFA, 0xA0, 0x80]);
        assert!(!kbd.tick().keep_timer);

        // 0x9D 0x74: Set CAPS LED ON, then 0x9D 0x60: Query LED -> 0xFA, 0x74
        let _ = kbd.write_port(0x41, 0x9D);
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41).0, 0xFA);
        let _ = kbd.write_port(0x41, 0x74);
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41).0, 0xFA);

        let _ = kbd.write_port(0x41, 0x9D);
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41).0, 0xFA);
        let _ = kbd.write_port(0x41, 0x60);
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41).0, 0xFA);
        let _ = kbd.tick();
        assert_eq!(kbd.read_port(0x41).0, 0x74);

        // Reset signal (SBRK 1 -> 0) resends held CAPS (0x71)
        let _ = kbd.write_port(0x43, 0x08);
        let act_rst = kbd.write_port(0x43, 0x00);
        assert!(act_rst.enable_timer);
        assert!(kbd.tick().raise_irq1);
        assert_eq!(kbd.read_port(0x41).0, PC98_KEY_CAPS);
    }
}
