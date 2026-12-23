//! iNES cartridge images and their mappers: NROM (0), MMC1 (1), UxROM (2),
//! CNROM (3), MMC3 (4), AxROM (7), MMC2 (9), MMC4 (10), Color Dreams (11),
//! BNROM / NINA-001 (34), GxROM (66) and Camerica (71).
//!
//! The cartridge owns PRG/CHR storage and mapper registers. The PPU reaches CHR
//! through [`ChrBus`], so bank switches affect pattern reads immediately.

use crate::ppu::{ChrBus, Mirroring};
use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

const PRG_16K: usize = 16 * 1024;
const PRG_8K: usize = 8 * 1024;
const CHR_4K: usize = 4 * 1024;
const CHR_8K: usize = 8 * 1024;
const PRG_32K: usize = 32 * 1024;

/// The mappers [`Cartridge::from_ines`] accepts.
pub const MAPPERS: [u8; 12] = [0, 1, 2, 3, 4, 7, 9, 10, 11, 34, 66, 71];

/// A NES 2.0 ROM size: `lsb` units with the high nibble `msb`, or, when
/// `msb` is $F, `lsb` as an exponent and multiplier.
fn nes2_rom_size(lsb: u8, msb: u8, unit: usize) -> Result<usize, String> {
    if msb == 0x0f {
        let exponent = (lsb >> 2) as u32;
        let multiplier = (lsb & 3) as usize * 2 + 1;
        1usize
            .checked_shl(exponent)
            .filter(|_| exponent < 30)
            .map(|v| v * multiplier)
            .ok_or_else(|| "NES 2.0 ROM size is too large".into())
    } else {
        Ok(((msb as usize) << 8 | lsb as usize) * unit)
    }
}

#[derive(Clone, Debug)]
pub struct Cartridge {
    pub mapper: u8,
    pub prg_rom: Vec<u8>,
    pub chr_rom: Vec<u8>,
    pub chr_is_ram: bool,
    pub prg_ram: Vec<u8>,
    pub battery: bool,
    pub mirroring: Mirroring,
    prg_ram_enabled: bool,
    prg_ram_write_protected: bool,

    // MMC1 serial interface.
    mmc1_shift: u8,
    mmc1_write_count: u8,
    mmc1_control: u8,
    mmc1_chr0: u8,
    mmc1_chr1: u8,
    mmc1_prg: u8,

    // The PRG and CHR bank registers of the simpler boards: UxROM, CNROM,
    // AxROM, BNROM, GxROM, Color Dreams, Camerica, and MMC2/MMC4's PRG.
    uxrom_prg_bank: u8,
    cnrom_chr_bank: u8,
    /// 4 KiB CHR banks. MMC2/MMC4: $0000 for latch $FD and $FE, then $1000
    /// for $FD and $FE. NINA-001: $0000 and $1000.
    chr4k: [u8; 4],
    /// MMC2/MMC4 latches for $0000 and $1000: 0 = $FD, 1 = $FE.
    chr_latch: [u8; 2],
    /// MMC2 or MMC4: CHR reads may flip a latch.
    has_chr_latch: bool,

    // MMC3 bank and interrupt registers.
    mmc3_select: u8,
    mmc3_banks: [u8; 8],
    mmc3_prg_mode: bool,
    mmc3_chr_mode: bool,
    mmc3_irq_latch: u8,
    mmc3_irq_counter: u8,
    mmc3_irq_reload: bool,
    mmc3_irq_enable: bool,
    mmc3_a12_high: bool,
    irq: bool,
    /// Resolved bank layout: byte offset into `prg_rom` of each 8 KiB CPU
    /// window at $8000/$A000/$C000/$E000, and into `chr_rom` of each 1 KiB
    /// PPU window. Rebuilt whenever a mapper register changes, so reads are a
    /// table lookup instead of a per-access mapper decode.
    prg_map: [usize; 4],
    chr_map: [usize; 8],
    /// FNV-1a of PRG + CHR ROM: lets a save state refuse a foreign ROM.
    pub rom_id: u64,
}

