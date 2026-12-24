// SPDX-License-Identifier: GPL-2.0-or-later
//
// PC-9801 Video subsystem (text/graphics renderer, GDC, GRCG, EGC, CRTC, CG-ROM).
// Rendering behavior referenced from NP2 (`vram/maketext.c`, `vram/makegrph.c`, `vram/scrndraw.c`).

use super::{
    pc98_cgrom::Pc98CgRom,
    pc98_crtc::Pc98Crtc,
    pc98_egc::Pc98Egc,
    pc98_gdc::{GdcWriteEffect, Pc98Gdc, GDC_CSRFORM, GDC_PITCH, PC98_TEXT_COLORS},
    pc98_gdc_draw,
    pc98_grcg::{Pc98Gram, Pc98Grcg, PC98_GRAM_PAGES, PC98_GRAM_PLANES, PC98_GRAM_PLANE_SIZE},
};
use crate::machine::snapshot::GdcSnapshot;
use crate::types::{PC98_FB_HEIGHT, PC98_FB_WIDTH};

const TEXT_COLS_MAX: usize = 80;
const BG_COLOR: u32 = 0xFF00_0000;

const TXTATR_ST: u8 = 0x01;
const TXTATR_BL: u8 = 0x02;
const TXTATR_RV: u8 = 0x04;
const TXTATR_UL: u8 = 0x08;
const TXTATR_VL: u8 = 0x10;
const TXTATR_BG: u8 = 0x10;

pub struct Pc98Video {
    pub gdc: Pc98Gdc,
    pub crtc: Pc98Crtc,
    pub cgrom: Pc98CgRom,
    pub grcg: Pc98Grcg,
    pub egc: Pc98Egc,
    gram: Box<Pc98Gram>,
    fb: Vec<u32>,
}

impl Pc98Video {
    pub fn new() -> Self {
        let gram = vec![[[0u8; PC98_GRAM_PLANE_SIZE]; PC98_GRAM_PLANES]; PC98_GRAM_PAGES]
            .into_boxed_slice()
            .try_into()
            .unwrap();
        Self {
            gdc: Pc98Gdc::new(),
            crtc: Pc98Crtc::new(),
            cgrom: Pc98CgRom::new(),
            grcg: Pc98Grcg::new(),
            egc: Pc98Egc::new(),
            gram,
            fb: vec![BG_COLOR; (PC98_FB_WIDTH * PC98_FB_HEIGHT) as usize],
        }
    }

    pub fn reset(&mut self, dipsw: &[u8; 3]) {
        let is_15khz = (dipsw[0] & 0x01) != 0;
        self.gdc.reset(is_15khz);
        self.crtc.reset(is_15khz);
        self.cgrom.reset_regs();
        self.cgrom.set_ank16_mode(self.gdc.is_ank16_mode());
        self.grcg.reset();
        self.egc.reset();
        for bank in self.gram.iter_mut() {
            for plane in bank.iter_mut() {
                plane.fill(0);
            }
        }
        self.fb.fill(BG_COLOR);
    }

    pub fn load_font(&mut self, font_data: &[u8]) {
        self.cgrom.load_v98_font(font_data);
    }

    pub fn on_vsync_edge(&mut self, cpu_cycles: u64, cpu_freq: u64) -> (bool, u64) {
        self.gdc.on_vsync_edge(cpu_cycles, cpu_freq)
    }

    pub fn next_vsync_cycle(&self, cpu_cycles: u64, cpu_freq: u64) -> u64 {
        self.gdc.next_vsync_cycle(cpu_cycles, cpu_freq)
    }

    pub fn frame_rate_hz(&self) -> f64 {
        self.gdc.frame_rate_hz()
    }

    pub fn on_cpu_freq_changed(&mut self, cpu_cycles: u64, old_freq: u64, new_freq: u64) {
        self.gdc.on_cpu_freq_changed(cpu_cycles, old_freq, new_freq);
    }

    pub fn sync_frame_origin(&mut self, cpu_cycles: u64) {
        self.gdc.sync_frame_origin(cpu_cycles);
    }

    #[inline]
    pub fn is_egc_active(&self) -> bool {
        self.gdc.is_egc_enabled() && self.grcg.is_enabled()
    }

    pub fn flush_slave_fifo(&mut self) {
        let bank = (self.gdc.access_bank & 1) as usize;
        let egc_active = self.gdc.is_egc_enabled() && self.grcg.is_enabled();
        let gram = &mut self.gram;
        let grcg = &self.grcg;
        let egc = &mut self.egc;
        self.gdc.slave.process_fifo_with(true, 0, 0, &mut |op| {
            let egc_opt = if egc_active { Some(&mut *egc) } else { None };
            pc98_gdc_draw::execute_op(gram, bank, grcg, egc_opt, op);
        });
    }

