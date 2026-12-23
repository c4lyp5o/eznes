//! The NES machine: CPU bus, RAM mirrors, PPU routing, OAM DMA, controllers.
//!
//! This is the only module that connects hardware blocks. The CPU sees a single
//! 64 KiB address space and the machine translates each region to the right
//! device.

use crate::apu::Apu;
use crate::cartridge::Cartridge;
use crate::cpu::{Bus, Cpu};
use crate::frame::{Frame, HEIGHT, WIDTH};
use crate::ppu::{Mirroring, Ppu};

/// Controller bits, in the order the NES shifts them out (bit 0 first).
pub mod button {
    pub const A: u8 = 0x01;
    pub const B: u8 = 0x02;
    pub const SELECT: u8 = 0x04;
    pub const START: u8 = 0x08;
    pub const UP: u8 = 0x10;
    pub const DOWN: u8 = 0x20;
    pub const LEFT: u8 = 0x40;
    pub const RIGHT: u8 = 0x80;
}

pub struct Machine {
    pub cpu: Cpu,
    pub ppu: Ppu,
    pub apu: Apu,
    pub cart: Cartridge,
    pub ram: [u8; 2048],
    pub controllers: [u8; 2],
    pub controller_shift: [u8; 2],
    pub controller_strobe: bool,
    /// The last finished frame as RGB8. Filled at the end of each frame
    /// unless `rgb_each_frame` is off, then by `refresh_rgb`.
    pub frame_rgb: Vec<u8>,
    /// Fill `frame_rgb` after every frame (the default). A front end that
    /// shows only some frames turns this off and calls `refresh_rgb`.
    pub rgb_each_frame: bool,
    /// The picture as the PPU draws it: one colour index per pixel.
    frame_indexed: Vec<u8>,
    pub frames_run: u64,
    dma_page: Option<u8>,
    dma_offset: u8,
    dma_wait: bool,
    /// Bus accesses so far in the current instruction (one per CPU cycle),
    /// and the PPU dots already run for it: PPU register accesses first
    /// catch the PPU up to the access's cycle. Transient, not saved.
    bus_cycles: u32,
    ppu_dots_run: u32,
    /// CPU cycles of the current instruction the APU has already run.
    apu_cycles_run: u32,
    /// `bus_cycles` at the instruction's last write to $8000+ (0: none).
    prg_write_at: u32,
    mirroring: Mirroring,
    pub sample_clock: f64,
}

impl Machine {
    pub fn new(cart: Cartridge) -> Self {
        let mirroring = cart.mirroring;
        let mut machine = Self {
            cpu: Cpu::new(),
            ppu: Ppu::new(),
            apu: Apu::new(),
            cart,
            ram: [0; 2048],
            controllers: [0; 2],
            controller_shift: [0; 2],
            controller_strobe: false,
            frame_rgb: vec![0; WIDTH * HEIGHT * 3],
            rgb_each_frame: true,
            frame_indexed: vec![0x0f; WIDTH * HEIGHT],
            frames_run: 0,
            dma_page: None,
            dma_offset: 0,
            dma_wait: false,
            bus_cycles: 0,
            ppu_dots_run: 0,
            apu_cycles_run: 0,
            prg_write_at: 0,
            mirroring,
            sample_clock: 0.0,
        };
        machine.reset();
        machine
    }

    pub fn reset(&mut self) {
        self.ram = [0; 2048];
        self.ppu.reset();
        self.apu.reset();
        {
            let mut cpu = std::mem::take(&mut self.cpu);
            let mut bus = MachineBus { machine: self };
            cpu.reset(&mut bus);
            self.cpu = cpu;
        }
        self.controllers = [0; 2];
        self.controller_shift = [0; 2];
        self.controller_strobe = false;
        self.dma_page = None;
        self.dma_offset = 0;
        self.dma_wait = false;
        self.mirroring = self.cart.mirroring;
        self.frame_rgb.fill(0);
        self.frame_indexed.fill(0x0f);
        self.frames_run = 0;
    }

    /// RAM and PRG ROM (nearly every access) inline; the rest out of line.
    #[inline(always)]
    fn cpu_read_byte(&mut self, addr: u16) -> u8 {
        if addr < 0x2000 {
            self.ram[(addr as usize) & 0x07ff]
        } else if addr >= 0x8000 {
            self.cart.read_prg(addr)
        } else {
            self.cpu_read_io(addr)
        }
    }