impl Cartridge {
    pub fn from_ines(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() < 16 || bytes[0..4] != *b"NES\x1a" {
            return Err("not an iNES image: missing NES\\x1a header".into());
        }
        // NES 2.0 extends iNES in bytes 8-15; older dumps sometimes have
        // junk there ("DiskDude!"), so their mapper's high nibble is junk.
        let nes2 = bytes[7] & 0x0c == 0x08;
        let junk_tail = !nes2 && bytes[12..16].iter().any(|&b| b != 0);

        let (prg_len, chr_len) = if nes2 {
            (
                nes2_rom_size(bytes[4], bytes[9] & 0x0f, PRG_16K)?,
                nes2_rom_size(bytes[5], bytes[9] >> 4, CHR_8K)?,
            )
        } else {
            (bytes[4] as usize * PRG_16K, bytes[5] as usize * CHR_8K)
        };
        if prg_len == 0 {
            return Err("iNES image has no PRG ROM".into());
        }
        let trainer_len = if bytes[6] & 0x04 != 0 { 512 } else { 0 };
        let prg_start = 16 + trainer_len;
        let expected = prg_start + prg_len + chr_len;
        if bytes.len() < expected {
            return Err(format!(
                "truncated iNES image: need {expected} bytes, got {}",
                bytes.len()
            ));
        }

        let flags6 = bytes[6];
        let flags7 = if junk_tail { 0 } else { bytes[7] };
        let mapper = (flags6 >> 4) as u16 | (flags7 & 0xf0) as u16 | if nes2 { (bytes[8] as u16 & 0x0f) << 8 } else { 0 };
        let Some(mapper) = u8::try_from(mapper).ok().filter(|m| MAPPERS.contains(m)) else {
            return Err(format!("mapper {mapper} is not implemented"));
        };

        let prg_rom = bytes[prg_start..prg_start + prg_len].to_vec();
        let chr_is_ram = chr_len == 0;
        let chr_rom = if chr_is_ram {
            // NES 2.0 states the CHR RAM size (64 << n bytes); iNES means 8 KiB.
            let shift = bytes[11] & 0x0f;
            let ram = if nes2 && shift > 0 { 64usize << shift } else { CHR_8K };
            vec![0; ram.clamp(CHR_8K, 32 * 1024)]
        } else {
            bytes[prg_start + prg_len..expected].to_vec()
        };
        let mirroring = if flags6 & 0x08 != 0 {
            Mirroring::FourScreen
        } else if flags6 & 0x01 != 0 {
            Mirroring::Vertical
        } else {
            Mirroring::Horizontal
        };

        let mut cart = Self {
            mapper,
            prg_rom,
            chr_rom,
            chr_is_ram,
            prg_ram: vec![0; PRG_8K],
            battery: flags6 & 0x02 != 0,
            mirroring,
            prg_ram_enabled: true,
            prg_ram_write_protected: false,
            mmc1_shift: 0x10,
            mmc1_write_count: 0,
            mmc1_control: 0x0c,
            mmc1_chr0: 0,
            mmc1_chr1: 0,
            mmc1_prg: 0,
            uxrom_prg_bank: 0,
            cnrom_chr_bank: 0,
            chr4k: [0; 4],
            chr_latch: [1; 2],
            has_chr_latch: matches!(mapper, 9 | 10),
            mmc3_select: 0,
            mmc3_banks: [0; 8],
            mmc3_prg_mode: false,
            mmc3_chr_mode: false,
            mmc3_irq_latch: 0,
            mmc3_irq_counter: 0,
            mmc3_irq_reload: false,
            mmc3_irq_enable: false,
            mmc3_a12_high: false,
            irq: false,
            prg_map: [0; 4],
            chr_map: [0; 8],
            rom_id: 0,
        };
        cart.rom_id = cart.compute_rom_id();
        cart.apply_mapper_defaults();
        cart.update_maps();
        Ok(cart)
    }

    fn compute_rom_id(&self) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in self.prg_rom.iter().chain(self.chr_rom.iter()) {
            h ^= b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h
    }

    fn apply_mapper_defaults(&mut self) {
        match self.mapper {
            1 => {
                self.mmc1_control = 0x0c;
                self.mmc1_shift = 0x10;
                self.update_mmc1_mirroring();
            }
            4 => {
                // MMC3 starts with the first two 8 KiB PRG slots banked and the
                // last slot fixed. All bank numbers are masked at read time.
                self.mmc3_banks = [0; 8];
            }
            _ => {}
        }
    }

    fn prg_len(&self) -> usize {
        self.prg_rom.len()
    }

    fn chr_len(&self) -> usize {
        self.chr_rom.len().max(1)
    }

    fn wrap_index(index: usize, len: usize) -> usize {
        if len == 0 { 0 } else { index % len }
    }

    #[inline]
    pub fn read_prg(&self, addr: u16) -> u8 {
        if addr < 0x8000 {
            return self.prg_rom[self.prg_index(0)];
        }
        let offset = addr as usize & 0x7fff;
        self.prg_rom[self.prg_map[offset >> 13] + (offset & (PRG_8K - 1))]
    }

    /// Rebuild the bank tables from the mapper registers.
    fn update_maps(&mut self) {
        for slot in 0..4 {
            self.prg_map[slot] = self.prg_index(slot * PRG_8K);
        }
        for slot in 0..8 {
            self.chr_map[slot] = self.chr_index(slot * 0x400);
        }
    }