    pub fn read_gdc_port(&mut self, portnum: u16, cpu_cycles: u64, cpu_freq: u64) -> u8 {
        let bank = (self.gdc.access_bank & 1) as usize;
        let egc_active = self.gdc.is_egc_enabled() && self.grcg.is_enabled();
        let gram = &mut self.gram;
        let grcg = &self.grcg;
        let egc = &mut self.egc;
        self.gdc
            .read_port_with(portnum, cpu_cycles, cpu_freq, &mut |op| {
                let egc_opt = if egc_active { Some(&mut *egc) } else { None };
                pc98_gdc_draw::execute_op(gram, bank, grcg, egc_opt, op);
            })
    }

    pub fn write_gdc_port(
        &mut self,
        portnum: u16,
        value: u8,
        cpu_cycles: u64,
        cpu_freq: u64,
    ) -> GdcWriteEffect {
        if portnum == 0xA6 || portnum == 0x6A {
            self.flush_slave_fifo();
        }
        let bank = (self.gdc.access_bank & 1) as usize;
        let egc_active = self.gdc.is_egc_enabled() && self.grcg.is_enabled();
        let gram = &mut self.gram;
        let grcg = &self.grcg;
        let egc = &mut self.egc;
        let eff = self
            .gdc
            .write_port_with(portnum, value, cpu_cycles, cpu_freq, &mut |op| {
                let egc_opt = if egc_active { Some(&mut *egc) } else { None };
                pc98_gdc_draw::execute_op(gram, bank, grcg, egc_opt, op);
            });
        if let Some(ank16) = eff.ank16_mode {
            self.cgrom.set_ank16_mode(ank16);
        }
        eff
    }

    pub fn read_grcg_port(&self, portnum: u16) -> u8 {
        self.grcg.read_port(portnum)
    }

    pub fn write_grcg_port(&mut self, portnum: u16, value: u8) {
        self.flush_slave_fifo();
        self.grcg.write_port(portnum, value);
    }

    pub fn write_egc_port_u8(&mut self, portnum: u16, value: u8) {
        self.flush_slave_fifo();
        self.egc
            .write_port_u8(portnum, value, self.gdc.is_egc_enabled());
    }

    pub fn write_egc_port_u16(&mut self, portnum: u16, value: u16) {
        self.flush_slave_fifo();
        self.egc
            .write_port_u16(portnum, value, self.gdc.is_egc_enabled());
    }

    pub fn read_gram_u8(&mut self, addr32: u32) -> u8 {
        self.flush_slave_fifo();
        let Some((plane, offset)) = Self::decode_gram_addr(addr32) else {
            return 0xFF;
        };
        let bank = (self.gdc.access_bank & 1) as usize;
        if self.is_egc_active() {
            self.egc.read_byte(&self.gram, bank, plane, offset)
        } else {
            self.grcg.read_gram_u8(&self.gram, bank, plane, offset)
        }
    }

    pub fn write_gram_u8(&mut self, addr32: u32, value: u8) {
        self.flush_slave_fifo();
        let Some((plane, offset)) = Self::decode_gram_addr(addr32) else {
            return;
        };
        let bank = (self.gdc.access_bank & 1) as usize;
        if self.is_egc_active() {
            self.egc.write_byte(&mut self.gram, bank, offset, value);
        } else {
            self.grcg
                .write_gram_u8(&mut self.gram, bank, plane, offset, value);
        }
    }

    pub fn read_gram_u16(&mut self, addr32: u32) -> u16 {
        self.flush_slave_fifo();
        if self.is_egc_active() {
            let Some((plane, offset)) = Self::decode_gram_addr(addr32) else {
                return 0xFFFF;
            };
            let bank = (self.gdc.access_bank & 1) as usize;
            self.egc.read_u16(&self.gram, bank, plane, offset)
        } else {
            let lo = self.read_gram_u8(addr32) as u16;
            let hi = self.read_gram_u8(addr32.wrapping_add(1)) as u16;
            lo | (hi << 8)
        }
    }

    pub fn write_gram_u16(&mut self, addr32: u32, value: u16) {
        self.flush_slave_fifo();
        if self.is_egc_active() {
            let Some((_plane, offset)) = Self::decode_gram_addr(addr32) else {
                return;
            };
            let bank = (self.gdc.access_bank & 1) as usize;
            self.egc.write_u16(&mut self.gram, bank, offset, value);
        } else {
            self.write_gram_u8(addr32, value as u8);
            self.write_gram_u8(addr32.wrapping_add(1), (value >> 8) as u8);
        }
    }

    pub fn write_crtc_port(&mut self, portnum: u16, value: u8) {
        self.crtc.write_port(portnum, value);
    }

    pub fn read_cgrom_port(&self, portnum: u16) -> u8 {
        self.cgrom.read_port(portnum)
    }

    pub fn write_cgrom_port(&mut self, portnum: u16, value: u8) {
        self.cgrom.write_port(portnum, value);
    }