    #[inline(never)]
    fn cpu_read_io(&mut self, addr: u16) -> u8 {
        match addr {
            0x0000..=0x1fff => self.ram[(addr as usize) & 0x07ff],
            0x2000..=0x3fff => self.ppu_read_register(addr & 7),
            0x4000..=0x4017 => match addr {
                0x4015 => {
                    self.catch_up_apu();
                    let cart = &self.cart;
                    self.apu.read_status(&mut |a| cart.read_prg(a))
                }
                0x4016 => self.read_controller(0),
                0x4017 => self.read_controller(1),
                _ => 0,
            },
            0x4018..=0x401f => 0,
            0x4020..=0x5fff => 0,
            0x6000..=0x7fff => self.cart.read_prg_ram(addr),
            0x8000..=0xffff => self.cart.read_prg(addr),
        }
    }

    #[inline(always)]
    fn cpu_write_byte(&mut self, addr: u16, value: u8) {
        if addr < 0x2000 {
            self.ram[(addr as usize) & 0x07ff] = value;
        } else {
            self.cpu_write_io(addr, value);
        }
    }

    #[inline(never)]
    fn cpu_write_io(&mut self, addr: u16, value: u8) {
        match addr {
            0x0000..=0x1fff => self.ram[(addr as usize) & 0x07ff] = value,
            0x2000..=0x3fff => self.ppu_write_register(addr & 7, value),
            0x4000..=0x4013 | 0x4015 | 0x4017 => {
                self.catch_up_apu();
                let cart = &self.cart;
                self.apu.write(addr, value, &mut |a| cart.read_prg(a));
            }
            0x4014 => {
                self.dma_page = Some(value);
                self.dma_offset = 0;
                self.dma_wait = true;
            }
            0x4016 => {
                let strobe = value & 1 != 0;
                if strobe && !self.controller_strobe {
                    self.controller_shift = self.controllers;
                }
                self.controller_strobe = strobe;
            }
            0x4018..=0x401f => {}
            0x4020..=0xffff => {
                // A bank switch under a playing DMC sample: let the APU fetch
                // what it would have up to now from the old banks first.
                if addr >= 0x8000 && self.apu.dmc_busy() {
                    let cart = &self.cart;
                    self.apu.sync(&mut |a| cart.read_prg(a));
                }
                if addr >= 0x8000 {
                    // MMC1 ignores a write on the cycle after another (the
                    // double write of INC and friends).
                    let back_to_back = self.prg_write_at != 0 && self.bus_cycles == self.prg_write_at + 1;
                    self.prg_write_at = self.bus_cycles;
                    if back_to_back && self.cart.mapper == 1 {
                        return;
                    }
                }
                self.cart.write_prg(addr, value);
                self.mirroring = self.cart.mirroring;
            }
        }
    }

    /// Run the PPU up to the current bus cycle of the instruction, so a
    /// register access sees it as the CPU would at that cycle.
    /// Run the APU through the current bus access (the instruction's
    /// `bus_cycles`-th cycle), as `catch_up_ppu` does for the PPU.
    fn catch_up_apu(&mut self) {
        let target = self.bus_cycles;
        if target > self.apu_cycles_run {
            let cart = &self.cart;
            self.apu.clock((target - self.apu_cycles_run) as u64, &mut |a| cart.read_prg(a));
            self.apu_cycles_run = target;
        }
    }

    fn catch_up_ppu(&mut self) {
        let target = self.bus_cycles * 3;
        if target > self.ppu_dots_run {
            self.ppu.tick(target - self.ppu_dots_run, &mut self.cart, self.mirroring, &mut self.frame_indexed);
            self.ppu_dots_run = target;
        }
    }

    fn ppu_read_register(&mut self, reg: u16) -> u8 {
        self.catch_up_ppu();
        // Bits a register does not drive read back from the PPU's decay
        // register (open bus).
        match reg {
            2 => {
                let v = self.ppu.read_status();
                self.ppu.bus_read(v, 0xe0)
            }
            4 => {
                let v = self.ppu.read_oam();
                self.ppu.bus_read(v, 0xff)
            }
            7 => {
                let palette = self.ppu.v & 0x3fff >= 0x3f00;
                let v = self.ppu.read_data(&mut self.cart, self.mirroring);
                self.ppu.bus_read(v, if palette { 0x3f } else { 0xff })
            }
            _ => self.ppu.bus_read(0, 0),
        }
    }