    /// Mapper decode of a PRG offset from $8000 (already wrapped to the ROM).
    fn prg_index(&self, offset: usize) -> usize {
        let index = match self.mapper {
            0 => {
                if self.prg_len() == PRG_16K {
                    offset & (PRG_16K - 1)
                } else {
                    offset
                }
            }
            1 => self.mmc1_prg_index(offset),
            2 => {
                let banks = (self.prg_len() / PRG_16K).max(1);
                if offset < PRG_16K {
                    Self::wrap_index(self.uxrom_prg_bank as usize * PRG_16K, self.prg_len())
                        + (offset & (PRG_16K - 1))
                } else {
                    (banks - 1) * PRG_16K + (offset - PRG_16K)
                }
            }
            3 => {
                if self.prg_len() == PRG_16K {
                    offset & (PRG_16K - 1)
                } else {
                    offset
                }
            }
            4 => self.mmc3_prg_index(offset),
            // One switchable 32 KiB bank.
            7 | 11 | 34 | 66 => Self::wrap_index(self.uxrom_prg_bank as usize * PRG_32K, self.prg_len()) + offset,
            // 8 KiB switchable at $8000, the last three fixed.
            9 => {
                let banks = (self.prg_len() / PRG_8K).max(1);
                let bank = if offset < PRG_8K {
                    Self::wrap_index(self.uxrom_prg_bank as usize, banks)
                } else {
                    banks.saturating_sub(4 - offset / PRG_8K)
                };
                bank * PRG_8K + offset % PRG_8K
            }
            // 16 KiB switchable at $8000, the last fixed (as UxROM).
            10 | 71 => {
                let banks = (self.prg_len() / PRG_16K).max(1);
                if offset < PRG_16K {
                    Self::wrap_index(self.uxrom_prg_bank as usize * PRG_16K, self.prg_len()) + offset
                } else {
                    (banks - 1) * PRG_16K + (offset - PRG_16K)
                }
            }
            _ => offset,
        };
        Self::wrap_index(index, self.prg_len())
    }

    fn mmc1_prg_index(&self, offset: usize) -> usize {
        let mode = (self.mmc1_control >> 2) & 3;
        let bank_count = (self.prg_len() / PRG_16K).max(1);
        match mode {
            0 | 1 => {
                let bank = (self.mmc1_prg as usize & !1) % bank_count;
                bank * PRG_16K + offset
            }
            2 => {
                if offset < PRG_16K {
                    offset
                } else {
                    Self::wrap_index(self.mmc1_prg as usize, bank_count) * PRG_16K
                        + (offset - PRG_16K)
                }
            }
            _ => {
                if offset < PRG_16K {
                    Self::wrap_index(self.mmc1_prg as usize, bank_count) * PRG_16K + offset
                } else {
                    (bank_count - 1) * PRG_16K + (offset - PRG_16K)
                }
            }
        }
    }

    fn mmc3_prg_index(&self, offset: usize) -> usize {
        let slot = offset / PRG_8K;
        let within = offset % PRG_8K;
        let bank_count = (self.prg_len() / PRG_8K).max(1);
        let last = bank_count - 1;
        let second_last = last.saturating_sub(1);
        let bank = match (slot, self.mmc3_prg_mode) {
            (0, false) => self.mmc3_banks[6] as usize,
            (0, true) => second_last,
            (1, _) => self.mmc3_banks[7] as usize,
            (2, false) => second_last,
            (2, true) => self.mmc3_banks[6] as usize,
            (3, _) => last,
            _ => 0,
        };
        Self::wrap_index(bank, bank_count) * PRG_8K + within
    }

    pub fn write_prg(&mut self, addr: u16, value: u8) {
        match addr {
            0x6000..=0x7fff => {
                if self.prg_ram_enabled && !self.prg_ram_write_protected {
                    let index = (addr as usize - 0x6000) & (PRG_8K - 1);
                    self.prg_ram[index] = value;
                }
                // NINA-001 (mapper 34 with CHR ROM) has its registers here.
                if self.mapper == 34 && !self.chr_is_ram && addr >= 0x7ffd {
                    match addr {
                        0x7ffd => self.uxrom_prg_bank = value & 1,
                        0x7ffe => self.chr4k[0] = value & 0x0f,
                        _ => self.chr4k[1] = value & 0x0f,
                    }
                    self.update_maps();
                }
            }
            0x8000..=0xffff => {
                match self.mapper {
                    1 => self.mmc1_write(addr, value),
                    2 => self.uxrom_prg_bank = value,
                    3 => self.cnrom_chr_bank = value,
                    4 => self.mmc3_write(addr, value),
                    7 => {
                        self.uxrom_prg_bank = value & 0x0f;
                        self.mirroring = if value & 0x10 != 0 { Mirroring::OneScreenHigh } else { Mirroring::OneScreenLow };
                    }
                    9 | 10 => self.mmc2_write(addr, value),
                    11 => {
                        self.uxrom_prg_bank = value & 0x03;
                        self.cnrom_chr_bank = value >> 4;
                    }
                    34 if self.chr_is_ram => self.uxrom_prg_bank = value,
                    66 => {
                        self.uxrom_prg_bank = (value >> 4) & 0x03;
                        self.cnrom_chr_bank = value & 0x03;
                    }
                    71 => match addr {
                        // Fire Hawk's board (BF9097) selects one-screen
                        // mirroring here; the others ignore it.
                        0x9000..=0x9fff => {
                            self.mirroring = if value & 0x10 != 0 { Mirroring::OneScreenHigh } else { Mirroring::OneScreenLow };
                        }
                        0xc000..=0xffff => self.uxrom_prg_bank = value,
                        _ => return,
                    },
                    _ => return,
                }
                self.update_maps();
            }
            _ => {}
        }
    }

    pub fn read_prg_ram(&self, addr: u16) -> u8 {
        if !self.prg_ram_enabled {
            return 0;
        }
        let index = (addr as usize).saturating_sub(0x6000) & (PRG_8K - 1);
        self.prg_ram.get(index).copied().unwrap_or(0)
    }