    pub fn read_cg_window(&self, addr32: u32) -> u8 {
        self.cgrom.read_window(addr32)
    }

    pub fn write_cg_window(&mut self, addr32: u32, value: u8) {
        self.cgrom.write_window(addr32, value);
    }

    pub fn texture_data(&self) -> (&[u32], usize, u32, u32) {
        (
            &self.fb,
            (PC98_FB_WIDTH * 4) as usize,
            PC98_FB_WIDTH,
            PC98_FB_HEIGHT,
        )
    }

    /// Side-effect-free read of a single 32KB G-RAM plane (`bank`: 0..2, `plane`: 0=B, 1=R, 2=G, 3=E).
    /// Does not flush Slave GDC FIFO or modify GRCG/EGC latch state.
    pub fn read_gram_plane(
        &self,
        bank: usize,
        plane: usize,
    ) -> Option<&[u8; PC98_GRAM_PLANE_SIZE]> {
        self.gram.get(bank)?.get(plane)
    }

    /// Side-effect-free G-RAM byte inspection at physical address `0xA8000..=0xBFFFF` or `0xE0000..=0xE7FFF`
    /// using the current GDC `access_bank`. Bypasses GRCG TCR and EGC shifter state.
    pub fn peek_gram_u8(&self, addr32: u32) -> u8 {
        let Some((plane, offset)) = Self::decode_gram_addr(addr32) else {
            return 0xFF;
        };
        let bank = (self.gdc.access_bank & 1) as usize;
        self.gram[bank][plane][offset & 0x7FFF]
    }

    /// Side-effect-free G-RAM byte overwrite using the current GDC `access_bank`.
    /// Bypasses GRCG TDW/RMW and EGC ROP logic.
    pub fn poke_gram_u8(&mut self, addr32: u32, value: u8) {
        let Some((plane, offset)) = Self::decode_gram_addr(addr32) else {
            return;
        };
        let bank = (self.gdc.access_bank & 1) as usize;
        self.gram[bank][plane][offset & 0x7FFF] = value;
    }

    pub fn snapshot(&self, cpu_cycles: u64, cpu_freq: u64) -> GdcSnapshot {
        let grcg = self.grcg.snapshot();
        let egc = self
            .egc
            .snapshot(self.gdc.is_egc_enabled(), self.is_egc_active());
        self.gdc
            .snapshot(cpu_cycles, cpu_freq, grcg, egc, &self.crtc)
    }

    /// Extracts visible text lines currently displayed on the PC-9801 text screen as UTF-8 strings.
    ///
    /// Respects Master GDC display enable, 40/80-column mode, scroll partitions, pitch,
    /// `TXTATR_ST` visibility attribute, ANK (ASCII / half-width Katakana / PC-98 box-drawing
    /// & NEC symbols), and JIS X 0208 / NEC Row 13 / IBM-extension Kanji via `encoding_rs::SHIFT_JIS`.
    /// Completely side-effect free (`&self`).
    pub fn read_text_screen_lines(
        &self,
        tvram: &[u8],
        include_when_display_off: bool,
    ) -> Vec<String> {
        if tvram.len() < 0x4000 {
            return Vec::new();
        }
        if !include_when_display_off && !self.gdc.is_display_enabled() {
            return Vec::new();
        }

        let double_scan = self.gdc.is_200line_mode();
        let active_height: usize = if double_scan { 200 } else { 400 };
        let row_scanlines = ((self.gdc.master.para[GDC_CSRFORM] & 0x1F) as usize + 1).max(1);
        let total_rows = active_height.div_ceil(row_scanlines).clamp(1, 50);

        let is_40col = self.gdc.is_40col_mode();
        let cols: usize = if is_40col { 40 } else { 80 };
        let col_step: usize = if is_40col { 2 } else { 1 };
        let semi_graph = self.gdc.is_semi_graph_mode();
        let bitac = self.gdc.bitac_mask();

        let raw_pitch = self.gdc.master.pitch();
        let pitch = if raw_pitch == 0 { 80 } else { raw_pitch };

        let mut scrp: usize = 0;
        let (mut esi, first_scroll) = self.gdc.master.scroll_partition(0);
        let mut scroll_rem = if first_scroll == 0 {
            1024
        } else {
            first_scroll
        };

        let mut lines = Vec::with_capacity(total_rows);

        for _row in 0..total_rows {
            let mut line = String::with_capacity(cols);
            let mut edi = esi;
            let mut kanji_2nd = false;
            let mut gaiji_half = false;
            let mut last_gaiji_code: u16 = 0;

            for _x in 0..cols {
                let ch_lo = tvram[edi * 2];
                let ch_hi = tvram[edi * 2 + 1];
                let attr = tvram[0x2000 + edi * 2];

                if kanji_2nd {
                    kanji_2nd = false;
                } else if (attr & TXTATR_ST) == 0 {
                    // Secret / hidden attribute bit (bit 0 == 0): rendered blank on real hardware.
                    gaiji_half = false;
                    line.push(' ');
                } else if (ch_hi & bitac) == 0 {
                    gaiji_half = false;
                    if (attr & TXTATR_BG) != 0 && semi_graph {
                        line.push(match ch_lo {
                            0x00 => ' ',
                            0xFF => '█',
                            _ => '▒',
                        });
                    } else {
                        line.push(decode_pc98_ank(ch_lo));
                    }
                } else {
                    let ku = ch_lo & 0x7F;
                    let ten = ch_hi & 0x7F;
                    if ku == 0x56 || ku == 0x57 {
                        // User-defined Gaiji (2 cells when paired)
                        let code = ((ten as u16) << 8) | (ku as u16);
                        if gaiji_half && code == last_gaiji_code {
                            gaiji_half = false;
                        } else {
                            gaiji_half = true;
                            last_gaiji_code = code;
                            line.push('〓');
                        }
                    } else if (0x09..0x0C).contains(&ku) {
                        // Single-cell NEC half-width special kanji area
                        gaiji_half = false;
                        line.push(decode_pc98_half_kanji(ku, ten));
                    } else {
                        gaiji_half = false;
                        kanji_2nd = true;
                        let jis1 = ku.wrapping_add(0x20);
                        let jis2 = ten;
                        line.push(decode_pc98_jis(jis1, jis2));
                    }
                }

                edi = (edi + col_step) & 0x0FFF;
            }

            lines.push(line.trim_end_matches(' ').to_string());

            esi = (esi + pitch) & 0x0FFF;
            if scroll_rem <= row_scanlines {
                scrp = (scrp + 1) & 3;
                let (next_esi, next_lines) = self.gdc.master.scroll_partition(scrp);
                esi = next_esi;
                scroll_rem = if next_lines == 0 { 1024 } else { next_lines };
            } else {
                scroll_rem -= row_scanlines;
            }
        }

        lines
    }