    fn ppu_write_register(&mut self, reg: u16, value: u8) {
        self.catch_up_ppu();
        self.ppu.bus_write(value);
        match reg {
            0 => self.ppu.write_ctrl(value),
            1 => self.ppu.write_mask(value),
            3 => self.ppu.write_oam_addr(value),
            4 => self.ppu.write_oam(value),
            5 => self.ppu.write_scroll(value),
            6 => self.ppu.write_addr(value, &mut self.cart),
            7 => self.ppu.write_data(value, &mut self.cart, self.mirroring),
            _ => {}
        }
    }

    fn read_controller(&mut self, port: usize) -> u8 {
        if self.controller_strobe {
            return self.controllers[port] & 1;
        }
        let value = self.controller_shift[port] & 1;
        self.controller_shift[port] = (self.controller_shift[port] >> 1) | 0x80;
        value | 0x40
    }

    pub fn set_controller(&mut self, port: usize, state: u8) {
        if port < 2 {
            self.controllers[port] = state;
            self.controller_shift[port] = state;
        }
    }

    /// Advance the PPU and APU by `dots` and update `cpu`'s interrupt lines.
    #[inline(always)]
    fn service_ppu(&mut self, cpu: &mut Cpu, cycles: u32) {
        let dots = (cycles * 3).saturating_sub(self.ppu_dots_run);
        self.ppu_dots_run = 0;
        self.bus_cycles = 0;
        self.prg_write_at = 0;
        // The CPU polls its IRQ line before an instruction's last cycle, so
        // the cartridge's line is sampled there; one raised in the last
        // cycle waits an instruction.
        let cart_irq = if dots <= self.ppu.quiet_dots() {
            // Nothing happens on the PPU side, so the line cannot change.
            self.ppu.run_quiet(dots);
            self.cart.irq_pending()
        } else {
            let last = dots.min(3);
            self.ppu.tick(dots - last, &mut self.cart, self.mirroring, &mut self.frame_indexed);
            let irq = self.cart.irq_pending();
            self.ppu.tick(last, &mut self.cart, self.mirroring, &mut self.frame_indexed);
            irq
        };
        if self.ppu.nmi_pending {
            if self.ppu.nmi_delay {
                // Raised by the instruction's last cycle (a $2000 write):
                // the CPU polled before it, so the NMI waits one more.
                self.ppu.nmi_delay = false;
            } else {
                self.ppu.nmi_pending = false;
                cpu.set_nmi();
            }
        }
        let cart = &self.cart;
        self.apu.clock(cycles.saturating_sub(self.apu_cycles_run) as u64, &mut |a| cart.read_prg(a));
        self.apu_cycles_run = 0;
        cpu.set_irq(self.apu.irq_pending() || cart_irq);
    }

    pub fn step_instruction(&mut self) {
        let mut cpu = self.cpu.clone();
        self.step_cpu(&mut cpu);
        self.cpu = cpu;
    }

    /// One instruction on a CPU held outside `self`, so that the bus can
    /// borrow the machine mutably. Nothing on the bus reads `self.cpu`.
    #[inline(always)]
    fn step_cpu(&mut self, cpu: &mut Cpu) {
        if self.dma_wait {
            self.run_oam_dma(cpu);
        }
        let cycles = cpu.step(&mut MachineBus { machine: self }) as u32;
        self.service_ppu(cpu, cycles);
    }

    #[inline(never)]
    fn run_oam_dma(&mut self, cpu: &mut Cpu) {
        let page = self.dma_page.take().unwrap_or(0);
        self.dma_wait = false;
        let mut data = [0u8; 256];
        for (i, slot) in data.iter_mut().enumerate() {
            *slot = self.cpu_read_byte((page as u16) << 8 | i as u16);
        }
        self.ppu.write_oam_dma(&data);
        // Each byte is one OAM DMA cycle, plus one halt/alignment cycle; the
        // exact CPU stall ranges from 513 to 514 cycles. Use the common 513.
        self.service_ppu(cpu, 513);
    }