    fn mmc1_write(&mut self, addr: u16, value: u8) {
        if value & 0x80 != 0 {
            self.mmc1_shift = 0x10;
            self.mmc1_write_count = 0;
            self.mmc1_control |= 0x0c;
            self.update_mmc1_mirroring();
            return;
        }

        self.mmc1_shift = (self.mmc1_shift >> 1) | ((value & 1) << 4);
        self.mmc1_write_count += 1;
        if self.mmc1_write_count < 5 {
            return;
        }

        let complete = self.mmc1_shift;
        self.mmc1_shift = 0x10;
        self.mmc1_write_count = 0;
        match (addr >> 13) & 3 {
            0 => {
                self.mmc1_control = complete & 0x1f;
                self.update_mmc1_mirroring();
            }
            1 => self.mmc1_chr0 = complete,
            2 => self.mmc1_chr1 = complete,
            _ => self.mmc1_prg = complete,
        }
    }

    fn update_mmc1_mirroring(&mut self) {
        self.mirroring = match self.mmc1_control & 3 {
            0 => Mirroring::OneScreenLow,
            1 => Mirroring::OneScreenHigh,
            2 => Mirroring::Vertical,
            _ => Mirroring::Horizontal,
        };
    }

    /// MMC2 and MMC4 registers, by the top four address bits.
    fn mmc2_write(&mut self, addr: u16, value: u8) {
        match addr >> 12 {
            0xa => self.uxrom_prg_bank = value & 0x0f,
            0xb..=0xe => self.chr4k[(addr >> 12) as usize - 0xb] = value & 0x1f,
            0xf => {
                self.mirroring = if value & 1 != 0 { Mirroring::Horizontal } else { Mirroring::Vertical };
            }
            _ => {}
        }
    }

    /// MMC2/MMC4: fetching tile $FD or $FE's pattern flips a CHR latch,
    /// which picks the bank for later fetches. MMC2's $0000 latch reacts
    /// to one address only, its $1000 latch (and both of MMC4's) to a row
    /// of eight.
    #[inline(never)]
    fn chr_latch_read(&mut self, addr: u16) {
        let (half, latch) = match addr {
            0x0fd8 => (0, 0),
            0x0fe8 => (0, 1),
            0x0fd9..=0x0fdf if self.mapper == 10 => (0, 0),
            0x0fe9..=0x0fef if self.mapper == 10 => (0, 1),
            0x1fd8..=0x1fdf => (1, 0),
            0x1fe8..=0x1fef => (1, 1),
            _ => return,
        };
        if self.chr_latch[half] != latch {
            self.chr_latch[half] = latch;
            self.update_maps();
        }
    }

    fn mmc3_write(&mut self, addr: u16, value: u8) {
        match addr {
            0x8000..=0x9fff if addr & 1 == 0 => {
                self.mmc3_select = value;
                self.mmc3_prg_mode = value & 0x40 != 0;
                self.mmc3_chr_mode = value & 0x80 != 0;
            }
            0x8000..=0x9fff => self.mmc3_banks[(self.mmc3_select & 7) as usize] = value,
            0xa000..=0xbfff if addr & 1 == 0 => {
                // Bit 0: 0 = vertical, 1 = horizontal.
                self.mirroring = if value & 1 != 0 { Mirroring::Horizontal } else { Mirroring::Vertical };
            }
            0xa000..=0xbfff => {
                self.prg_ram_enabled = value & 0x80 != 0;
                self.prg_ram_write_protected = value & 0x40 != 0;
            }
            0xc000..=0xdfff if addr & 1 == 0 => self.mmc3_irq_latch = value,
            0xc000..=0xdfff => self.mmc3_irq_reload = true,
            0xe000..=0xffff if addr & 1 == 0 => {
                self.mmc3_irq_enable = false;
                self.irq = false;
            }
            0xe000..=0xffff => self.mmc3_irq_enable = true,
            _ => {}
        }
    }

    #[inline]
    pub fn read_chr(&self, addr: u16) -> u8 {
        let offset = addr as usize & 0x1fff;
        self.chr_rom[self.chr_map[offset >> 10] + (offset & 0x3ff)]
    }

    /// Mapper decode of a CHR offset (already wrapped to CHR storage).
    fn chr_index(&self, offset: usize) -> usize {
        let index = match self.mapper {
            0 | 3 if self.mapper == 0 => offset,
            1 => self.mmc1_chr_index(offset),
            2 => offset, // UxROM boards normally use CHR RAM.
            3 => Self::wrap_index(self.cnrom_chr_bank as usize * CHR_8K + offset, self.chr_len()),
            4 => self.mmc3_chr_index(offset),
            11 | 66 => self.cnrom_chr_bank as usize * CHR_8K + offset,
            9 | 10 => {
                let half = offset / CHR_4K;
                let bank = self.chr4k[half * 2 + self.chr_latch[half] as usize];
                bank as usize * CHR_4K + offset % CHR_4K
            }
            34 if !self.chr_is_ram => self.chr4k[offset / CHR_4K] as usize * CHR_4K + offset % CHR_4K,
            _ => offset,
        };
        Self::wrap_index(index, self.chr_len())
    }