    /// Returns the entire current PC-9801 text screen as a single UTF-8 string (`\n`-separated rows).
    /// Returns an empty string when text display is disabled.
    pub fn read_text_screen_utf8(&self, tvram: &[u8]) -> String {
        self.read_text_screen_lines(tvram, false).join("\n")
    }

    pub fn render(&mut self, tvram: &[u8]) {
        self.fb.fill(BG_COLOR);
        self.render_graphics();
        self.render_text(tvram);
    }

    #[inline]
    fn decode_gram_addr(addr32: u32) -> Option<(usize, usize)> {
        let addr = (addr32 & 0x0F_FFFF) as usize;
        match addr {
            0xA8000..=0xAFFFF => Some((0, addr - 0xA8000)), // B plane
            0xB0000..=0xB7FFF => Some((1, addr - 0xB0000)), // R plane
            0xB8000..=0xBFFFF => Some((2, addr - 0xB8000)), // G plane
            0xE0000..=0xE7FFF => Some((3, addr - 0xE0000)), // E plane
            _ => None,
        }
    }

    fn render_graphics(&mut self) {
        self.flush_slave_fifo();
        if !self.gdc.is_grph_display_enabled() {
            return;
        }

        let analog = self.gdc.analog_16color();
        let lut = self.gdc.palette.build_grph_lut(analog);
        let bank = (self.gdc.disp_bank & 1) as usize;
        let planes = &self.gram[bank];

        let width = PC98_FB_WIDTH as usize;
        let double_scan = self.gdc.is_200line_mode();
        let grph_200_interleave = !double_scan && self.gdc.is_grph_200line_interleave();
        let active_height: usize = if double_scan { 200 } else { 400 };
        let lr = ((self.gdc.slave.para[GDC_CSRFORM] & 0x1F) as usize) + 1;
        let raw_pitch = self.gdc.slave.para[GDC_PITCH] as usize;

        let mut y: usize = 0;
        for part in 0..4usize {
            if y >= active_height {
                break;
            }
            let (mut vad, lines, im_bit) = self.gdc.slave.slave_scroll_partition(part);
            let pitch = (if im_bit { raw_pitch } else { raw_pitch << 1 }) & 0xFE;
            let mut remain = if lines == 0 { 1024 } else { lines };
            let mut mul = lr;

            while remain > 0 && y < active_height {
                if grph_200_interleave && (y & 1) == 1 {
                    let src_start = (y - 1) * width;
                    let dst_start = y * width;
                    self.fb.copy_within(src_start..src_start + width, dst_start);
                } else {
                    let row_offset = if double_scan {
                        (y * 2) * width
                    } else {
                        y * width
                    };
                    let mut vc = vad;
                    for col in 0..80usize {
                        let b = planes[0][vc];
                        let r = planes[1][vc];
                        let g = planes[2][vc];
                        let e = if analog { planes[3][vc] } else { 0 };
                        let px_base = row_offset + col * 8;
                        for bit in 0..8usize {
                            let shift = 7 - bit;
                            let idx = (((b >> shift) & 1)
                                | (((r >> shift) & 1) << 1)
                                | (((g >> shift) & 1) << 2)
                                | (((e >> shift) & 1) << 3))
                                as usize;
                            self.fb[px_base + bit] = lut[idx];
                        }
                        vc = (vc + 1) & 0x7FFF;
                    }
                    if double_scan {
                        let src_start = (y * 2) * width;
                        let dst_start = (y * 2 + 1) * width;
                        self.fb.copy_within(src_start..src_start + width, dst_start);
                    }
                }

                y += 1;
                remain -= 1;
                mul -= 1;
                if mul == 0 {
                    mul = lr;
                    vad = (vad + pitch) & 0x7FFF;
                }
            }
        }
    }

