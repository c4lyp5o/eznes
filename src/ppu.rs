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

/// `PALETTE` unpacked to RGB8 at compile time.
const PALETTE_RGB: [[u8; 3]; 64] = {
    let mut out = [[0u8; 3]; 64];
    let mut i = 0;
    while i < 64 {
        let v = PALETTE[i];
        out[i] = [(v >> 16) as u8, (v >> 8) as u8, v as u8];
        i += 1;
    }
    out
};

/// Colour indices (as the PPU renders them) to RGB8, three bytes each.
pub fn indexed_to_rgb(indexed: &[u8], rgb: &mut [u8]) {
    for (px, &i) in rgb.as_chunks_mut::<3>().0.iter_mut().zip(indexed) {
        *px = PALETTE_RGB[(i & 0x3f) as usize];
    }
}

/// RGB8 back to colour indices (for pictures saved as RGB). Colours the
/// palette repeats come back as the first index that has them, which
/// shows the same.
pub fn rgb_to_indexed(rgb: &[u8], indexed: &mut [u8]) {
    for (i, px) in indexed.iter_mut().zip(rgb.as_chunks::<3>().0) {
        *i = PALETTE_RGB.iter().position(|c| c == px).unwrap_or(0x0f) as u8;
    }
}

/// Spreads a pattern byte into eight bytes, leftmost pixel (bit 7) first:
/// byte `i` of `SPREAD[b]` (little-endian) is bit `7 - i` of `b`.
const SPREAD: [u64; 256] = {
    let mut out = [0u64; 256];
    let mut b = 0;
    while b < 256 {
        let mut v = 0u64;
        let mut i = 0;
        while i < 8 {
            v |= (((b >> (7 - i)) & 1) as u64) << (i * 8);
            i += 1;
        }
        out[b] = v;
        b += 1;
    }
    out
};

/// Per-scanline sprite evaluation results for the current OAM: the first
/// eight in-range sprite indices of each visible line and whether a ninth was
/// found. Rebuilt only after OAM or the sprite height changes, instead of
/// scanning all 64 sprites on every line.
/// Sprites per line, by the line they are drawn on (Y + 1). Line 240 is
/// never drawn but is evaluated (during line 239), which can set overflow.
const EVAL_LINES: usize = 241;

#[derive(Clone, Debug)]
struct SpriteLines {
    valid: bool,
    height: usize,
    count: [u8; EVAL_LINES],
    overflow: [bool; EVAL_LINES],
    index: [[u8; 8]; EVAL_LINES],
}

impl SpriteLines {
    fn new() -> Box<Self> {
        Box::new(Self {
            valid: false,
            height: 0,
            count: [0; EVAL_LINES],
            overflow: [false; EVAL_LINES],
            index: [[0; 8]; EVAL_LINES],
        })
    }