    fn mmc1_chr_index(&self, offset: usize) -> usize {
        if self.mmc1_control & 0x10 == 0 {
            let bank = (self.mmc1_chr0 as usize & !1) % (self.chr_len() / CHR_4K).max(1);
            bank * CHR_4K + offset
        } else if offset < CHR_4K {
            Self::wrap_index(self.mmc1_chr0 as usize, (self.chr_len() / CHR_4K).max(1)) * CHR_4K
                + offset
        } else {
            Self::wrap_index(self.mmc1_chr1 as usize, (self.chr_len() / CHR_4K).max(1)) * CHR_4K
                + (offset - CHR_4K)
        }
    }

    fn mmc3_chr_index(&self, offset: usize) -> usize {
        // Standard MMC3 CHR layout (in 1 KiB units):
        //   $0000/$0400 -> R0 even/odd, $0800/$0c00 -> R1 even/odd,
        //   $1000 -> R2, $1400 -> R3, $1800 -> R4, $1c00 -> R5.
        // CHR mode swaps the two halves.
        let slot = offset / 0x400;
        let within = offset % 0x400;
        let slot = if self.mmc3_chr_mode { slot ^ 4 } else { slot };
        let bank = match slot {
            0 => self.mmc3_banks[0] as usize & !1,
            1 => self.mmc3_banks[0] as usize | 1,
            2 => self.mmc3_banks[1] as usize & !1,
            3 => self.mmc3_banks[1] as usize | 1,
            4 => self.mmc3_banks[2] as usize,
            5 => self.mmc3_banks[3] as usize,
            6 => self.mmc3_banks[4] as usize,
            7 => self.mmc3_banks[5] as usize,
            _ => 0,
        };
        Self::wrap_index(bank * 0x400 + within, self.chr_len())
    }

    pub fn write_chr(&mut self, addr: u16, value: u8) {
        if !self.chr_is_ram {
            return;
        }
        let offset = addr as usize & 0x1fff;
        // CHR RAM boards in this first version use a linear 8 KiB window.
        // Mapper-specific CHR banking for writable CHR is intentionally not
        // silently emulated as ROM.
        let index = if self.mapper == 3 {
            Self::wrap_index(self.cnrom_chr_bank as usize * CHR_8K + offset, self.chr_len())
        } else {
            offset
        };
        if let Some(byte) = self.chr_rom.get_mut(index) {
            *byte = value;
        }
    }

    #[inline]
    pub fn clock_a12(&mut self, high: bool) {
        if self.mapper != 4 {
            return;
        }
        // The scanline counter clocks on a rising edge of PPU A12. A pending
        // reload (or a zero counter) reloads from the latch instead of
        // decrementing; the IRQ is raised when the counter is then zero.
        if high && !self.mmc3_a12_high {
            if self.mmc3_irq_counter == 0 || self.mmc3_irq_reload {
                self.mmc3_irq_counter = self.mmc3_irq_latch;
                self.mmc3_irq_reload = false;
            } else {
                self.mmc3_irq_counter -= 1;
            }
            if self.mmc3_irq_counter == 0 && self.mmc3_irq_enable {
                self.irq = true;
            }
        }
        self.mmc3_a12_high = high;
    }

    pub fn irq_pending(&self) -> bool {
        self.irq
    }

    pub fn clear_irq(&mut self) {
        self.irq = false;
    }