    /// Run until the PPU has completed at least one frame. The picture is
    /// left in `frame_rgb` (if `rgb_each_frame`); nothing is copied.
    pub fn step_frame(&mut self) {
        let start_frame = self.ppu.frame;
        let mut guard = 0u64;
        let mut cpu = self.cpu.clone();
        while self.ppu.frame == start_frame && guard < 2_000_000 {
            self.step_cpu(&mut cpu);
            guard += 1;
        }
        self.cpu = cpu;
        self.frames_run += 1;
        if self.rgb_each_frame {
            self.refresh_rgb();
        }
    }

    /// Fill `frame_rgb` from the picture the PPU drew.
    pub fn refresh_rgb(&mut self) {
        crate::ppu::indexed_to_rgb(&self.frame_indexed, &mut self.frame_rgb);
    }

    /// Run until the PPU has completed at least one frame and return a copy
    /// of it.
    pub fn run_frame(&mut self) -> Frame {
        self.step_frame();
        if !self.rgb_each_frame {
            self.refresh_rgb();
        }
        Frame {
            rgb: self.frame_rgb.clone(),
            number: self.ppu.frame,
        }
    }

    pub fn drain_samples(&mut self) -> Vec<i16> {
        let cart = &self.cart;
        self.apu.drain_samples(&mut |a| cart.read_prg(a))
    }

    const STATE_MAGIC: &'static [u8; 8] = b"EZNESST3";
    /// The format before the DMC channel; still loads.
    const STATE_MAGIC_V2: &'static [u8; 8] = b"EZNESST2";
    /// Format 3 without the picture: rewind snapshots, never written out.
    const SNAPSHOT_MAGIC: &'static [u8; 8] = b"EZNESRW3";

    /// Serialize the whole machine for a save slot. The cartridge ROM is not
    /// included (the slot is tied to a ROM by name); mapper state, PRG/CHR RAM
    /// and the CPU/PPU/APU/RAM are.
    /// The whole machine as a save state.
    pub fn save(&self) -> Vec<u8> {
        self.write_state(Self::STATE_MAGIC, true)
    }

    /// The machine without its picture (184 KiB of it), for rewind. It
    /// loads with [`Machine::load`], which then leaves the picture as is.
    pub fn snapshot(&self) -> Vec<u8> {
        self.write_state(Self::SNAPSHOT_MAGIC, false)
    }

    fn write_state(&self, magic: &[u8; 8], with_frame: bool) -> Vec<u8> {
        let mut w = crate::state::Writer::new();
        w.bytes(magic);
        w.u64(self.cart.rom_id);
        self.cpu.save(&mut w);
        self.ppu.save(&mut w);
        self.apu.save(&mut w, &mut |a| self.cart.read_prg(a));
        w.bytes(&self.ram);
        w.bytes(&self.controllers);
        w.bytes(&self.controller_shift);
        w.bool(self.controller_strobe);
        w.u64(self.frames_run);
        w.u8(self.dma_page.unwrap_or(0xff));
        w.u8(self.dma_offset);
        w.bool(self.dma_wait);
        w.u8(self.mirroring as u8);
        w.u64(self.sample_clock.to_bits());
        self.cart.save(&mut w);
        if with_frame {
            w.bytes(&self.frame_indexed);
        }
        w.bytes
    }