    fn render_text(&mut self, tvram: &[u8]) {
        if !self.gdc.is_display_enabled() || tvram.len() < 0x4000 {
            return;
        }
        self.gdc.master.process_fifo();

        let width = PC98_FB_WIDTH as usize;
        let double_scan = self.gdc.is_200line_mode();
        let active_height: usize = if double_scan { 200 } else { 400 };
        let is_40col = self.gdc.is_40col_mode();
        let cols: usize = if is_40col { 40 } else { 80 };
        let col_step: usize = if is_40col { 2 } else { 1 };
        let ank16 = self.gdc.is_ank16_mode();
        let semi_graph = self.gdc.is_semi_graph_mode();
        let bitac = self.gdc.bitac_mask();
        let double_v_ank8 = !ank16 && (self.gdc.crt15khz & 0x01) == 0;

        let csr0 = self.gdc.master.para[GDC_CSRFORM];
        let csr1 = self.gdc.master.para[GDC_CSRFORM + 1];
        let csr2 = self.gdc.master.para[GDC_CSRFORM + 2];
        let text_lr = (csr0 & 0x1F) as i32;
        let cursor_top = (csr1 & 0x1F) as i32;
        let cursor_bottom = (csr2 >> 3) as i32;
        let blink_phase = self.gdc.vsync_count >> 4;
        let cursor_visible = if (csr0 & 0x80) == 0 {
            false
        } else if (csr1 & 0x20) != 0 {
            true
        } else {
            (blink_phase & 1) != 0
        };
        let blink_visible = (blink_phase & 3) != 0;

        let text_pl = self.crtc.pl as i32;
        let text_bl = (self.crtc.bl as i32) + 1;
        let text_cl = (self.crtc.cl as i32).min(16);
        let text_ssl = self.crtc.ssl as i32;
        let mut text_sur = self.crtc.sur as i32;
        let mut text_sdr: i32 = -1;

        let (topline, lines) = if text_pl >= 16 {
            (text_pl - 32, text_bl)
        } else {
            let mut l = text_bl - text_pl;
            if l <= 0 {
                l += 32;
            }
            (text_pl, l)
        };
        let mut nowline = topline;

        let mut wait2: i32 = 0;
        if text_sur == 0 {
            wait2 = text_ssl;
            text_sdr = (self.crtc.sdr as i32) + 1;
        } else {
            text_sur = 32 - text_sur;
        }

        let pitch = self.gdc.master.pitch();
        let csrw = self.gdc.master.csrw() as usize;
        let mut scrp: usize = 0;
        let (mut esi, first_scroll) = self.gdc.master.scroll_partition(0);
        let mut scroll_rem = if first_scroll == 0 {
            1024
        } else {
            first_scroll
        };

        let mut wait1: i32 = 0;
        let mut lr_cnt: i32 = 0;
        let mut reload_line = false;
        let mut line_cnt: i32 = 0;

        let mut bitmap = [0usize; TEXT_COLS_MAX];
        let mut cell_attr = [0u8; TEXT_COLS_MAX];
        let mut cell_color = [0u32; TEXT_COLS_MAX];
        let mut cell_vdouble = [false; TEXT_COLS_MAX];
        let mut cell_kanji_left = [false; TEXT_COLS_MAX];
        let mut cell_blank = [false; TEXT_COLS_MAX];
        let mut cur_col: Option<usize> = None;

        let fontrom = self.cgrom.fontrom();
        let mut y: usize = 0;

        while y < active_height {
            if wait1 == 0 {
                if lr_cnt == 0 {
                    lr_cnt = text_lr;
                    reload_line = true;
                } else {
                    lr_cnt -= 1;
                }
            } else {
                wait1 -= 1;
            }

            if reload_line {
                reload_line = false;
                cur_col = None;

                let mut edi = esi;
                let mut gaiji_half: usize = 0;
                let mut kanji_2nd = false;
                let mut last_bitmap: usize = 0;

                for x in 0..cols {
                    if edi == csrw && cursor_visible {
                        cur_col = Some(x);
                    }
                    let ch_lo = tvram[edi * 2];
                    let ch_hi = tvram[edi * 2 + 1];
                    let attr = tvram[0x2000 + edi * 2];

                    cell_attr[x] = attr;
                    cell_color[x] = PC98_TEXT_COLORS[((attr >> 5) & 0x07) as usize];
                    cell_vdouble[x] = false;
                    cell_kanji_left[x] = false;
                    cell_blank[x] = false;

                    if kanji_2nd {
                        kanji_2nd = false;
                        bitmap[x] = last_bitmap + 0x800;
                        if x > 0 {
                            cell_kanji_left[x - 1] = true;
                            cell_vdouble[x] = cell_vdouble[x - 1];
                        }
                    } else if (ch_hi & bitac) == 0 {
                        gaiji_half = 0;
                        if ank16 {
                            let mut off = 0x80000 + ((ch_lo as usize) << 4);
                            if (attr & TXTATR_BG) != 0 && semi_graph {
                                off += 0x1000;
                            }
                            bitmap[x] = off;
                        } else {
                            let mut off = 0x82000 + ((ch_lo as usize) << 4);
                            cell_vdouble[x] = double_v_ank8;
                            if (attr & TXTATR_BG) != 0 && semi_graph {
                                off += 8;
                            }
                            bitmap[x] = off;
                        }
                    } else {
                        let kc = (ch_lo as usize) | ((ch_hi as usize) << 8);
                        let mut off = (kc & 0x7F7F) << 4;
                        let ku = kc & 0x7F;
                        if ku == 0x56 || ku == 0x57 {
                            if gaiji_half != 0 && off == (last_bitmap & !0x0F) && x > 0 {
                                cell_kanji_left[x - 1] = true;
                            }
                            off += gaiji_half;
                            gaiji_half ^= 0x800;
                        } else {
                            gaiji_half = 0;
                            if !(0x09..0x0C).contains(&ku) {
                                kanji_2nd = true;
                            }
                        }
                        if (attr & TXTATR_BG) != 0 && semi_graph {
                            cell_vdouble[x] = true;
                            off += 8;
                        } else if !ank16 {
                            cell_vdouble[x] = double_v_ank8;
                        }
                        bitmap[x] = off;
                    }

                    last_bitmap = bitmap[x];
                    if (attr & TXTATR_ST) == 0 || ((attr & TXTATR_BL) != 0 && !blink_visible) {
                        cell_blank[x] = true;
                    }
                    edi = (edi + col_step) & 0x0FFF;
                }

                esi = (esi + pitch) & 0x0FFF;
            }

            if text_sdr == 0 && nowline >= topline + text_ssl {
                nowline = topline;
                text_sdr -= 1;
                wait1 = text_ssl;
            }

            if wait2 == 0 {
                let row_offset = if double_scan {
                    (y * 2) * width
                } else {
                    y * width
                };
                let in_font_raster = nowline >= 0 && nowline < text_cl;
                let is_underline_raster = (nowline + 1) == lines;
                let cursor_on_raster = nowline >= cursor_top && nowline <= cursor_bottom;

                for x in 0..cols {
                    let attr = cell_attr[x];
                    let fg = cell_color[x];
                    let mut reverse = (attr & TXTATR_RV) != 0;

                    if cursor_on_raster {
                        if let Some(cc) = cur_col {
                            if x == cc || (x == cc + 1 && cell_kanji_left[cc]) {
                                reverse = !reverse;
                            }
                        }
                    }

                    let mut bits = if in_font_raster && !cell_blank[x] {
                        let fnt_line = if cell_vdouble[x] {
                            (nowline >> 1) & 0x0F
                        } else {
                            nowline & 0x0F
                        } as usize;
                        fontrom.get(bitmap[x] + fnt_line).copied().unwrap_or(0)
                    } else {
                        0
                    };

                    if is_underline_raster && (attr & TXTATR_UL) != 0 {
                        bits = 0xFF;
                    }
                    if !semi_graph && (attr & TXTATR_VL) != 0 {
                        bits |= 0x08;
                    }

                    if is_40col {
                        let px_base = row_offset + x * 16;
                        for bit_idx in 0..8usize {
                            let set = ((bits << bit_idx) & 0x80) != 0;
                            if set ^ reverse {
                                self.fb[px_base + bit_idx * 2] = fg;
                                self.fb[px_base + bit_idx * 2 + 1] = fg;
                                if double_scan {
                                    self.fb[px_base + width + bit_idx * 2] = fg;
                                    self.fb[px_base + width + bit_idx * 2 + 1] = fg;
                                }
                            }
                        }
                    } else {
                        let px_base = row_offset + x * 8;
                        for bit_idx in 0..8usize {
                            let set = ((bits << bit_idx) & 0x80) != 0;
                            if set ^ reverse {
                                self.fb[px_base + bit_idx] = fg;
                                if double_scan {
                                    self.fb[px_base + width + bit_idx] = fg;
                                }
                            }
                        }
                    }
                }

                y += 1;
                scroll_rem = scroll_rem.saturating_sub(1);
                if scroll_rem == 0 {
                    scrp = (scrp + 1) & 3;
                    let (next_esi, next_scroll) = self.gdc.master.scroll_partition(scrp);
                    esi = next_esi;
                    scroll_rem = if next_scroll == 0 { 1024 } else { next_scroll };
                    reload_line = true;
                }
            } else {
                wait2 -= 1;
            }

            nowline += 1;
            if text_sdr != 0 && nowline >= lines {
                nowline = topline;
                text_sdr -= 1;
                line_cnt += 1;
                if line_cnt == text_sur {
                    wait2 = text_ssl;
                    text_sdr = (self.crtc.sdr as i32) + 1;
                }
            }
        }
    }
}