    pub fn load_battery(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        if !self.battery {
            return Ok(());
        }
        let path = path.as_ref();
        match std::fs::read(path) {
            Ok(bytes) => {
                if bytes.len() != self.prg_ram.len() {
                    return Err(format!("battery file has {} bytes, expected {}", bytes.len(), self.prg_ram.len()));
                }
                self.prg_ram.copy_from_slice(&bytes);
                Ok(())
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    pub fn save_battery(&self, path: impl AsRef<Path>) -> Result<(), String> {
        if !self.battery {
            return Ok(());
        }
        let path = path.as_ref();
        std::fs::write(path, &self.prg_ram)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))
    }

    /// Mutable mapper state for save states. PRG/CHR ROM is fixed by the
    /// image, so only writable CHR RAM and PRG RAM are included.
    pub fn save(&self, w: &mut crate::state::Writer) {
        w.bytes(&self.prg_ram);
        w.u8(self.mirroring as u8);
        w.bool(self.chr_is_ram);
        if self.chr_is_ram {
            w.bytes(&self.chr_rom);
        }
        w.bool(self.prg_ram_enabled);
        w.bool(self.prg_ram_write_protected);
        w.u8(self.mmc1_shift);
        w.u8(self.mmc1_write_count);
        w.u8(self.mmc1_control);
        w.u8(self.mmc1_chr0);
        w.u8(self.mmc1_chr1);
        w.u8(self.mmc1_prg);
        w.u8(self.uxrom_prg_bank);
        w.u8(self.cnrom_chr_bank);
        w.u8(self.mmc3_select);
        w.bytes(&self.mmc3_banks);
        w.bool(self.mmc3_prg_mode);
        w.bool(self.mmc3_chr_mode);
        w.u8(self.mmc3_irq_latch);
        w.u8(self.mmc3_irq_counter);
        w.bool(self.mmc3_irq_reload);
        w.bool(self.mmc3_irq_enable);
        w.bool(self.mmc3_a12_high);
        w.bool(self.irq);
        w.bytes(&self.chr4k);
        w.bytes(&self.chr_latch);
    }

    /// Load a state; `v3` is false for format 2, which predates the
    /// 4 KiB CHR registers (and so the mappers that need them).
    pub fn load(&mut self, r: &mut crate::state::Reader, v3: bool) -> Result<(), String> {
        let ram_len = self.prg_ram.len();
        let ram = r.bytes(ram_len)?;
        self.prg_ram.copy_from_slice(ram);
        self.mirroring = match r.u8()? {
            0 => Mirroring::Horizontal,
            1 => Mirroring::Vertical,
            2 => Mirroring::OneScreenLow,
            3 => Mirroring::OneScreenHigh,
            4 => Mirroring::FourScreen,
            other => return Err(format!("state: bad mirroring {other}")),
        };
        let chr_is_ram = r.bool()?;
        if chr_is_ram != self.chr_is_ram {
            return Err("state: cartridge CHR type differs from the loaded ROM".into());
        }
        if self.chr_is_ram {
            let n = self.chr_rom.len();
            let data = r.bytes(n)?;
            self.chr_rom.copy_from_slice(data);
        }
        self.prg_ram_enabled = r.bool()?;
        self.prg_ram_write_protected = r.bool()?;
        self.mmc1_shift = r.u8()?;
        self.mmc1_write_count = r.u8()?;
        self.mmc1_control = r.u8()?;
        self.mmc1_chr0 = r.u8()?;
        self.mmc1_chr1 = r.u8()?;
        self.mmc1_prg = r.u8()?;
        self.uxrom_prg_bank = r.u8()?;
        self.cnrom_chr_bank = r.u8()?;
        self.mmc3_select = r.u8()?;
        self.mmc3_banks.copy_from_slice(r.bytes(8)?);
        self.mmc3_prg_mode = r.bool()?;
        self.mmc3_chr_mode = r.bool()?;
        self.mmc3_irq_latch = r.u8()?;
        self.mmc3_irq_counter = r.u8()?;
        self.mmc3_irq_reload = r.bool()?;
        self.mmc3_irq_enable = r.bool()?;
        self.mmc3_a12_high = r.bool()?;
        self.irq = r.bool()?;
        if v3 {
            self.chr4k.copy_from_slice(r.bytes(4)?);
            let latch = r.bytes(2)?;
            if latch.iter().any(|&l| l > 1) {
                return Err("state: bad CHR latch".into());
            }
            self.chr_latch.copy_from_slice(latch);
        }
        self.update_maps();
        Ok(())
    }
}

impl ChrBus for Cartridge {
    #[inline]
    fn read_chr(&mut self, addr: u16) -> u8 {
        let value = Cartridge::read_chr(self, addr);
        // Tiles $FD/$FE sit at $xFD0-$xFEF, inside $xFC0-$xFFF.
        if self.has_chr_latch && addr & 0x0fc0 == 0x0fc0 {
            self.chr_latch_read(addr);
        }
        value
    }

    #[inline]
    fn write_chr(&mut self, addr: u16, value: u8) {
        Cartridge::write_chr(self, addr, value);
    }

    #[inline]
    fn clock_a12(&mut self, high: bool) {
        Cartridge::clock_a12(self, high);
    }
}

impl ChrBus for Rc<RefCell<Cartridge>> {
    fn read_chr(&mut self, addr: u16) -> u8 {
        self.borrow_mut().read_chr(addr)
    }

    fn write_chr(&mut self, addr: u16, value: u8) {
        self.borrow_mut().write_chr(addr, value);
    }