    pub fn load(&mut self, data: &[u8]) -> Result<(), String> {
        let mut r = crate::state::Reader::new(data);
        let magic = r.bytes(8)?;
        let snapshot = magic == Self::SNAPSHOT_MAGIC;
        let with_dmc = magic == Self::STATE_MAGIC || snapshot;
        if !with_dmc && magic != Self::STATE_MAGIC_V2 {
            return Err("not an eznes save state for this version (bad magic)".into());
        }
        let rom_id = r.u64()?;
        let ours = self.cart.rom_id;
        if rom_id != ours {
            return Err("state belongs to a different ROM".into());
        }
        self.cpu.load(&mut r, with_dmc)?;
        self.ppu.load(&mut r, with_dmc)?;
        self.apu.load(&mut r, with_dmc)?;
        self.ram.copy_from_slice(r.bytes(2048)?);
        self.controllers.copy_from_slice(r.bytes(2)?);
        self.controller_shift.copy_from_slice(r.bytes(2)?);
        self.controller_strobe = r.bool()?;
        self.frames_run = r.u64()?;
        let dma_page = r.u8()?;
        self.dma_page = (dma_page != 0xff).then_some(dma_page);
        self.dma_offset = r.u8()?;
        self.dma_wait = r.bool()?;
        self.mirroring = match r.u8()? {
            0 => Mirroring::Horizontal,
            1 => Mirroring::Vertical,
            2 => Mirroring::OneScreenLow,
            3 => Mirroring::OneScreenHigh,
            4 => Mirroring::FourScreen,
            other => return Err(format!("state: bad mirroring {other}")),
        };
        self.sample_clock = f64::from_bits(r.u64()?);
        self.cart.load(&mut r, with_dmc)?;
        if snapshot {
        } else if with_dmc {
            self.frame_indexed.copy_from_slice(r.bytes(WIDTH * HEIGHT)?);
            self.refresh_rgb();
        } else {
            // Format 2 kept the picture as RGB.
            self.frame_rgb.copy_from_slice(r.bytes(WIDTH * HEIGHT * 3)?);
            crate::ppu::rgb_to_indexed(&self.frame_rgb, &mut self.frame_indexed);
        }
        r.finish()
    }
}

/// Borrows the machine mutably without aliasing `machine.cpu`.
struct MachineBus<'a> {
    machine: &'a mut Machine,
}

impl Bus for MachineBus<'_> {
    #[inline(always)]
    fn read(&mut self, addr: u16) -> u8 {
        self.machine.bus_cycles += 1;
        self.machine.cpu_read_byte(addr)
    }

    #[inline(always)]
    fn write(&mut self, addr: u16, value: u8) {
        self.machine.bus_cycles += 1;
        self.machine.cpu_write_byte(addr, value);
    }

    fn tick(&mut self, _cycles: u64) {}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nrom() -> Cartridge {
        let mut bytes = vec![0; 16 + 0x4000 + 0x2000];
        bytes[0..4].copy_from_slice(b"NES\x1a");
        bytes[4] = 1;
        bytes[5] = 1;
        bytes[6] = 0;
        bytes[10] = 0;
        Cartridge::from_ines(&bytes).unwrap()
    }

    #[test]
    fn mmc1_ignores_the_second_of_back_to_back_writes() {
        let mut bytes = vec![0; 16 + 0x8000];
        bytes[0..4].copy_from_slice(b"NES\x1a");
        bytes[4] = 2;
        bytes[6] = 0x10; // mapper 1
        let mut machine = Machine::new(Cartridge::from_ines(&bytes).unwrap());
        let mut bus = MachineBus { machine: &mut machine };
        // Control = 0b00010 (vertical), one bit per instruction, each
        // written twice in a row as INC does. Counting the repeats would
        // give 0b01100 (one-screen).
        for bit in [0, 1, 0, 0, 0] {
            bus.read(0x0000);
            bus.write(0x8000, bit);
            bus.write(0x8000, bit);
        }
        assert_eq!(machine.mirroring, Mirroring::Vertical);
    }

    #[test]
    fn ram_mirrors_every_two_kilobytes() {
        let mut machine = Machine::new(nrom());
        machine.cpu_write_byte(0x0000, 0x42);
        assert_eq!(machine.cpu_read_byte(0x0800), 0x42);
        assert_eq!(machine.cpu_read_byte(0x1000), 0x42);
        assert_eq!(machine.cpu_read_byte(0x1800), 0x42);
    }

    #[test]
    fn controller_strobe_latches_and_shifts_buttons() {
        let mut machine = Machine::new(nrom());
        machine.set_controller(0, 0b0000_0101);
        machine.cpu_write_byte(0x4016, 1);
        machine.cpu_write_byte(0x4016, 0);
        assert_eq!(machine.cpu_read_byte(0x4016) & 1, 1);
        assert_eq!(machine.cpu_read_byte(0x4016) & 1, 0);
        assert_eq!(machine.cpu_read_byte(0x4016) & 1, 1);
        assert_eq!(machine.cpu_read_byte(0x4016) & 1, 0);
    }
}