    fn rebuild(&mut self, oam: &[u8; 256], height: usize) {
        self.count = [0; EVAL_LINES];
        self.overflow = [false; EVAL_LINES];
        for i in 0..64 {
            let top = oam[i * 4] as usize + 1;
            for line in top..(top + height).min(EVAL_LINES) {
                let n = self.count[line] as usize;
                if n == 8 {
                    self.overflow[line] = true;
                } else {
                    self.index[line][n] = i as u8;
                    self.count[line] += 1;
                }
            }
        }
        self.valid = true;
        self.height = height;
    }
}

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
    /// `nmi_pending` came from a $2000 write: the CPU takes it one
    /// instruction later. Transient, not saved.
    pub nmi_delay: bool,
    /// $2002 was read just before vblank: skip setting it this frame.
    vbl_suppress: bool,
    /// Sprite 0 hit found by the line renderer (which runs at dot 0), as
    /// (scanline, dot): the flag becomes visible once the PPU is past it.
    hit_at: Option<(i16, u16)>,
    /// The I/O "decay register": what reads give for bits the register
    /// does not drive. Each bit falls to 0 when not refreshed for a while;
    /// `io_refreshed` is the frame each bit was last set.
    io_latch: u8,
    io_refreshed: [u64; 8],
    pub frame_pending: bool,
    pub last_a12: bool,
    /// Derived from `oam` and the sprite size; not saved. Writes to `oam`
    /// from outside this module must clear `sprite_lines.valid`.
    sprite_lines: Box<SpriteLines>,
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
            nmi_delay: false,
            vbl_suppress: false,
            hit_at: None,
            io_latch: 0,
            io_refreshed: [0; 8],
            frame_pending: false,
            last_a12: false,
            sprite_lines: SpriteLines::new(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    fn nmi_enable(&self) -> bool { self.ppuctrl & 0x80 != 0 }
    fn rendering_enabled(&self) -> bool { self.ppumask & 0x18 != 0 }
    fn increment(&self) -> u16 { if self.ppuctrl & 0x04 != 0 { 32 } else { 1 } }

    /// A CPU write to any PPU register: it sets the whole decay register.
    pub fn bus_write(&mut self, value: u8) {
        self.io_latch = value;
        self.io_refreshed = [self.frame; 8];
    }

    /// A CPU read of a PPU register whose `driven` bits are `value`: those
    /// bits refresh the decay register, the others read back from it.
    pub fn bus_read(&mut self, value: u8, driven: u8) -> u8 {
        // About 600 ms without a refresh and a bit has decayed.
        const DECAY_FRAMES: u64 = 36;
        for (bit, at) in self.io_refreshed.iter_mut().enumerate() {
            if driven >> bit & 1 == 1 {
                *at = self.frame;
            } else if self.frame.saturating_sub(*at) >= DECAY_FRAMES {
                self.io_latch &= !(1 << bit);
            }
        }
        self.io_latch = (self.io_latch & !driven) | (value & driven);
        self.io_latch
    }

    /// Set the sprite 0 hit flag if the PPU has reached the hit's dot.
    fn resolve_hit(&mut self) {
        if let Some((line, dot)) = self.hit_at
            && (self.scanline > line || (self.scanline == line && self.dot > dot))
        {
            self.status |= 0x40;
            self.hit_at = None;
        }
    }

    pub fn read_status(&mut self) -> u8 {
        self.resolve_hit();
        if self.scanline == 241 {
            match self.dot {
                // One clock before vblank: reads clear, and this frame's
                // flag and NMI never happen.
                1 => self.vbl_suppress = true,
                // Just after: the flag reads set, but the NMI is cancelled.
                2 | 3 => self.nmi_pending = false,
                _ => {}
            }
        }
        let value = self.status;
        self.status &= !0x80;
        self.w = false;
        value
    }

    pub fn read_oam(&mut self) -> u8 {
        let value = self.oam[self.oamaddr as usize];
        // Attribute bytes have no bits 2-4.
        if self.oamaddr & 3 == 2 { value & 0xe3 } else { value }
    }

    pub fn write_oam(&mut self, value: u8) {
        self.oam[self.oamaddr as usize] = value;
        self.sprite_lines.valid = false;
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
        self.sprite_lines.valid = false;
    }

    pub fn write_ctrl(&mut self, value: u8) {
        let was_enabled = self.nmi_enable();
        self.ppuctrl = value;
        self.t = (self.t & !0x0c00) | (((value as u16) & 3) << 10);
        // Turning NMI on during vblank raises it; rewriting the bit while it
        // is already on does not.
        if !was_enabled && self.nmi_enable() && self.status & 0x80 != 0 {
            self.nmi_pending = true;
            self.nmi_delay = true;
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

    /// $2006. The completed address goes out on the PPU bus, so a mapper
    /// watching A12 (MMC3) sees it.
    pub fn write_addr(&mut self, value: u8, chr: &mut impl ChrBus) {
        if !self.w {
            self.t = (self.t & 0x00ff) | (((value as u16) & 0x3f) << 8);
            self.w = true;
        } else {
            self.t = (self.t & 0xff00) | value as u16;
            self.v = self.t;
            self.w = false;
            self.set_a12(chr, self.v & 0x1000 != 0);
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
        // `ciram` has room for four tables; only four-screen carts use 2-3.
        table * 0x400 + (addr as usize & 0x3ff)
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
        self.set_a12(chr, self.v & 0x1000 != 0);
        result
    }

    pub fn write_data(&mut self, value: u8, chr: &mut impl ChrBus, mirroring: Mirroring) {
        let addr = self.v & 0x3fff;
        self.write_vram(addr, value, chr, mirroring);
        self.v = self.v.wrapping_add(self.increment()) & 0x7fff;
        self.set_a12(chr, self.v & 0x1000 != 0);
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

    /// Draw line `y` into `out`: one NES colour index (0-63, the
    /// palette and greyscale already applied) per pixel, `WIDTH` per line.
    /// [`indexed_to_rgb`] turns a frame of them into RGB.
    fn render_scanline(&mut self, y: usize, chr: &mut impl ChrBus, mirroring: Mirroring, out: &mut [u8]) {
        let row = &mut out[y * WIDTH..(y + 1) * WIDTH];

        if !self.rendering_enabled() {
            let index = if (self.v & 0x3fff) >= 0x3f00 {
                Self::palette_index(self.v)
            } else {
                0
            };
            row.fill(self.palette[index] & 0x3f);
            return;
        }

        let bg_enabled = self.ppumask & 0x08 != 0;
        let sprite_enabled = self.ppumask & 0x10 != 0;
        let bg_left = self.ppumask & 0x02 != 0;
        let sprite_left = self.ppumask & 0x04 != 0;
        let bg_table = if self.ppuctrl & 0x10 != 0 { 0x1000u16 } else { 0 };
        let sprite_table = if self.ppuctrl & 0x08 != 0 { 0x1000u16 } else { 0 };
        let sprite_size = if self.ppuctrl & 0x20 != 0 { 16usize } else { 8 };

        // Background palette index per pixel (`palette * 4 + color`); a pixel
        // is opaque when its low two bits are non-zero. 272 = 34 tiles, two
        // more than the screen so fine-X scrolling has data.
        let mut bg_line = [0u8; WIDTH + 16];
        if bg_enabled {
            // The background is a flat row fetched with the loopy `v` state.
            // `self.x` (fine-X) shifts the first tile left by 0..7 pixels.
            let mut bg_v = self.v;
            // CIRAM offset of each of the four nametables under `mirroring`.
            let nt: [usize; 4] = std::array::from_fn(|i| self.mirror_index(0x2000 + i as u16 * 0x400, mirroring));
            let ciram = &self.ciram[..];
            let read_nt = |addr: u16| ciram[nt[(addr as usize >> 10) & 3] + (addr as usize & 0x3ff)];
            for tile_px in bg_line.as_chunks_mut::<8>().0 {
                let tile = read_nt(0x2000 | (bg_v & 0x0fff)) as u16;
                let attr_addr = 0x23c0 | (bg_v & 0x0c00) | ((bg_v >> 4) & 0x38) | ((bg_v >> 2) & 0x07);
                let attr = read_nt(attr_addr);
                let shift = ((bg_v >> 4) & 4) | (bg_v & 2);
                let palette_base = (((attr >> shift) & 3) << 2) as u64;
                let fine_y = (bg_v >> 12) & 7;
                let pattern_addr = bg_table + tile * 16 + fine_y;
                let lo = chr.read_chr(pattern_addr);
                let hi = chr.read_chr(pattern_addr + 8);
                let pixels = SPREAD[lo as usize]
                    | (SPREAD[hi as usize] << 1)
                    | (palette_base * 0x0101_0101_0101_0101);
                *tile_px = pixels.to_le_bytes();
                self.increment_x_from(&mut bg_v);
            }
        }
        let fine_x = self.x as usize;
        let mut bg_line: [u8; WIDTH] = bg_line[fine_x..fine_x + WIDTH].try_into().unwrap();
        // Hidden or transparent background pixels become 0 (the backdrop), so
        // the compositor below only has to test for zero.
        if !bg_left {
            bg_line[..8].fill(0);
        }
        for px in bg_line.iter_mut() {
            if *px & 3 == 0 {
                *px = 0;
            }
        }

        // Evaluate up to eight sprites on this scanline.
        let mut sprites: [(usize, u8, u8, u8, u8); 8] = [(0, 0, 0, 0, 0); 8];
        let mut sprite_count = 0usize;
        // Evaluation (and the overflow flag) runs whenever rendering is on,
        // even with only the background shown.
        if sprite_enabled || bg_enabled {
            if !self.sprite_lines.valid || self.sprite_lines.height != sprite_size {
                self.sprite_lines.rebuild(&self.oam, sprite_size);
            }
            let lines = &self.sprite_lines;
            sprite_count = lines.count[y] as usize;
            for (slot, &i) in sprites.iter_mut().zip(&lines.index[y][..sprite_count]) {
                let base = i as usize * 4;
                let sprite_y = self.oam[base] as usize + 1;
                *slot = (i as usize, sprite_y as u8, self.oam[base + 1], self.oam[base + 2], self.oam[base + 3]);
            }
            if lines.overflow[y] {
                self.status |= 0x20;
            }
            if !sprite_enabled {
                sprite_count = 0;
            }
        }

        // Sprite layer, packed per pixel: bits 0-4 = palette index (0x10 +
        // palette * 4 + color, zero = transparent), bit 6 = behind background,
        // bit 7 = sprite 0.
        const BEHIND: u8 = 0x40;
        const SPRITE0: u8 = 0x80;
        let mut sprite_line = [0u8; WIDTH];
        let mut any_sprite0 = false;
        let mut any_sprite = false;

        for &(index, sprite_y, tile, attr, x_pos) in &sprites[..sprite_count] {
            let row = y.wrapping_sub(sprite_y as usize) & (sprite_size - 1);
            let flip_v = attr & 0x80 != 0;
            let flip_h = attr & 0x40 != 0;
            let row = if flip_v { sprite_size - 1 - row } else { row };

            let pattern_addr = if sprite_size == 16 {
                let bank = (tile & 1) as u16 * 0x1000;
                let tile_num = (tile & 0xfe) as u16 + (row as u16 / 8);
                bank + tile_num * 16 + (row as u16 % 8)
            } else {
                sprite_table + tile as u16 * 16 + row as u16
            };
            let lo = chr.read_chr(pattern_addr);
            let hi = chr.read_chr(pattern_addr + 8);
            if lo | hi == 0 {
                continue;
            }
            let flags = 0x10
                | ((attr & 3) << 2)
                | if attr & 0x20 != 0 { BEHIND } else { 0 }
                | if index == 0 { SPRITE0 } else { 0 };
            for col in 0..8usize {
                let screen_x = x_pos as usize + col;
                if screen_x >= WIDTH {
                    break;
                }
                if screen_x < 8 && !sprite_left {
                    continue;
                }
                let bit = if flip_h { col } else { 7 - col };
                let color = ((hi >> bit) & 1) << 1 | ((lo >> bit) & 1);
                if color == 0 || sprite_line[screen_x] != 0 {
                    continue;
                }
                sprite_line[screen_x] = flags | color;
                any_sprite0 |= index == 0;
                any_sprite = true;
            }
        }

        // Sprite 0 hit: opaque sprite 0 pixel over opaque background pixel.
        if any_sprite0 && bg_enabled {
            let first = if !sprite_left || !bg_left { 8 } else { 0 };
            if self.status & 0x40 == 0
                && self.hit_at.is_none()
                && let Some(x) = (first..WIDTH - 1).find(|&x| sprite_line[x] & SPRITE0 != 0 && bg_line[x] != 0)
            {
                // Pixel x comes out at dot x + 1; the flag is set then.
                self.hit_at = Some((y as i16, x as u16 + 1));
            }
        }

        // This scanline's 32 palette entries, greyscale applied.
        let grey_mask = if self.ppumask & 1 != 0 { 0x30 } else { 0x3f };
        let lut: [u8; 32] = std::array::from_fn(|i| self.palette[i] & grey_mask);

        // `bg_line` is 0 wherever the background is not shown, and
        // `sprite_line` only holds pixels that pass the left-column rule.
        if any_sprite {
            // Palette index per pixel; bitwise, not short-circuit, so this
            // vectorises.
            for (bg, &sp) in bg_line.iter_mut().zip(&sprite_line) {
                let use_sprite = (sp != 0) & ((*bg == 0) | (sp & BEHIND == 0));
                *bg = if use_sprite { sp & 0x1f } else { *bg };
            }
        }
        lookup32(&lut, &bg_line, row);
    }

    fn set_a12(&mut self, chr: &mut impl ChrBus, high: bool) {
        self.last_a12 = high;
        chr.clock_a12(high);
    }

    /// A12 as seen by the cartridge during the sprite pattern fetches of dots
    /// 260-320. The PPU fetches all eight slots every rendered line, using
    /// tile $FF for empty slots, so MMC3 sees one edge per line even when no
    /// sprite is on it. Pattern data itself is read when the line is drawn.
    fn a12_sprite_fetches(&mut self, chr: &mut impl ChrBus) {
        if self.ppuctrl & 0x20 == 0 {
            self.set_a12(chr, self.ppuctrl & 0x08 != 0);
            return;
        }
        // 8x16: each slot's table is bit 0 of its tile, for the next line.
        let next = if self.scanline == 261 { 0 } else { self.scanline as usize + 1 };
        if !self.sprite_lines.valid || self.sprite_lines.height != 16 {
            self.sprite_lines.rebuild(&self.oam, 16);
        }
        let count = if next < 240 { self.sprite_lines.count[next] as usize } else { 0 };
        for slot in 0..8 {
            let tile = if slot < count {
                self.oam[self.sprite_lines.index[next][slot] as usize * 4 + 1]
            } else {
                0xff
            };
            self.set_a12(chr, tile & 1 != 0);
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

    /// Advance the PPU by `dots` PPU cycles. `out` is the render target,
    /// `WIDTH * HEIGHT` colour indices (see `render_scanline`).
    ///
    /// Only a few dots per scanline do anything, so the loop handles the
    /// current dot and then jumps straight to the next dot with an event.
    #[inline(always)]
    pub fn tick(&mut self, dots: u32, chr: &mut impl ChrBus, mirroring: Mirroring, out: &mut [u8]) {
        if dots <= self.quiet_dots() {
            // No event in [dot, dot + dots) and no line wrap.
            self.dot += dots as u16;
            return;
        }
        self.tick_events(dots, chr, mirroring, out);
    }

    /// Run `dots` that [`Ppu::quiet_dots`] says are quiet.
    #[inline(always)]
    pub fn run_quiet(&mut self, dots: u32) {
        debug_assert!(dots <= self.quiet_dots());
        self.dot += dots as u16;
    }

    /// How many dots the PPU can run from here with nothing happening (no
    /// event, no line wrap): mapper-visible state cannot change in them.
    #[inline(always)]
    pub fn quiet_dots(&self) -> u32 {
        // First dot at or after the current one that has an event (dot 0 is
        // one only on visible lines, but treating it as one is harmless).
        // The line wraps when `dot` reaches 341, so 340 is the last dot that
        // can be reached without running the event loop.
        let limit: u32 = match self.dot {
            0 => 0,
            1 => 1,
            2..=4 if self.scanline == 261 => 4,
            2..=256 => 256,
            257 => 257,
            258..=260 => 260,
            d if self.scanline == 261 && d <= 304 => d.max(280) as u32,
            261..=324 => 324,
            // The pre-render line may end a dot early (odd frames).
            _ if self.scanline == 261 => 339,
            _ => 340,
        };
        limit.saturating_sub(self.dot as u32)
    }

    #[inline(never)]
    fn tick_events(&mut self, dots: u32, chr: &mut impl ChrBus, mirroring: Mirroring, out: &mut [u8]) {
        let mut remaining = dots;
        while remaining > 0 {
            if self.scanline < 240 && self.dot == 0 {
                self.render_scanline(self.scanline as usize, chr, mirroring, out);
            } else if self.scanline == 240 && self.dot == 0 {
                // Fetching stops: the PPU bus goes back to showing v.
                self.set_a12(chr, self.v & 0x1000 != 0);
            }
            if self.scanline == 240 && self.dot == 0 && self.rendering_enabled() {
                // Line 240 is evaluated (during 239) though never drawn.
                let size = if self.ppuctrl & 0x20 != 0 { 16 } else { 8 };
                if !self.sprite_lines.valid || self.sprite_lines.height != size {
                    self.sprite_lines.rebuild(&self.oam, size);
                }
                if self.sprite_lines.overflow[240] {
                    self.status |= 0x20;
                }
            }

            if self.dot == 1 {
                if self.scanline == 241 {
                    if !std::mem::take(&mut self.vbl_suppress) {
                        self.status |= 0x80;
                        if self.nmi_enable() {
                            self.nmi_pending = true;
                        }
                    }
                } else if self.scanline == 261 {
                    self.status &= !0xe0;
                    self.hit_at = None;
                }
            }

            if self.rendering_enabled() {
                if self.scanline == 261 && self.dot == 4 {
                    // The pre-render line's first background pattern fetch:
                    // after vblank, A12's first edge when BG is at $1000.
                    self.set_a12(chr, self.ppuctrl & 0x10 != 0);
                }
                if self.scanline < 240 && self.dot == 256 {
                    self.increment_y();
                }
                // Vblank lines (240-260) are idle: no scroll copies there,
                // so VRAM writes in vblank with rendering on land where
                // they are aimed.
                if self.scanline < 240 || self.scanline == 261 {
                    if self.dot == 257 {
                        self.copy_x();
                    } else if self.dot == 260 {
                        // Dots 257-259 fetch nametable bytes (A12 low);
                        // the first sprite pattern fetch drives A12 at 260.
                        self.a12_sprite_fetches(chr);
                    } else if self.dot == 324 {
                        // Background prefetch of the next line's first tiles.
                        self.set_a12(chr, self.ppuctrl & 0x10 != 0);
                    }
                }
                if self.scanline == 261 && (280..=304).contains(&self.dot) {
                    self.copy_y();
                }
            }

            // Next dot on this line that has an event (341 = end of line).
            let next = match self.dot {
                0 => 1,
                1..=3 if self.scanline == 261 => 4,
                1..=255 => 256,
                256 => 257,
                257..=259 => 260,
                d if self.scanline == 261 && d < 304 => (d + 1).max(280),
                d if d < 324 => 324,
                d if self.scanline == 261 && d < 340 => 340,
                _ => 341,
            };
            let step = (next - self.dot).min(remaining.min(341) as u16);
            remaining -= step as u32;
            self.dot += step;
            // With rendering on, odd frames skip the pre-render line's last
            // dot.
            let short = self.scanline == 261 && self.dot == 340 && self.frame & 1 == 1 && self.rendering_enabled();
            if self.dot > 340 || short {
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
        let (line, dot) = self.hit_at.unwrap_or((-1, 0));
        w.u16(line as u16);
        w.u16(dot);
        w.u8(self.io_latch);
    }

    /// Load a state; `v3` is false for format 2, which had no pending hit.
    pub fn load(&mut self, r: &mut crate::state::Reader, v3: bool) -> Result<(), String> {
        self.ciram = r.bytes(4096)?.to_vec();
        self.palette.copy_from_slice(r.bytes(32)?);
        self.oam.copy_from_slice(r.bytes(256)?);
        self.sprite_lines.valid = false;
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
        self.hit_at = None;
        self.io_latch = 0;
        if v3 {
            let line = r.u16()? as i16;
            let dot = r.u16()?;
            if line >= 0 {
                self.hit_at = Some((line, dot));
            }
            self.io_latch = r.u8()?;
        }
        self.io_refreshed = [self.frame; 8];
        Ok(())
    }
}


/// `dst[i] = lut[src[i] & 31]` for a scanline.
fn lookup32(lut: &[u8; 32], src: &[u8; WIDTH], dst: &mut [u8]) {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("ssse3") {
        // SAFETY: SSSE3 is present, checked just above.
        unsafe { lookup32_ssse3(lut, src, dst) };
        return;
    }
    for (out, &v) in dst.iter_mut().zip(src) {
        *out = lut[v as usize & 31];
    }
}

/// [`lookup32`] sixteen pixels at a time: `pshufb` into each half of the
/// table, then pick by bit 4 of the index.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3")]
fn lookup32_ssse3(lut: &[u8; 32], src: &[u8; WIDTH], dst: &mut [u8]) {
    use std::arch::x86_64::*;
    let dst: &mut [u8; WIDTH] = dst.try_into().expect("a scanline");
    // SAFETY: every load and store is 16 bytes inside a 16-byte chunk of
    // `lut`, `src` or `dst`; unaligned access is allowed.
    unsafe {
        let low_half = _mm_loadu_si128(lut.as_ptr() as *const __m128i);
        let high_half = _mm_loadu_si128(lut.as_ptr().add(16) as *const __m128i);
        let nibble = _mm_set1_epi8(15);
        let bit4 = _mm_set1_epi8(16);
        for (s, d) in src.as_chunks::<16>().0.iter().zip(dst.as_chunks_mut::<16>().0) {
            let v = _mm_loadu_si128(s.as_ptr() as *const __m128i);
            let i = _mm_and_si128(v, nibble);
            let high = _mm_cmpeq_epi8(_mm_and_si128(v, bit4), bit4);
            let out = _mm_or_si128(
                _mm_andnot_si128(high, _mm_shuffle_epi8(low_half, i)),
                _mm_and_si128(high, _mm_shuffle_epi8(high_half, i)),
            );
            _mm_storeu_si128(d.as_mut_ptr() as *mut __m128i, out);
        }
    }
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
    fn scanline_lookup_matches_the_table() {
        let lut: [u8; 32] = std::array::from_fn(|i| (i as u8 * 7 + 3) & 0x3f);
        let src: [u8; WIDTH] = std::array::from_fn(|i| (i * 5 % 32) as u8);
        let mut dst = [0u8; WIDTH];
        lookup32(&lut, &src, &mut dst);
        assert!(dst.iter().zip(&src).all(|(&d, &s)| d == lut[s as usize]));
    }

    #[test]
    fn undriven_bits_read_back_the_last_write_until_they_decay() {
        let mut ppu = Ppu::new();
        ppu.bus_write(0xab);
        // A write-only register gives the whole latch.
        assert_eq!(ppu.bus_read(0, 0), 0xab);
        // $2002 drives bits 7-5 only.
        assert_eq!(ppu.bus_read(0x40, 0xe0), 0x4b);
        // Bits not refreshed for about 600 ms fall to 0; driven reads refresh.
        ppu.frame += 40;
        assert_eq!(ppu.bus_read(0xff, 0x0f), 0x0f);
        // OAM attribute bytes have no bits 2-4.
        ppu.write_oam_addr(2);
        ppu.write_oam(0xff);
        ppu.write_oam_addr(2);
        assert_eq!(ppu.read_oam(), 0xe3);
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
        let mut rgb = vec![0; WIDTH * HEIGHT];
        // Advance to scanline 241, dot 1.
        ppu.tick(241 * 341 + 2, &mut chr, Mirroring::Horizontal, &mut rgb);
        assert_eq!(ppu.scanline, 241);
        assert_ne!(ppu.status & 0x80, 0);
        assert!(ppu.nmi_pending);
        assert_eq!(ppu.read_status() & 0x80, 0x80);
        assert_eq!(ppu.status & 0x80, 0);
    }

    #[test]
    fn chunked_ticks_match_dot_by_dot() {
        // Ticking in instruction-sized chunks (fast path and event skipping)
        // must equal ticking one dot at a time, with rendering on.
        let mut chr = FakeChr([0; 0x2000]);
        for (i, b) in chr.0.iter_mut().enumerate() {
            *b = (i * 37 % 251) as u8;
        }
        let mut base = Ppu::new();
        for (i, b) in base.ciram.iter_mut().enumerate() {
            *b = (i * 13) as u8;
        }
        for (i, b) in base.oam.iter_mut().enumerate() {
            *b = (i * 29) as u8;
        }
        for (i, b) in base.palette.iter_mut().enumerate() {
            *b = (i * 5) as u8 & 0x3f;
        }
        base.write_ctrl(0x80 | 0x20 | 0x10);
        base.write_mask(0x1e);
        base.write_scroll(13);
        base.write_scroll(7);

        let mut a = base.clone();
        let mut b = base;
        let mut rgb_a = vec![0; WIDTH * HEIGHT];
        let mut rgb_b = vec![0; WIDTH * HEIGHT];
        let total = 341 * 262 * 2 + 1234;
        let mut done = 0;
        let mut step = 0;
        while done < total {
            let n = [6, 9, 12, 15, 21, 1539][step % 6].min(total - done);
            a.tick(n, &mut chr, Mirroring::Vertical, &mut rgb_a);
            done += n;
            step += 1;
        }
        for _ in 0..total {
            b.tick(1, &mut chr, Mirroring::Vertical, &mut rgb_b);
        }
        assert_eq!((a.scanline, a.dot, a.frame, a.status, a.v), (b.scanline, b.dot, b.frame, b.status, b.v));
        assert!(rgb_a == rgb_b);
    }

    /// Counts A12 rising edges the way MMC3 sees them.
    struct EdgeCounter {
        high: bool,
        rises: u32,
    }
    impl ChrBus for EdgeCounter {
        fn read_chr(&mut self, _addr: u16) -> u8 { 0 }
        fn write_chr(&mut self, _addr: u16, _value: u8) {}
        fn clock_a12(&mut self, high: bool) {
            self.rises += (high && !self.high) as u32;
            self.high = high;
        }
    }

    fn a12_rises_per_frame(ctrl: u8, oam_fill: u8) -> u32 {
        let mut ppu = Ppu::new();
        ppu.oam = [oam_fill; 256];
        ppu.write_ctrl(ctrl);
        ppu.write_mask(0x18);
        let mut chr = EdgeCounter { high: false, rises: 0 };
        let mut rgb = vec![0; WIDTH * HEIGHT];
        ppu.tick(341 * 262, &mut chr, Mirroring::Vertical, &mut rgb); // warm up
        chr.rises = 0;
        ppu.tick(341 * 262, &mut chr, Mirroring::Vertical, &mut rgb);
        chr.rises
    }

    #[test]
    fn mmc3_sees_one_a12_edge_per_rendered_line_without_sprites() {
        // BG $0000, sprites $1000, no sprite on any line (Y = $FF).
        assert_eq!(a12_rises_per_frame(0x08, 0xff), 241);
        // BG $1000, sprites $0000: the edge comes from the dot-324 prefetch,
        // plus one at the pre-render line's first fetch after vblank (when
        // v has A12 low, as here).
        assert_eq!(a12_rises_per_frame(0x10, 0xff), 242);
        // 8x16 sprites, BG $0000: empty slots fetch tile $FF from $1000.
        assert_eq!(a12_rises_per_frame(0x20, 0xff), 241);
        // Both tables at $0000: no edges at all.
        assert_eq!(a12_rises_per_frame(0x00, 0xff), 0);
    }

    #[test]
    fn disabled_rendering_outputs_backdrop() {
        let mut ppu = Ppu::new();
        ppu.palette[0] = 0x0f;
        let mut chr = FakeChr([0; 0x2000]);
        let mut rgb = vec![0; WIDTH * HEIGHT];
        ppu.tick(1, &mut chr, Mirroring::Horizontal, &mut rgb);
        assert_eq!(rgb[0], 0x0f);
        let mut px = [1u8; 3];
        indexed_to_rgb(&rgb[..1], &mut px);
        assert_eq!(px, [0, 0, 0]);
        let mut back = [0u8; 1];
        rgb_to_indexed(&px, &mut back);
        assert_eq!(PALETTE_RGB[back[0] as usize], [0, 0, 0]);
    }
}