    fn clock_a12(&mut self, high: bool) {
        self.borrow_mut().clock_a12(high);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(mapper: u8, prg_banks: usize, chr_banks: usize) -> Vec<u8> {
        let mut bytes = vec![0; 16 + prg_banks * PRG_16K + chr_banks * CHR_8K];
        bytes[0..4].copy_from_slice(b"NES\x1a");
        bytes[4] = prg_banks as u8;
        bytes[5] = chr_banks as u8;
        bytes[6] = mapper << 4;
        bytes[7] = mapper & 0xf0;
        for (i, byte) in bytes[16..16 + prg_banks * PRG_16K].iter_mut().enumerate() {
            *byte = (i / PRG_16K) as u8;
        }
        bytes
    }

    #[test]
    fn bank_tables_match_the_mapper_decode() {
        let mut seed = 0x2545_f491_4f6c_dd1du64;
        let mut rand = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        for (mapper, prg, chr) in [
            (0, 1, 1), (0, 2, 1), (1, 8, 4), (1, 16, 0), (2, 8, 0), (3, 2, 4), (4, 16, 16), (4, 8, 1),
            (7, 8, 0), (9, 8, 16), (10, 8, 8), (11, 4, 4), (34, 8, 0), (34, 4, 2), (66, 4, 4), (71, 8, 0),
        ] {
            let mut cart = Cartridge::from_ines(&image(mapper, prg, chr)).unwrap();
            for _ in 0..500 {
                let r = rand();
                cart.write_prg(0x8000 | (r as u16 & 0x7fff), (r >> 16) as u8);
                for addr in (0x8000..=0xffffu32).step_by(0x3ff) {
                    let offset = addr as usize - 0x8000;
                    assert_eq!(cart.read_prg(addr as u16), cart.prg_rom[cart.prg_index(offset)], "mapper {mapper} prg {addr:#x}");
                }
                for addr in (0..0x2000u16).step_by(0x7f) {
                    assert_eq!(cart.read_chr(addr), cart.chr_rom[cart.chr_index(addr as usize)], "mapper {mapper} chr {addr:#x}");
                }
            }
        }
    }

    #[test]
    fn mmc1_prg_mode_2_fixes_the_first_bank_at_8000() {
        let mut cart = Cartridge::from_ines(&image(1, 4, 1)).unwrap();
        // Control = 0b01000 (PRG mode 2), then PRG bank 2.
        for bit in [0, 0, 0, 1, 0] {
            cart.write_prg(0x8000, bit);
        }
        for bit in [0, 1, 0, 0, 0] {
            cart.write_prg(0xe000, bit);
        }
        // Each byte of bank 0 must be addressable, not just its first.
        cart.prg_rom[0x1234] = 0x77;
        assert_eq!(cart.read_prg(0x9234), 0x77);
        assert_eq!(cart.read_prg(0xbfff), 0);
        assert_eq!(cart.read_prg(0xc000), 2);
    }

    #[test]
    fn nrom_mirrors_a_16k_prg_image() {
        let cart = Cartridge::from_ines(&image(0, 1, 1)).unwrap();
        assert_eq!(cart.read_prg(0x8000), cart.read_prg(0xc000));
        assert_eq!(cart.read_prg(0x8001), 0);
    }

    #[test]
    fn uxrom_switches_the_lower_bank_and_fixes_the_last() {
        let mut cart = Cartridge::from_ines(&image(2, 4, 0)).unwrap();
        cart.write_prg(0x8000, 2);
        assert_eq!(cart.read_prg(0x8000), 2);
        assert_eq!(cart.read_prg(0xc000), 3);
    }

    #[test]
    fn mmc1_uses_five_serial_bits() {
        let mut cart = Cartridge::from_ines(&image(1, 4, 1)).unwrap();
        // PRG mode 3, bank 2, sent least-significant bit first.
        for bit in [0, 1, 0, 0, 1] {
            cart.write_prg(0xe000, bit);
        }
        assert_eq!(cart.mmc1_prg, 0b10010);
        assert_eq!(cart.read_prg(0xc000), 3);
    }

    #[test]
    fn mmc3_maps_chr_banks_in_two_halves() {
        let mut cart = Cartridge::from_ines(&image(4, 2, 8)).unwrap();
        for (i, b) in cart.chr_rom.iter_mut().enumerate().take(8 * CHR_8K) {
            *b = (i / 0x400) as u8;
        }
        // SELECT=0, then write R0=2 (2 KiB at $0000 -> banks 2,3).
        cart.write_prg(0x8000, 0);
        cart.write_prg(0x8001, 2);
        assert_eq!(cart.read_chr(0x0000), 2);
        assert_eq!(cart.read_chr(0x0400), 3);
        // R2=5 -> 1 KiB at $1000.
        cart.write_prg(0x8000, 2);
        cart.write_prg(0x8001, 5);
        assert_eq!(cart.read_chr(0x1000), 5);
        // CHR mode swaps the halves: R2 (bank 5) now at $0000, R0 (bank 2) at $1000.
        cart.write_prg(0x8000, 0x80);
        assert_eq!(cart.read_chr(0x0000), 5);
        assert_eq!(cart.read_chr(0x1000), 2);
    }

    #[test]
    fn mmc3_irq_clocks_on_a12_rising_edge() {
        let mut cart = Cartridge::from_ines(&image(4, 2, 8)).unwrap();
        cart.write_prg(0xc000, 1); // IRQ latch = 1
        cart.write_prg(0xc001, 0); // reload
        cart.write_prg(0xe001, 1); // enable
        assert!(!cart.irq_pending());
        cart.clock_a12(true); // rising edge: reload -> counter 1, no IRQ yet
        assert!(!cart.irq_pending());
        cart.clock_a12(true); // still high: not an edge
        assert!(!cart.irq_pending());
        cart.clock_a12(false);
        cart.clock_a12(true); // next edge: 1 -> 0, IRQ
        assert!(cart.irq_pending());
    }

    /// A cart whose every PRG byte is its 8 KiB bank number and every CHR
    /// byte its 1 KiB bank number.
    fn numbered(mapper: u8, prg_banks: usize, chr_banks: usize) -> Cartridge {
        let mut bytes = image(mapper, prg_banks, chr_banks);
        for (i, b) in bytes[16..16 + prg_banks * PRG_16K].iter_mut().enumerate() {
            *b = (i / PRG_8K) as u8;
        }
        for (i, b) in bytes[16 + prg_banks * PRG_16K..].iter_mut().enumerate() {
            *b = (i / 0x400) as u8;
        }
        Cartridge::from_ines(&bytes).unwrap()
    }

    #[test]
    fn axrom_switches_32k_and_one_screen_mirroring() {
        let mut cart = numbered(7, 8, 0);
        cart.write_prg(0x8000, 0x12);
        assert_eq!(cart.read_prg(0x8000), 8);
        assert_eq!(cart.read_prg(0xe000), 11);
        assert_eq!(cart.mirroring, Mirroring::OneScreenHigh);
        cart.write_prg(0x8000, 0x00);
        assert_eq!(cart.mirroring, Mirroring::OneScreenLow);
    }

    #[test]
    fn gxrom_and_color_dreams_switch_prg_and_chr() {
        let mut cart = numbered(66, 8, 4);
        cart.write_prg(0x8000, 0x21);
        assert_eq!(cart.read_prg(0x8000), 8);
        assert_eq!(cart.read_chr(0x0000), 8);
        let mut cart = numbered(11, 8, 4);
        cart.write_prg(0x8000, 0x31);
        assert_eq!(cart.read_prg(0xa000), 5);
        assert_eq!(cart.read_chr(0x1c00), 31);
    }

    #[test]
    fn camerica_and_mmc4_switch_16k_with_the_last_fixed() {
        for mapper in [71, 10] {
            let mut cart = numbered(mapper, 8, if mapper == 10 { 4 } else { 0 });
            let reg = if mapper == 71 { 0xc000 } else { 0xa000 };
            cart.write_prg(reg, 3);
            assert_eq!(cart.read_prg(0x8000), 6, "mapper {mapper}");
            assert_eq!(cart.read_prg(0xc000), 14, "mapper {mapper}");
        }
    }

    #[test]
    fn bnrom_and_nina_001() {
        let mut cart = numbered(34, 8, 0);
        cart.write_prg(0x8000, 2);
        assert_eq!(cart.read_prg(0x8000), 8);
        let mut cart = numbered(34, 4, 2);
        cart.write_prg(0x7ffd, 1);
        cart.write_prg(0x7ffe, 2);
        cart.write_prg(0x7fff, 3);
        assert_eq!(cart.read_prg(0x8000), 4);
        assert_eq!(cart.read_chr(0x0000), 8);
        assert_eq!(cart.read_chr(0x1000), 12);
    }

    #[test]
    fn mmc2_latches_on_tiles_fd_and_fe() {
        let mut cart = numbered(9, 8, 16);
        cart.write_prg(0xa000, 5);
        assert_eq!(cart.read_prg(0x8000), 5);
        assert_eq!(cart.read_prg(0xa000), 13, "last three 8 KiB banks fixed");
        // $0000: bank 1 for $FD, 2 for $FE; $1000: 3 and 4.
        for (addr, bank) in [(0xb000, 1), (0xc000, 2), (0xd000, 3), (0xe000, 4)] {
            cart.write_prg(addr, bank);
        }
        // Latches start at $FE.
        assert_eq!(ChrBus::read_chr(&mut cart, 0x0000), 8);
        assert_eq!(ChrBus::read_chr(&mut cart, 0x1000), 16);
        // MMC2's $0000 latch reacts to $0FD8 only; the read itself still
        // comes from the old bank.
        ChrBus::read_chr(&mut cart, 0x0fd9);
        assert_eq!(ChrBus::read_chr(&mut cart, 0x0000), 8);
        assert_eq!(ChrBus::read_chr(&mut cart, 0x0fd8), 8 + 3);
        assert_eq!(ChrBus::read_chr(&mut cart, 0x0000), 4);
        ChrBus::read_chr(&mut cart, 0x1fdd);
        assert_eq!(ChrBus::read_chr(&mut cart, 0x1000), 12);
        cart.write_prg(0xf000, 1);
        assert_eq!(cart.mirroring, Mirroring::Horizontal);
    }

    #[test]
    fn reads_nes2_headers_and_ignores_junk_tails() {
        // NES 2.0: mapper 7 with the high mapper nibble in byte 8 zero.
        let mut bytes = image(7, 2, 0);
        bytes[7] |= 0x08;
        let cart = Cartridge::from_ines(&bytes).unwrap();
        assert_eq!((cart.mapper, cart.prg_rom.len()), (7, 2 * PRG_16K));
        // Mapper 263 does not fit.
        bytes[8] = 0x01;
        assert!(Cartridge::from_ines(&bytes).is_err());
        // Exponent form: 2^15 * 1 = 32 KiB.
        assert_eq!(nes2_rom_size(15 << 2, 0x0f, PRG_16K), Ok(PRG_32K));
        // iNES with "DiskDude!" in bytes 7-15: mapper 2, not $42.
        let mut bytes = image(2, 2, 0);
        bytes[7..16].copy_from_slice(b"DiskDude!");
        assert_eq!(Cartridge::from_ines(&bytes).unwrap().mapper, 2);
    }

    #[test]
    fn rejects_unknown_mapper() {
        let mut bytes = image(15, 1, 1);
        bytes[6] = 15 << 4;
        bytes[7] = 0;
        assert!(Cartridge::from_ines(&bytes).is_err());
    }
}