impl Default for Pc98Video {
    fn default() -> Self {
        Self::new()
    }
}

/// Authentic NEC PC-9801 ANK 0x80..=0x9F block / box-drawing table (verified against PC-9801 CG-ROM).
const PC98_ANK_80_9F: [char; 32] = [
    '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█', // 0x80..=0x87
    '▏', '▎', '▍', '▌', '▋', '▊', '▉', '┼', // 0x88..=0x8F
    '┴', '┬', '┤', '├', '▔', '─', '│', '▕', // 0x90..=0x97
    '┌', '┐', '└', '┘', '╭', '╮', '╰', '╯', // 0x98..=0x9F
];

/// Authentic NEC PC-9801 ANK 0xE0..=0xFF symbols & kanji-unit glyphs (verified against PC-9801 CG-ROM).
const PC98_ANK_E0_FF: [char; 32] = [
    '═', '╞', '╪', '╡', '◢', '◣', '◥', '◤', // 0xE0..=0xE7
    '♠', '♥', '♦', '♣', '●', '○', '╱', '╲', // 0xE8..=0xEF
    '╳', '円', '年', '月', '日', '時', '分', '秒', // 0xF0..=0xF7
    ' ', ' ', ' ', ' ', '\\', ' ', ' ', ' ', // 0xF8..=0xFF
];

