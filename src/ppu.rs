//! Ricoh 2C02 PPU.
//!
//! The PPU is dot-driven. Registers use the usual loopy `v`/`t`/`x`/`w`
//! scroll state, and a scanline is rendered at the start of its dot window so
//! mid-frame scroll changes take effect on the next scanline.

use crate::frame::{Frame, WIDTH};

pub trait ChrBus {
    fn read_chr(&mut self, addr: u16) -> u8;
    fn write_chr(&mut self, addr: u16, value: u8);
    fn clock_a12(&mut self, _high: bool) {}
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mirroring {
    Horizontal,
    Vertical,
    OneScreenLow,
    OneScreenHigh,
    FourScreen,
}

const PALETTE: [u32; 64] = [
    0x7c7c7c, 0x0000fc, 0x0000bc, 0x4428bc, 0x940084, 0xa80020, 0xa81000, 0x881400,
    0x503000, 0x007800, 0x006800, 0x005800, 0x004058, 0x000000, 0x000000, 0x000000,
    0xbcbcbc, 0x0078f8, 0x0058f8, 0x6844fc, 0xd800cc, 0xe40058, 0xf83800, 0xe45c10,
    0xac7c00, 0x00b800, 0x00a800, 0x00a844, 0x008888, 0x000000, 0x000000, 0x000000,
    0xf8f8f8, 0x3cbcfc, 0x6888fc, 0x9878f8, 0xf878f8, 0xf85898, 0xf87858, 0xfca044,
    0xf8b800, 0xb8f818, 0x58d854, 0x58f898, 0x00e8d8, 0x787878, 0x000000, 0x000000,
    0xfcfcfc, 0xa4e4fc, 0xb8b8f8, 0xd8b8f8, 0xf8b8f8, 0xf8a4c0, 0xf0d0b0, 0xfce0a8,
    0xf8d878, 0xd8f878, 0xb8f8b8, 0xb8f8d8, 0x00fcfc, 0xf8d8f8, 0x000000, 0x000000,
];

#[derive(Clone, Debug)]
pub struct Ppu {
    pub ciram: Vec<u8>,
    pub palette: [u8; 32],
    pub oam: [u8; 256],
    pub ppuctrl: u8,
    pub ppumask: u8,
    pub status: u8,
    pub oamaddr: u8,
    pub v: u16,
    pub t: u16,
    pub x: u8,
    pub w: bool,
    pub read_buffer: u8,
    pub scanline: i16,
    pub dot: u16,
    pub frame: u64,
    pub nmi_pending: bool,
    pub frame_pending: bool,
    pub last_a12: bool,
}

impl Ppu {
    pub fn new() -> Self {
        Self {
            ciram: vec![0; 4096],
            palette: [0; 32],
            oam: [0xff; 256],
            ppuctrl: 0,
            ppumask: 0,
            status: 0,
            oamaddr: 0,
            v: 0,
            t: 0,
            x: 0,
            w: false,
            read_buffer: 0,
            scanline: 0,
            dot: 0,
            frame: 0,
            nmi_pending: false,
            frame_pending: false,
            last_a12: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn nmi_enable(&self) -> bool { self.ppuctrl & 0x80 != 0 }
    fn rendering_enabled(&self) -> bool { self.ppumask & 0x18 != 0 }
    fn increment(&self) -> u16 { if self.ppuctrl & 0x04 != 0 { 32 } else { 1 } }

    pub fn read_status(&mut self) -> u8 {
        let value = self.status;
        self.status &= !0x80;
        self.w = false;
        value
    }

    pub fn read_oam(&mut self) -> u8 {
        
        self.oam[self.oamaddr as usize]
    }

    pub fn write_oam(&mut self, value: u8) {
        self.oam[self.oamaddr as usize] = value;
        self.oamaddr = self.oamaddr.wrapping_add(1);
    }

    pub fn write_oam_addr(&mut self, value: u8) {
        self.oamaddr = value;
    }

    pub fn write_oam_dma(&mut self, data: &[u8; 256]) {
        let start = self.oamaddr as usize;
        for (i, &byte) in data.iter().enumerate() {
            self.oam[(start + i) & 0xff] = byte;
        }
    }

    pub fn write_ctrl(&mut self, value: u8) {
        self.ppuctrl = value;
        self.t = (self.t & !0x0c00) | (((value as u16) & 3) << 10);
        if self.nmi_enable() && self.status & 0x80 != 0 {
            self.nmi_pending = true;
        }
    }

    pub fn write_mask(&mut self, value: u8) {
        self.ppumask = value;
    }

    pub fn write_scroll(&mut self, value: u8) {
        if !self.w {
            self.t = (self.t & !0x001f) | ((value as u16) >> 3);
            self.x = value & 7;
            self.w = true;
        } else {
            self.t = (self.t & !0x73e0)
                | (((value as u16) & 7) << 12)
                | (((value as u16) >> 3) << 5);
            self.w = false;
        }
    }

    pub fn write_addr(&mut self, value: u8) {
        if !self.w {
            self.t = (self.t & 0x00ff) | (((value as u16) & 0x3f) << 8);
            self.w = true;
        } else {
            self.t = (self.t & 0xff00) | value as u16;
            self.v = self.t;
            self.w = false;
        }
    }

    fn mirror_index(&self, addr: u16, mirroring: Mirroring) -> usize {
        let index = ((addr >> 10) & 3) as usize;
        let table = match mirroring {
            Mirroring::Horizontal => index >> 1,
            Mirroring::Vertical => index & 1,
            Mirroring::OneScreenLow => 0,
            Mirroring::OneScreenHigh => 1,
            Mirroring::FourScreen => index,
        };
        (table & 1) * 0x400 + (addr as usize & 0x3ff)
    }

    fn palette_index(addr: u16) -> usize {
        let mut index = (addr & 0x1f) as usize;
        if index >= 16 && index.is_multiple_of(4) {
            index -= 16;
        }
        index
    }

    pub fn read_vram(&mut self, addr: u16, chr: &mut impl ChrBus, mirroring: Mirroring) -> u8 {
        let addr = addr & 0x3fff;
        match addr {
            0x0000..=0x1fff => {
                let value = chr.read_chr(addr);
                self.last_a12 = addr & 0x1000 != 0;
                chr.clock_a12(self.last_a12);
                value
            }
            0x2000..=0x3eff => {
                let index = self.mirror_index(addr, mirroring);
                self.ciram[index]
            }
            0x3f00..=0x3fff => self.palette[Self::palette_index(addr)],
            _ => 0,
        }
    }

    pub fn write_vram(&mut self, addr: u16, value: u8, chr: &mut impl ChrBus, mirroring: Mirroring) {
        let addr = addr & 0x3fff;
        match addr {
            0x0000..=0x1fff => chr.write_chr(addr, value),
            0x2000..=0x3eff => {
                let index = self.mirror_index(addr, mirroring);
                self.ciram[index] = value;
            }
            0x3f00..=0x3fff => {
                self.palette[Self::palette_index(addr)] = value & 0x3f;
            }
            _ => {}
        }
    }

    pub fn read_data(&mut self, chr: &mut impl ChrBus, mirroring: Mirroring) -> u8 {
        let addr = self.v & 0x3fff;
        let value = self.read_vram(addr, chr, mirroring);
        let result = if addr >= 0x3f00 {
            self.read_buffer = self.read_vram(addr & 0x2fff, chr, mirroring);
            value
        } else {
            let buffered = self.read_buffer;
            self.read_buffer = value;
            buffered
        };
        self.v = self.v.wrapping_add(self.increment()) & 0x7fff;
        result
    }

    pub fn write_data(&mut self, value: u8, chr: &mut impl ChrBus, mirroring: Mirroring) {
        let addr = self.v & 0x3fff;
        self.write_vram(addr, value, chr, mirroring);
        self.v = self.v.wrapping_add(self.increment()) & 0x7fff;
    }

    fn increment_y(&mut self) {
        if self.v & 0x7000 != 0x7000 {
            self.v += 0x1000;
        } else {
            self.v &= !0x7000;
            let mut y = (self.v & 0x03e0) >> 5;
            if y == 29 {
                y = 0;
                self.v ^= 0x0800;
            } else if y == 31 {
                y = 0;
            } else {
                y += 1;
            }
            self.v = (self.v & !0x03e0) | (y << 5);
        }
    }

    fn copy_x(&mut self) {
        self.v = (self.v & !0x041f) | (self.t & 0x041f);
    }

    fn copy_y(&mut self) {
        self.v = (self.v & !0x7be0) | (self.t & 0x7be0);
    }

    fn palette_rgb(&self, index: usize) -> [u8; 3] {
        let value = PALETTE[index & 0x3f];
        [((value >> 16) & 0xff) as u8, ((value >> 8) & 0xff) as u8, (value & 0xff) as u8]
    }

    fn read_nametable(&self, addr: u16, mirroring: Mirroring) -> u8 {
        self.ciram[self.mirror_index(addr, mirroring)]
    }

    fn render_scanline(&mut self, y: usize, chr: &mut impl ChrBus, mirroring: Mirroring, rgb: &mut [u8]) {
        let mut bg_color = [0u8; WIDTH];
        let mut bg_palette_color = [0u8; WIDTH];
        let mut bg_opaque = [false; WIDTH];

        if !self.rendering_enabled() {
            let index = if (self.v & 0x3fff) >= 0x3f00 {
                Self::palette_index(self.v)
            } else {
                0
            };
            let c = self.palette_rgb(self.palette[index] as usize);
            for x in 0..WIDTH {
                let dst = (y * WIDTH + x) * 3;
                rgb[dst..dst + 3].copy_from_slice(&c);
            }
            return;
        }

        let bg_enabled = self.ppumask & 0x08 != 0;
        let sprite_enabled = self.ppumask & 0x10 != 0;
        let bg_left = self.ppumask & 0x02 != 0;
        let sprite_left = self.ppumask & 0x04 != 0;
        let bg_table = if self.ppuctrl & 0x10 != 0 { 0x1000u16 } else { 0 };
        let sprite_table = if self.ppuctrl & 0x08 != 0 { 0x1000u16 } else { 0 };
        let sprite_size = if self.ppuctrl & 0x20 != 0 { 16usize } else { 8 };

        if bg_enabled {
            // The background is a flat 256-pixel row fetched with the loopy
            // `v` state. `self.x` is the fine-X scroll: it shifts the first
            // tile left by 0..7 pixels, and the remaining pixels come from
            // the following tile.
            let fine_x = self.x as usize;
            let mut bg_v = self.v;
            let mut pixels: Vec<(u8, u8, bool)> = Vec::with_capacity(WIDTH + 8);
            // Fetch two extra tiles so fine-X wraparound has data.
            for _ in 0..(WIDTH / 8 + 2) {
                let tile_addr = 0x2000 | (bg_v & 0x0fff);
                let tile = self.read_nametable(tile_addr, mirroring) as u16;
                let attr_addr = 0x23c0 | (bg_v & 0x0c00) | ((bg_v >> 4) & 0x38) | ((bg_v >> 2) & 0x07);
                let attr = self.read_nametable(attr_addr, mirroring);
                let shift = ((bg_v >> 4) & 4) | (bg_v & 2);
                let palette_select = (attr >> shift) & 3;
                let fine_y = (bg_v >> 12) & 7;
                let pattern_addr = bg_table + tile * 16 + fine_y;
                let lo = fetch_chr(chr, pattern_addr);
                let hi = fetch_chr(chr, pattern_addr + 8);
                for bit in 0..8 {
                    let mask = 0x80 >> bit;
                    let color = ((hi & mask != 0) as u8) << 1 | (lo & mask != 0) as u8;
                    pixels.push((palette_select, color, color != 0));
                }
                self.increment_x_from(&mut bg_v);
            }
            for x in 0..WIDTH {
                let idx = x + fine_x;
                let (pal, color, opaque) = pixels[idx];
                bg_color[x] = pal;
                bg_palette_color[x] = color;
                bg_opaque[x] = opaque;
            }
        }

        // Evaluate up to eight sprites on this scanline.
        let mut sprites: [(usize, u8, u8, u8, u8); 8] = [(0, 0, 0, 0, 0); 8];
        let mut sprite_count = 0usize;
        let mut overflow = false;
        if sprite_enabled {
            for i in 0..64 {
                let base = i * 4;
                let sprite_y = self.oam[base] as usize + 1;
                if y < sprite_y || y >= sprite_y + sprite_size {
                    continue;
                }
                if sprite_count == 8 {
                    overflow = true;
                    break;
                }
                let tile = self.oam[base + 1];
                let attr = self.oam[base + 2];
                let x_pos = self.oam[base + 3];
                sprites[sprite_count] = (i, sprite_y as u8, tile, attr, x_pos);
                sprite_count += 1;
            }
        }
        if overflow {
            self.status |= 0x20;
        }

        let mut sprite_pixel = [0u8; WIDTH];
        let mut sprite_palette = [0u8; WIDTH];
        let mut sprite_front = [false; WIDTH];
        let mut sprite_is_zero = [false; WIDTH];

        for &(index, sprite_y, tile, attr, x_pos) in &sprites[..sprite_count] {
            let row = y.wrapping_sub(sprite_y as usize) & (sprite_size - 1);
            let flip_v = attr & 0x80 != 0;
            let flip_h = attr & 0x40 != 0;
            let row = if flip_v { sprite_size - 1 - row } else { row };

            let (pattern_addr, fine_row) = if sprite_size == 16 {
                let bank = (tile & 1) as u16 * 0x1000;
                let tile_num = (tile & 0xfe) as u16 + (row as u16 / 8);
                (bank + tile_num * 16 + (row as u16 % 8), 0)
            } else {
                (sprite_table + tile as u16 * 16 + row as u16, 0)
            };
            let _ = fine_row;
            let lo = fetch_chr(chr, pattern_addr);
            let hi = fetch_chr(chr, pattern_addr + 8);
            for col in 0..8usize {
                let screen_x = x_pos as usize + col;
                if screen_x >= WIDTH {
                    break;
                }
                if screen_x < 8 && !sprite_left {
                    continue;
                }
                let bit = if flip_h { col } else { 7 - col };
                let mask = 1u8 << bit;
                let color = ((hi & mask != 0) as u8) << 1 | (lo & mask != 0) as u8;
                if color == 0 || sprite_pixel[screen_x] != 0 {
                    continue;
                }
                sprite_pixel[screen_x] = color;
                sprite_palette[screen_x] = attr & 3;
                sprite_front[screen_x] = attr & 0x20 == 0;
                sprite_is_zero[screen_x] = index == 0;
            }
        }

        // Sprite 0 hit: opaque sprite 0 pixel over opaque background pixel.
        if sprite_enabled && bg_enabled {
            for x in 0..WIDTH {
                if sprite_is_zero[x] && bg_opaque[x] && x != 255 && !(x < 8 && (!sprite_left || !bg_left)) {
                    self.status |= 0x40;
                    break;
                }
            }
        }

        for x in 0..WIDTH {
            let show_bg = bg_enabled && bg_opaque[x] && (x >= 8 || bg_left);
            let show_sprite = sprite_enabled && sprite_pixel[x] != 0 && (x >= 8 || sprite_left);
            let index = if show_sprite && (!show_bg || sprite_front[x]) {
                0x10 + sprite_palette[x] as usize * 4 + sprite_pixel[x] as usize
            } else if show_bg {
                bg_color[x] as usize * 4 + bg_palette_color[x] as usize
            } else {
                0
            };
            let mut color_index = self.palette[index] as usize;
            if self.ppumask & 1 != 0 {
                color_index &= 0x30;
            }
            let c = self.palette_rgb(color_index);
            let dst = (y * WIDTH + x) * 3;
            rgb[dst..dst + 3].copy_from_slice(&c);
        }
    }

    fn increment_x_from(&self, v: &mut u16) {
        if *v & 0x001f == 31 {
            *v &= !0x001f;
            *v ^= 0x0400;
        } else {
            *v += 1;
        }
    }

    /// Advance the PPU by `dots` PPU cycles. `rgb` is the render target.
    pub fn tick(&mut self, dots: u32, chr: &mut impl ChrBus, mirroring: Mirroring, rgb: &mut [u8]) {
        for _ in 0..dots {
            if self.scanline < 240 && self.dot == 0 {
                self.render_scanline(self.scanline as usize, chr, mirroring, rgb);
            }

            if self.scanline == 241 && self.dot == 1 {
                self.status |= 0x80;
                if self.nmi_enable() {
                    self.nmi_pending = true;
                }
            }
            if self.scanline == 261 && self.dot == 1 {
                self.status &= !0xe0;
            }

            if self.rendering_enabled() {
                if self.scanline < 240 && self.dot == 256 {
                    self.increment_y();
                }
                if self.dot == 257 {
                    self.copy_x();
                }
                if self.scanline == 261 && (280..=304).contains(&self.dot) {
                    self.copy_y();
                }
            }

            self.dot += 1;
            if self.dot > 340 {
                self.dot = 0;
                self.scanline += 1;
                if self.scanline > 261 {
                    self.scanline = 0;
                    self.frame += 1;
                    self.frame_pending = true;
                }
            }
        }
    }

    pub fn take_frame(&mut self) -> Option<Frame> {
        if self.frame_pending {
            self.frame_pending = false;
            Some(Frame::new(self.frame))
        } else {
            None
        }
    }
}

impl Default for Ppu {
    fn default() -> Self { Self::new() }
}

impl Ppu {
    pub fn save(&self, w: &mut crate::state::Writer) {
        w.bytes(&self.ciram);
        w.bytes(&self.palette);
        w.bytes(&self.oam);
        w.u8(self.ppuctrl);
        w.u8(self.ppumask);
        w.u8(self.status);
        w.u8(self.oamaddr);
        w.u16(self.v);
        w.u16(self.t);
        w.u8(self.x);
        w.bool(self.w);
        w.u8(self.read_buffer);
        w.u16(self.scanline as u16);
        w.u16(self.dot);
        w.u64(self.frame);
        w.bool(self.nmi_pending);
        w.bool(self.frame_pending);
        w.bool(self.last_a12);
    }

    pub fn load(&mut self, r: &mut crate::state::Reader) -> Result<(), String> {
        self.ciram = r.bytes(4096)?.to_vec();
        self.palette.copy_from_slice(r.bytes(32)?);
        self.oam.copy_from_slice(r.bytes(256)?);
        self.ppuctrl = r.u8()?;
        self.ppumask = r.u8()?;
        self.status = r.u8()?;
        self.oamaddr = r.u8()?;
        self.v = r.u16()?;
        self.t = r.u16()?;
        self.x = r.u8()?;
        self.w = r.bool()?;
        self.read_buffer = r.u8()?;
        self.scanline = r.u16()? as i16;
        self.dot = r.u16()?;
        self.frame = r.u64()?;
        self.nmi_pending = r.bool()?;
        self.frame_pending = r.bool()?;
        self.last_a12 = r.bool()?;
        Ok(())
    }
}

/// Pattern fetch with the MMC3 A12 line driven from the fetch address.
fn fetch_chr(chr: &mut impl ChrBus, addr: u16) -> u8 {
    chr.clock_a12(addr & 0x1000 != 0);
    chr.read_chr(addr)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frame::HEIGHT;

    struct FakeChr([u8; 0x2000]);
    impl ChrBus for FakeChr {
        fn read_chr(&mut self, addr: u16) -> u8 { self.0[(addr as usize) & 0x1fff] }
        fn write_chr(&mut self, addr: u16, value: u8) { self.0[(addr as usize) & 0x1fff] = value; }
    }

    #[test]
    fn horizontal_mirroring_shares_the_upper_nametables() {
        let ppu = Ppu::new();
        assert_eq!(ppu.mirror_index(0x2000, Mirroring::Horizontal), ppu.mirror_index(0x2400, Mirroring::Horizontal));
        assert_eq!(ppu.mirror_index(0x2800, Mirroring::Horizontal), ppu.mirror_index(0x2c00, Mirroring::Horizontal));
        assert_ne!(ppu.mirror_index(0x2000, Mirroring::Horizontal), ppu.mirror_index(0x2800, Mirroring::Horizontal));
    }

    #[test]
    fn vertical_mirroring_shares_left_right_nametables() {
        let ppu = Ppu::new();
        assert_eq!(ppu.mirror_index(0x2000, Mirroring::Vertical), ppu.mirror_index(0x2800, Mirroring::Vertical));
        assert_eq!(ppu.mirror_index(0x2400, Mirroring::Vertical), ppu.mirror_index(0x2c00, Mirroring::Vertical));
    }

    #[test]
    fn palette_mirrors_backdrop_entries() {
        assert_eq!(Ppu::palette_index(0x3f10), 0);
        assert_eq!(Ppu::palette_index(0x3f14), 4);
        assert_eq!(Ppu::palette_index(0x3f1c), 12);
    }

    #[test]
    fn vblank_sets_status_and_nmi() {
        let mut ppu = Ppu::new();
        ppu.write_ctrl(0x80);
        let mut chr = FakeChr([0; 0x2000]);
        let mut rgb = vec![0; WIDTH * HEIGHT * 3];
        // Advance to scanline 241, dot 1.
        ppu.tick(241 * 341 + 2, &mut chr, Mirroring::Horizontal, &mut rgb);
        assert_eq!(ppu.scanline, 241);
        assert_ne!(ppu.status & 0x80, 0);
        assert!(ppu.nmi_pending);
        assert_eq!(ppu.read_status() & 0x80, 0x80);
        assert_eq!(ppu.status & 0x80, 0);
    }

    #[test]
    fn disabled_rendering_outputs_backdrop() {
        let mut ppu = Ppu::new();
        ppu.palette[0] = 0x0f;
        let mut chr = FakeChr([0; 0x2000]);
        let mut rgb = vec![0; WIDTH * HEIGHT * 3];
        ppu.tick(1, &mut chr, Mirroring::Horizontal, &mut rgb);
        assert_eq!(&rgb[0..3], &Ppu::new().palette_rgb(0x0f));
        assert_eq!(&rgb[0..3], &[0, 0, 0]);
    }
}