#[inline]
fn decode_pc98_ank(b: u8) -> char {
    match b {
        0x00 | 0x20 => ' ',
        0x21..=0x7E => b as char,
        0x80..=0x9F => PC98_ANK_80_9F[(b - 0x80) as usize],
        0xA1..=0xDF => char::from_u32(0xFF61 + (b - 0xA1) as u32).unwrap_or(' '),
        0xE0..=0xFF => PC98_ANK_E0_FF[(b - 0xE0) as usize],
        _ => ' ',
    }
}

#[inline]
fn decode_pc98_half_kanji(ku: u8, ten: u8) -> char {
    // NEC PC-9801 half-width extended symbols (ku 0x09..=0x0B):
    // 0x09 (JIS 0x29): half-width ASCII/kana/graphics mirror in some BIOS modes
    if ku == 0x09 && (0x21..=0x7E).contains(&ten) {
        return ten as char;
    }
    ' '
}

#[inline]
fn jis_to_sjis(jis1: u8, jis2: u8) -> Option<[u8; 2]> {
    if !(0x21..=0x7E).contains(&jis1) || !(0x21..=0x7E).contains(&jis2) {
        return None;
    }
    let s1 = if jis1 <= 0x5E {
        ((jis1 - 0x21) >> 1) + 0x81
    } else {
        ((jis1 - 0x5F) >> 1) + 0xE0
    };
    let s2 = if (jis1 & 1) != 0 {
        let v = jis2 + 0x1F;
        if v >= 0x7F {
            v + 1
        } else {
            v
        }
    } else {
        jis2 + 0x7E
    };
    Some([s1, s2])
}

fn decode_pc98_jis(jis1: u8, jis2: u8) -> char {
    let Some(sjis) = jis_to_sjis(jis1, jis2) else {
        return ' ';
    };
    let (cow, _had_errors) = encoding_rs::SHIFT_JIS.decode_without_bom_handling(&sjis);
    cow.chars().next().unwrap_or(' ')
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::PC98_FONT_ROM_SIZE;

    fn make_test_font() -> Vec<u8> {
        let mut raw = vec![0u8; PC98_FONT_ROM_SIZE];
        raw[0x0800 + 0x41 * 16..0x0800 + 0x42 * 16].fill(0xFF);
        let kanji_off = 0x1800 + (0x60 * 32 * (0x10 - 1)) + 32;
        raw[kanji_off..kanji_off + 16].fill(0xAA);
        raw[kanji_off + 16..kanji_off + 32].fill(0x55);
        raw
    }

    #[test]
    fn renders_ank_and_kanji_two_cell_and_200line_doubling() {
        let mut video = Pc98Video::new();
        video.reset(&[0x3E, 0xE3, 0x7B]);
        video.load_font(&make_test_font());
        video.write_gdc_port(0x62, 0x0D, 0, 10_000_000);

        let mut tvram = vec![0u8; 0x4000];
        tvram[0] = 0x41;
        tvram[1] = 0x00;
        tvram[0x2000] = 0xE1;
        tvram[2] = 0x10;
        tvram[3] = 0x21;
        tvram[0x2002] = 0x81;
        tvram[4] = 0x90;
        tvram[5] = 0x21;
        tvram[0x2004] = 0x81;

        video.render(&tvram);
        let (fb, _stride, w, h) = video.texture_data();
        assert_eq!((w, h), (640, 400));
        assert_eq!(fb[0], 0xFFFF_FFFF);
        assert_eq!(fb[7], 0xFFFF_FFFF);
        assert_eq!(fb[8], 0xFF00_FF00);
        assert_eq!(fb[9], BG_COLOR);
        assert_eq!(fb[16], BG_COLOR);
        assert_eq!(fb[17], 0xFF00_FF00);

        video.write_gdc_port(0x6E, 0x01, 0, 10_000_000);
        video.render(&tvram);
        let (fb2, _, _, _) = video.texture_data();
        assert_eq!(fb2[0], 0xFFFF_FFFF);
        assert_eq!(fb2[640], 0xFFFF_FFFF);
    }

    #[test]
    fn renders_16color_graphics_bank_switch_and_text_overlay() {
        let mut video = Pc98Video::new();
        video.reset(&[0x3E, 0xE3, 0x7B]);
        video.load_font(&make_test_font());

        // 400-line graphic mode + analog 16-color + Slave CSRFORM lr=1 + START
        video.write_gdc_port(0x68, 0x08, 0, 10_000_000); // clear bit4 (400-line graphics)
        video.write_gdc_port(0x6A, 0x01, 0, 10_000_000); // analog 16-color
        video.write_gdc_port(0xA2, 0x4B, 0, 10_000_000); // CSRFORM
        video.write_gdc_port(0xA0, 0x00, 0, 10_000_000); // lr = 1
        video.write_gdc_port(0xA0, 0x00, 0, 10_000_000);
        video.write_gdc_port(0xA0, 0x00, 0, 10_000_000);
        video.write_gdc_port(0xA2, 0x0D, 0, 10_000_000); // Slave START
        video.write_gdc_port(0x62, 0x0D, 0, 10_000_000); // Master START

        // Set palette entry 13 (B=1, R=0, G=1, E=1) to custom GRB = (0xA, 0xF, 0x3) -> 0xFFFFAA33
        video.write_gdc_port(0xA8, 13, 0, 10_000_000);
        video.write_gdc_port(0xAA, 0x0A, 0, 10_000_000); // G
        video.write_gdc_port(0xAC, 0x0F, 0, 10_000_000); // R
        video.write_gdc_port(0xAE, 0x03, 0, 10_000_000); // B

        // Write pixel 0..7 on row 0 of bank 0 with color 13 (B=1, G=1, E=1)
        video.write_gram_u8(0xA8000, 0xFF); // B
        video.write_gram_u8(0xB0000, 0x00); // R
        video.write_gram_u8(0xB8000, 0xFF); // G
        video.write_gram_u8(0xE0000, 0xFF); // E

        // Switch access bank to 1 and write color 1 (Blue) at row 0
        video.write_gdc_port(0xA6, 1, 0, 10_000_000);
        video.write_gram_u8(0xA8000, 0xFF); // B=1 on bank 1

        // Text 'A' (0x41, solid 0xFF white) at col 1 (x=8..15), col 0 left blank
        let mut tvram = vec![0u8; 0x4000];
        tvram[2] = 0x41;
        tvram[0x2002] = 0xE1; // White, ST=1

        // Display bank 0: x=0..7 should show custom graphic color 13; x=8..15 should show text white
        video.render(&tvram);
        let (fb, _, _, _) = video.texture_data();
        assert_eq!(fb[0], 0xFFFF_AA33);
        assert_eq!(fb[7], 0xFFFF_AA33);
        assert_eq!(fb[8], 0xFFFF_FFFF);
        assert_eq!(fb[15], 0xFFFF_FFFF);

        // Switch display bank to 1: x=0..7 should show default analog palette 1 (0xFF000077)
        video.write_gdc_port(0xA4, 1, 0, 10_000_000);
        video.render(&tvram);
        let (fb1, _, _, _) = video.texture_data();
        assert_eq!(fb1[0], 0xFF00_0077);
        assert_eq!(fb1[8], 0xFFFF_FFFF);
    }
}
