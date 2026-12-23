//! NMOS 6502 (the NES 2A03's CPU core, with decimal mode disabled).
//!
//! The CPU is bus-agnostic: [`Bus`] supplies memory and accepts cycle counts.
//! Keeping that boundary small makes the instruction tests independent of PPU
//! and mapper timing.

pub trait Bus {
    fn read(&mut self, addr: u16) -> u8;
    fn write(&mut self, addr: u16, value: u8);
    fn tick(&mut self, cycles: u64);
}

#[derive(Clone, Debug)]
pub struct Cpu {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub p: u8,
    pub pc: u16,
    nmi_pending: bool,
    irq_line: bool,
    /// The I flag as the last instruction polled it, before its final
    /// cycle: CLI, SEI and PLP change I too late for their own poll, so an
    /// IRQ waits (or still gets in) for one more instruction.
    polled_i: bool,
    pub last_cycles: u8,
}

const CARRY: u8 = 0x01;
const ZERO: u8 = 0x02;
const INTERRUPT_DISABLE: u8 = 0x04;
const DECIMAL: u8 = 0x08;
const BREAK: u8 = 0x10;
const UNUSED: u8 = 0x20;
const OVERFLOW: u8 = 0x40;
const NEGATIVE: u8 = 0x80;

/// Base cycle count of each opcode (NMOS 6502). Page-crossing reads and
/// taken branches add their extra cycles on top.
#[rustfmt::skip]
const CYCLES: [u8; 256] = [
    7, 6, 2, 8, 3, 3, 5, 5, 3, 2, 2, 2, 4, 4, 6, 6, // 0x00
    2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7, // 0x10
    6, 6, 2, 8, 3, 3, 5, 5, 4, 2, 2, 2, 4, 4, 6, 6, // 0x20
    2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7, // 0x30
    6, 6, 2, 8, 3, 3, 5, 5, 3, 2, 2, 2, 3, 4, 6, 6, // 0x40
    2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7, // 0x50
    6, 6, 2, 8, 3, 3, 5, 5, 4, 2, 2, 2, 5, 4, 6, 6, // 0x60
    2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7, // 0x70
    2, 6, 2, 6, 3, 3, 3, 3, 2, 2, 2, 2, 4, 4, 4, 4, // 0x80
    2, 6, 2, 6, 4, 4, 4, 4, 2, 5, 2, 5, 5, 5, 5, 5, // 0x90
    2, 6, 2, 6, 3, 3, 3, 3, 2, 2, 2, 2, 4, 4, 4, 4, // 0xa0
    2, 5, 2, 5, 4, 4, 4, 4, 2, 4, 2, 4, 4, 4, 4, 4, // 0xb0
    2, 6, 2, 8, 3, 3, 5, 5, 2, 2, 2, 2, 4, 4, 6, 6, // 0xc0
    2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7, // 0xd0
    2, 6, 2, 8, 3, 3, 5, 5, 2, 2, 2, 2, 4, 4, 6, 6, // 0xe0
    2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7, // 0xf0
];

impl Cpu {
    pub fn new() -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xfd,
            p: UNUSED | INTERRUPT_DISABLE,
            pc: 0,
            nmi_pending: false,
            irq_line: false,
            polled_i: true,
            last_cycles: 0,
        }
    }

    pub fn reset(&mut self, bus: &mut impl Bus) {
        self.a = 0;
        self.x = 0;
        self.y = 0;
        self.sp = 0xfd;
        self.p = UNUSED | INTERRUPT_DISABLE;
        self.nmi_pending = false;
        self.irq_line = false;
        self.polled_i = true;
        self.pc = self.read16(bus, 0xfffc);
        self.last_cycles = 7;
    }

    pub fn set_nmi(&mut self) {
        self.nmi_pending = true;
    }

    pub fn set_irq(&mut self, line: bool) {
        self.irq_line = line;
    }

    pub fn flag(&self, bit: u8) -> bool {
        self.p & bit != 0
    }

    fn set_flag(&mut self, bit: u8, value: bool) {
        if value {
            self.p |= bit;
        } else {
            self.p &= !bit;
        }
    }

    fn set_nz(&mut self, value: u8) {
        self.set_flag(ZERO, value == 0);
        self.set_flag(NEGATIVE, value & 0x80 != 0);
    }

    fn read16(&mut self, bus: &mut impl Bus, addr: u16) -> u16 {
        let lo = bus.read(addr) as u16;
        let hi = bus.read(addr.wrapping_add(1)) as u16;
        lo | (hi << 8)
    }

    fn read16_zero_page(&mut self, bus: &mut impl Bus, addr: u8) -> u16 {
        let lo = bus.read(addr as u16) as u16;
        let hi = bus.read(addr.wrapping_add(1) as u16) as u16;
        lo | (hi << 8)
    }

    fn push(&mut self, bus: &mut impl Bus, value: u8) {
        bus.write(0x0100 | self.sp as u16, value);
        self.sp = self.sp.wrapping_sub(1);
    }

    fn pop(&mut self, bus: &mut impl Bus) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        bus.read(0x0100 | self.sp as u16)
    }

    fn addr_zp(&mut self, bus: &mut impl Bus) -> u16 {
        let a = bus.read(self.pc) as u16;
        self.pc = self.pc.wrapping_add(1);
        a
    }

    fn addr_zpx(&mut self, bus: &mut impl Bus) -> u16 {
        (self.addr_zp(bus) + self.x as u16) & 0xff
    }

    fn addr_zpy(&mut self, bus: &mut impl Bus) -> u16 {
        (self.addr_zp(bus) + self.y as u16) & 0xff
    }

    fn addr_abs(&mut self, bus: &mut impl Bus) -> u16 {
        let lo = bus.read(self.pc) as u16;
        let hi = bus.read(self.pc.wrapping_add(1)) as u16;
        self.pc = self.pc.wrapping_add(2);
        lo | (hi << 8)
    }

    /// `base + index` for a read: crossing a page costs a cycle, spent
    /// reading the address before its high byte was carried (a dummy read
    /// that I/O registers notice).
    fn indexed_read(bus: &mut impl Bus, base: u16, index: u8) -> (u16, bool) {
        let addr = base.wrapping_add(index as u16);
        let crossed = (base & 0xff00) != (addr & 0xff00);
        if crossed {
            bus.read((base & 0xff00) | (addr & 0x00ff));
        }
        (addr, crossed)
    }

    /// `base + index` for a write or read-modify-write: the dummy read of
    /// the uncarried address always happens.
    fn indexed_write(bus: &mut impl Bus, base: u16, index: u8) -> u16 {
        let addr = base.wrapping_add(index as u16);
        bus.read((base & 0xff00) | (addr & 0x00ff));
        addr
    }

    /// The read of a read-modify-write, and the unmodified value it writes
    /// back on the next cycle while it works out the new one.
    fn rmw_read(bus: &mut impl Bus, addr: u16) -> u8 {
        let v = bus.read(addr);
        bus.write(addr, v);
        v
    }

    fn addr_abx(&mut self, bus: &mut impl Bus) -> (u16, bool) {
        let base = self.addr_abs(bus);
        Self::indexed_read(bus, base, self.x)
    }

    fn addr_aby(&mut self, bus: &mut impl Bus) -> (u16, bool) {
        let base = self.addr_abs(bus);
        Self::indexed_read(bus, base, self.y)
    }

    fn addr_indx(&mut self, bus: &mut impl Bus) -> u16 {
        let zp = self.addr_zp(bus).wrapping_add(self.x as u16) & 0xff;
        self.read16_zero_page(bus, zp as u8)
    }

    /// The (zp),Y pointer, before Y is added.
    fn indy_base(&mut self, bus: &mut impl Bus) -> u16 {
        let zp = self.addr_zp(bus) as u8;
        self.read16_zero_page(bus, zp)
    }

    fn addr_indy(&mut self, bus: &mut impl Bus) -> (u16, bool) {
        let base = self.indy_base(bus);
        Self::indexed_read(bus, base, self.y)
    }

    fn branch(&mut self, _bus: &mut impl Bus, offset: i8, condition: bool) -> u8 {
        let old_pc = self.pc;
        let target = old_pc.wrapping_add(offset as u16);
        if condition {
            self.pc = target;
            if (old_pc & 0xff00) != (target & 0xff00) { 2 } else { 1 }
        } else {
            0
        }
    }

    fn adc(&mut self, value: u8) {
        let carry = self.flag(CARRY) as u16;
        let sum = self.a as u16 + value as u16 + carry;
        let result = sum as u8;
        self.set_flag(CARRY, sum > 0xff);
        self.set_flag(OVERFLOW, (!(self.a ^ value) & (self.a ^ result) & 0x80) != 0);
        self.a = result;
        self.set_nz(result);
    }

    fn sbc(&mut self, value: u8) {
        self.adc(!value);
    }

    fn compare(&mut self, register: u8, value: u8) {
        let result = register.wrapping_sub(value);
        self.set_flag(CARRY, register >= value);
        self.set_nz(result);
    }

    /// Execute one instruction and return the number of CPU cycles consumed.
    pub fn step(&mut self, bus: &mut impl Bus) -> u8 {
        // Interrupts are taken between instructions. NMI has priority over IRQ.
        if self.nmi_pending {
            self.nmi_pending = false;
            self.push(bus, (self.pc >> 8) as u8);
            self.push(bus, self.pc as u8);
            self.push(bus, (self.p & !BREAK) | UNUSED);
            self.set_flag(INTERRUPT_DISABLE, true);
            self.polled_i = true;
            self.pc = self.read16(bus, 0xfffa);
            self.last_cycles = 7;
            bus.tick(7);
            return 7;
        }
        if self.irq_line && !self.polled_i {
            self.push(bus, (self.pc >> 8) as u8);
            self.push(bus, self.pc as u8);
            self.push(bus, (self.p & !BREAK) | UNUSED);
            self.set_flag(INTERRUPT_DISABLE, true);
            self.polled_i = true;
            self.pc = self.read16(bus, 0xfffe);
            self.last_cycles = 7;
            bus.tick(7);
            return 7;
        }

        let opcode = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        let i_before = self.p & INTERRUPT_DISABLE != 0;
        let cycles = self.execute(opcode, bus);
        // CLI, SEI, PLP: the poll saw I as it was.
        self.polled_i = if matches!(opcode, 0x58 | 0x78 | 0x28) { i_before } else { self.p & INTERRUPT_DISABLE != 0 };
        self.last_cycles = cycles;
        bus.tick(cycles as u64);
        cycles
    }

    fn execute(&mut self, opcode: u8, bus: &mut impl Bus) -> u8 {
        use Opcode::*;
        let op = Opcode::decode(opcode);
        match op {
            Brk => {
                self.pc = self.pc.wrapping_add(1);
                self.push(bus, (self.pc >> 8) as u8);
                self.push(bus, self.pc as u8);
                self.push(bus, self.p | BREAK | UNUSED);
                self.set_flag(INTERRUPT_DISABLE, true);
                self.pc = self.read16(bus, 0xfffe); // BRK/IRQ vector, not reset
                7
            }
            Nop => 2,
            NopDash => { self.pc = self.pc.wrapping_add(1); 2 }
            NopAbs => {
                self.pc = self.pc.wrapping_add(2);
                4
            }
            NopAbsX => {
                let (_, crossed) = self.addr_abx(bus);
                4 + crossed as u8
            }
            NopZp => {
                self.pc = self.pc.wrapping_add(1);
                3
            }
            NopZpX => {
                self.pc = self.pc.wrapping_add(1);
                4
            }
            Lda => {
                let (v, extra) = match opcode {
                    0xa9 => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0xa5 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0xb5 => { let a = self.addr_zpx(bus); (bus.read(a), 0) },
                    0xad => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    0xbd => { let (a, c) = self.addr_abx(bus); (bus.read(a), c as u8) }
                    0xb9 => { let (a, c) = self.addr_aby(bus); (bus.read(a), c as u8) }
                    0xa1 => { let a = self.addr_indx(bus); (bus.read(a), 0) },
                    0xb1 => { let (a, c) = self.addr_indy(bus); (bus.read(a), c as u8) }
                    _ => unreachable!(),
                };
                self.a = v;
                self.set_nz(v);
                CYCLES[opcode as usize] + extra
            }
            Ldx => {
                let (v, extra) = match opcode {
                    0xa2 => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0xa6 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0xb6 => { let a = self.addr_zpy(bus); (bus.read(a), 0) },
                    0xae => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    0xbe => { let (a, c) = self.addr_aby(bus); (bus.read(a), c as u8) }
                    _ => unreachable!(),
                };
                self.x = v;
                self.set_nz(v);
                CYCLES[opcode as usize] + extra
            }
            Ldy => {
                let (v, extra) = match opcode {
                    0xa0 => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0xa4 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0xb4 => { let a = self.addr_zpx(bus); (bus.read(a), 0) },
                    0xac => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    0xbc => { let (a, c) = self.addr_abx(bus); (bus.read(a), c as u8) }
                    _ => unreachable!(),
                };
                self.y = v;
                self.set_nz(v);
                CYCLES[opcode as usize] + extra
            }
            Sta => {
                match opcode {
                    0x85 => { let a = self.addr_zp(bus); bus.write(a, self.a); }
                    0x95 => { let a = self.addr_zpx(bus); bus.write(a, self.a); }
                    0x8d => { let a = self.addr_abs(bus); bus.write(a, self.a); }
                    0x9d => { let b = self.addr_abs(bus); let a = Self::indexed_write(bus, b, self.x); bus.write(a, self.a); }
                    0x99 => { let b = self.addr_abs(bus); let a = Self::indexed_write(bus, b, self.y); bus.write(a, self.a); }
                    0x81 => { let a = self.addr_indx(bus); bus.write(a, self.a); }
                    0x91 => { let b = self.indy_base(bus); let a = Self::indexed_write(bus, b, self.y); bus.write(a, self.a); }
                    _ => unreachable!(),
                }
                // Stores always take the indexed worst case; no page-cross extra.
                CYCLES[opcode as usize]
            }
            Stx => {
                match opcode {
                    0x86 => { let a = self.addr_zp(bus); bus.write(a, self.x); }
                    0x96 => { let a = self.addr_zpy(bus); bus.write(a, self.x); }
                    0x8e => { let a = self.addr_abs(bus); bus.write(a, self.x); }
                    _ => unreachable!(),
                }
                CYCLES[opcode as usize]
            }
            Sty => {
                match opcode {
                    0x84 => { let a = self.addr_zp(bus); bus.write(a, self.y); }
                    0x94 => { let a = self.addr_zpx(bus); bus.write(a, self.y); }
                    0x8c => { let a = self.addr_abs(bus); bus.write(a, self.y); }
                    _ => unreachable!(),
                }
                CYCLES[opcode as usize]
            }
            Adc => {
                let (v, extra) = match opcode {
                    0x69 => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0x65 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0x75 => { let a = self.addr_zpx(bus); (bus.read(a), 0) },
                    0x6d => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    0x7d => { let (a, c) = self.addr_abx(bus); (bus.read(a), c as u8) }
                    0x79 => { let (a, c) = self.addr_aby(bus); (bus.read(a), c as u8) }
                    0x61 => { let a = self.addr_indx(bus); (bus.read(a), 0) },
                    0x71 => { let (a, c) = self.addr_indy(bus); (bus.read(a), c as u8) }
                    _ => unreachable!(),
                };
                self.adc(v);
                CYCLES[opcode as usize] + extra
            }
            Sbc => {
                let (v, extra) = match opcode {
                    0xe9 | 0xeb => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0xe5 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0xf5 => { let a = self.addr_zpx(bus); (bus.read(a), 0) },
                    0xed => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    0xfd => { let (a, c) = self.addr_abx(bus); (bus.read(a), c as u8) }
                    0xf9 => { let (a, c) = self.addr_aby(bus); (bus.read(a), c as u8) }
                    0xe1 => { let a = self.addr_indx(bus); (bus.read(a), 0) },
                    0xf1 => { let (a, c) = self.addr_indy(bus); (bus.read(a), c as u8) }
                    _ => unreachable!(),
                };
                self.sbc(v);
                CYCLES[opcode as usize] + extra
            }
            And => {
                let (v, extra) = self.read_group(opcode, bus);
                self.a &= v;
                self.set_nz(self.a);
                CYCLES[opcode as usize] + extra
            }
            Ora => {
                let (v, extra) = self.read_group(opcode, bus);
                self.a |= v;
                self.set_nz(self.a);
                CYCLES[opcode as usize] + extra
            }
            Eor => {
                let (v, extra) = self.read_group(opcode, bus);
                self.a ^= v;
                self.set_nz(self.a);
                CYCLES[opcode as usize] + extra
            }
            Cmp => {
                let (v, extra) = self.read_group(opcode, bus);
                self.compare(self.a, v);
                CYCLES[opcode as usize] + extra
            }
            Cpx => {
                let (v, extra) = match opcode {
                    0xe0 => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0xe4 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0xec => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    _ => unreachable!(),
                };
                self.compare(self.x, v);
                CYCLES[opcode as usize] + extra
            }
            Cpy => {
                let (v, extra) = match opcode {
                    0xc0 => { let v = bus.read(self.pc); self.pc = self.pc.wrapping_add(1); (v, 0) },
                    0xc4 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
                    0xcc => { let a = self.addr_abs(bus); (bus.read(a), 0) },
                    _ => unreachable!(),
                };
                self.compare(self.y, v);
                CYCLES[opcode as usize] + extra
            }
            Bit => {
                let (v, base) = match opcode {
                    0x24 => { let a = self.addr_zp(bus); (bus.read(a), 3) },
                    0x2c => { let a = self.addr_abs(bus); (bus.read(a), 4) },
                    _ => unreachable!(),
                };
                self.set_flag(ZERO, self.a & v == 0);
                self.set_flag(NEGATIVE, v & 0x80 != 0);
                self.set_flag(OVERFLOW, v & 0x40 != 0);
                base
            }
            Asl => {
                if opcode == 0x0a {
                    self.set_flag(CARRY, self.a & 0x80 != 0);
                    self.a <<= 1;
                    self.set_nz(self.a);
                    2
                } else {
                    let a = self.rmw_addr(opcode, bus);
                    let v = Self::rmw_read(bus, a);
                    self.set_flag(CARRY, v & 0x80 != 0);
                    let r = v << 1;
                    bus.write(a, r);
                    self.set_nz(r);
                    CYCLES[opcode as usize]
                }
            }
            Lsr => {
                if opcode == 0x4a {
                    self.set_flag(CARRY, self.a & 1 != 0);
                    self.a >>= 1;
                    self.set_nz(self.a);
                    2
                } else {
                    let a = self.rmw_addr(opcode, bus);
                    let v = Self::rmw_read(bus, a);
                    self.set_flag(CARRY, v & 1 != 0);
                    let r = v >> 1;
                    bus.write(a, r);
                    self.set_nz(r);
                    CYCLES[opcode as usize]
                }
            }
            Rol => {
                if opcode == 0x2a {
                    let c = self.flag(CARRY) as u8;
                    self.set_flag(CARRY, self.a & 0x80 != 0);
                    self.a = (self.a << 1) | c;
                    self.set_nz(self.a);
                    2
                } else {
                    let a = self.rmw_addr(opcode, bus);
                    let v = Self::rmw_read(bus, a);
                    let c = self.flag(CARRY) as u8;
                    self.set_flag(CARRY, v & 0x80 != 0);
                    let r = (v << 1) | c;
                    bus.write(a, r);
                    self.set_nz(r);
                    CYCLES[opcode as usize]
                }
            }
            Ror => {
                if opcode == 0x6a {
                    let c = (self.flag(CARRY) as u8) << 7;
                    self.set_flag(CARRY, self.a & 1 != 0);
                    self.a = (self.a >> 1) | c;
                    self.set_nz(self.a);
                    2
                } else {
                    let a = self.rmw_addr(opcode, bus);
                    let v = Self::rmw_read(bus, a);
                    let c = (self.flag(CARRY) as u8) << 7;
                    self.set_flag(CARRY, v & 1 != 0);
                    let r = (v >> 1) | c;
                    bus.write(a, r);
                    self.set_nz(r);
                    CYCLES[opcode as usize]
                }
            }
            Inc => {
                let a = self.rmw_addr(opcode, bus);
                let r = Self::rmw_read(bus, a).wrapping_add(1);
                bus.write(a, r);
                self.set_nz(r);
                CYCLES[opcode as usize]
            }
            Dec => {
                let a = self.rmw_addr(opcode, bus);
                let r = Self::rmw_read(bus, a).wrapping_sub(1);
                bus.write(a, r);
                self.set_nz(r);
                CYCLES[opcode as usize]
            }
            Inx => { self.x = self.x.wrapping_add(1); self.set_nz(self.x); 2 }
            Iny => { self.y = self.y.wrapping_add(1); self.set_nz(self.y); 2 }
            Dex => { self.x = self.x.wrapping_sub(1); self.set_nz(self.x); 2 }
            Dey => { self.y = self.y.wrapping_sub(1); self.set_nz(self.y); 2 }
            Tax => { self.x = self.a; self.set_nz(self.x); 2 }
            Tay => { self.y = self.a; self.set_nz(self.y); 2 }
            Txa => { self.a = self.x; self.set_nz(self.a); 2 }
            Tya => { self.a = self.y; self.set_nz(self.a); 2 }
            Tsx => { self.x = self.sp; self.set_nz(self.x); 2 }
            Txs => { self.sp = self.x; 2 }
            Pha => { self.push(bus, self.a); 3 }
            Php => { self.push(bus, self.p | BREAK | UNUSED); 3 }
            Pla => { self.a = self.pop(bus); self.set_nz(self.a); 4 }
            Plp => {
                self.p = (self.pop(bus) & !BREAK) | UNUSED;
                4
            }
            Jmp => {
                let target = self.addr_abs(bus);
                self.pc = target;
                3
            }
            JmpInd => {
                let ptr = self.addr_abs(bus);
                let lo = bus.read(ptr) as u16;
                // NMOS bug: the high byte is read from the same page.
                let hi = bus.read((ptr & 0xff00) | (ptr.wrapping_add(1) & 0x00ff)) as u16;
                self.pc = lo | (hi << 8);
                5
            }
            Jsr => {
                let target = self.addr_abs(bus);
                let ret = self.pc.wrapping_sub(1);
                self.push(bus, (ret >> 8) as u8);
                self.push(bus, ret as u8);
                self.pc = target;
                6
            }
            Rts => {
                let lo = self.pop(bus) as u16;
                let hi = self.pop(bus) as u16;
                self.pc = (lo | (hi << 8)).wrapping_add(1);
                6
            }
            Rti => {
                self.p = (self.pop(bus) & !BREAK) | UNUSED;
                let lo = self.pop(bus) as u16;
                let hi = self.pop(bus) as u16;
                self.pc = lo | (hi << 8);
                6
            }
            Bpl => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, !self.flag(NEGATIVE)) }
            Bmi => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, self.flag(NEGATIVE)) }
            Bvc => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, !self.flag(OVERFLOW)) }
            Bvs => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, self.flag(OVERFLOW)) }
            Bcc => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, !self.flag(CARRY)) }
            Bcs => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, self.flag(CARRY)) }
            Bne => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, !self.flag(ZERO)) }
            Beq => { let o = bus.read(self.pc) as i8; self.pc = self.pc.wrapping_add(1); 2 + self.branch(bus, o, self.flag(ZERO)) }
            Clc => { self.set_flag(CARRY, false); 2 }
            Sec => { self.set_flag(CARRY, true); 2 }
            Cli => { self.set_flag(INTERRUPT_DISABLE, false); 2 }
            Sei => { self.set_flag(INTERRUPT_DISABLE, true); 2 }
            Clv => { self.set_flag(OVERFLOW, false); 2 }
            Cld => { self.set_flag(DECIMAL, false); 2 }
            Sed => { self.set_flag(DECIMAL, true); 2 }

            // Unofficial NMOS opcodes. The read-modify-write pairs do the
            // memory operation, then the ALU operation on A with the result.
            Slo => {
                let a = self.combo_addr(opcode, bus);
                let v = Self::rmw_read(bus, a);
                self.set_flag(CARRY, v & 0x80 != 0);
                let r = v << 1;
                bus.write(a, r);
                self.a |= r;
                self.set_nz(self.a);
                CYCLES[opcode as usize]
            }
            Rla => {
                let a = self.combo_addr(opcode, bus);
                let v = Self::rmw_read(bus, a);
                let c = self.flag(CARRY) as u8;
                self.set_flag(CARRY, v & 0x80 != 0);
                let r = (v << 1) | c;
                bus.write(a, r);
                self.a &= r;
                self.set_nz(self.a);
                CYCLES[opcode as usize]
            }
            Sre => {
                let a = self.combo_addr(opcode, bus);
                let v = Self::rmw_read(bus, a);
                self.set_flag(CARRY, v & 1 != 0);
                let r = v >> 1;
                bus.write(a, r);
                self.a ^= r;
                self.set_nz(self.a);
                CYCLES[opcode as usize]
            }
            Rra => {
                let a = self.combo_addr(opcode, bus);
                let v = Self::rmw_read(bus, a);
                let c = (self.flag(CARRY) as u8) << 7;
                self.set_flag(CARRY, v & 1 != 0);
                let r = (v >> 1) | c;
                bus.write(a, r);
                self.adc(r);
                CYCLES[opcode as usize]
            }
            Dcp => {
                let a = self.combo_addr(opcode, bus);
                let r = Self::rmw_read(bus, a).wrapping_sub(1);
                bus.write(a, r);
                self.compare(self.a, r);
                CYCLES[opcode as usize]
            }
            Isb => {
                let a = self.combo_addr(opcode, bus);
                let r = Self::rmw_read(bus, a).wrapping_add(1);
                bus.write(a, r);
                self.sbc(r);
                CYCLES[opcode as usize]
            }
            Lax => {
                let (v, extra) = match opcode {
                    0xa7 => { let a = self.addr_zp(bus); (bus.read(a), 0) }
                    0xb7 => { let a = self.addr_zpy(bus); (bus.read(a), 0) }
                    0xaf => { let a = self.addr_abs(bus); (bus.read(a), 0) }
                    0xbf => { let (a, c) = self.addr_aby(bus); (bus.read(a), c as u8) }
                    0xa3 => { let a = self.addr_indx(bus); (bus.read(a), 0) }
                    0xb3 => { let (a, c) = self.addr_indy(bus); (bus.read(a), c as u8) }
                    _ => unreachable!(),
                };
                self.a = v;
                self.x = v;
                self.set_nz(v);
                CYCLES[opcode as usize] + extra
            }
            Sax => {
                let a = match opcode {
                    0x87 => self.addr_zp(bus),
                    0x97 => self.addr_zpy(bus),
                    0x8f => self.addr_abs(bus),
                    0x83 => self.addr_indx(bus),
                    _ => unreachable!(),
                };
                bus.write(a, self.a & self.x);
                CYCLES[opcode as usize]
            }
            Anc => {
                let v = self.immediate(bus);
                self.a &= v;
                self.set_nz(self.a);
                self.set_flag(CARRY, self.a & 0x80 != 0);
                2
            }
            Alr => {
                let v = self.immediate(bus);
                let t = self.a & v;
                self.set_flag(CARRY, t & 1 != 0);
                self.a = t >> 1;
                self.set_nz(self.a);
                2
            }
            Arr => {
                let v = self.immediate(bus);
                let t = self.a & v;
                self.a = (t >> 1) | ((self.flag(CARRY) as u8) << 7);
                self.set_nz(self.a);
                self.set_flag(CARRY, self.a & 0x40 != 0);
                self.set_flag(OVERFLOW, ((self.a >> 6) ^ (self.a >> 5)) & 1 != 0);
                2
            }
            Axs => {
                let v = self.immediate(bus);
                let t = self.a & self.x;
                self.set_flag(CARRY, t >= v);
                self.x = t.wrapping_sub(v);
                self.set_nz(self.x);
                2
            }
            Las => {
                let (a, c) = self.addr_aby(bus);
                let v = bus.read(a) & self.sp;
                self.a = v;
                self.x = v;
                self.sp = v;
                self.set_nz(v);
                4 + c as u8
            }
            // Unstable stores: the value is ANDed with the target's high
            // byte + 1, and a page cross replaces that high byte with it.
            Shy => {
                let base = self.addr_abs(bus);
                self.unstable_store(bus, base, self.x, self.y);
                5
            }
            Shx => {
                let base = self.addr_abs(bus);
                self.unstable_store(bus, base, self.y, self.x);
                5
            }
            Sha => {
                let base = if opcode == 0x93 {
                    let zp = self.addr_zp(bus) as u8;
                    self.read16_zero_page(bus, zp)
                } else {
                    self.addr_abs(bus)
                };
                self.unstable_store(bus, base, self.y, self.a & self.x);
                CYCLES[opcode as usize]
            }
            Tas => {
                let base = self.addr_abs(bus);
                self.sp = self.a & self.x;
                self.unstable_store(bus, base, self.y, self.sp);
                5
            }
            Xaa => {
                let v = self.immediate(bus);
                self.a = (self.a | 0xee) & self.x & v;
                self.set_nz(self.a);
                2
            }
            Lxa => {
                // Unstable; A = X = operand matches most chips (and
                // blargg's instr_test).
                let v = self.immediate(bus);
                self.a = v;
                self.x = self.a;
                self.set_nz(self.a);
                2
            }
            Jam => {
                // The real CPU locks up until reset; stay on this opcode.
                self.pc = self.pc.wrapping_sub(1);
                2
            }
        }
    }

    fn immediate(&mut self, bus: &mut impl Bus) -> u8 {
        let v = bus.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    /// Address for the unofficial read-modify-write combinations (SLO, RLA,
    /// SRE, RRA, DCP, ISB): their seven addressing modes by column.
    fn combo_addr(&mut self, opcode: u8, bus: &mut impl Bus) -> u16 {
        match opcode & 0x1f {
            0x03 => self.addr_indx(bus),
            0x13 => {
                let b = self.indy_base(bus);
                Self::indexed_write(bus, b, self.y)
            }
            0x07 => self.addr_zp(bus),
            0x17 => self.addr_zpx(bus),
            0x0f => self.addr_abs(bus),
            0x1f => {
                let b = self.addr_abs(bus);
                Self::indexed_write(bus, b, self.x)
            }
            0x1b => {
                let b = self.addr_abs(bus);
                Self::indexed_write(bus, b, self.y)
            }
            _ => unreachable!("not a combined RMW opcode: {opcode:#04x}"),
        }
    }

    /// SHY/SHX/SHA/TAS: store `value & (high byte of base + 1)` at base +
    /// `index`; on a page cross the stored value also becomes the high byte.
    fn unstable_store(&mut self, bus: &mut impl Bus, base: u16, index: u8, value: u8) {
        let addr = Self::indexed_write(bus, base, index);
        let v = value & ((base >> 8) as u8).wrapping_add(1);
        let addr = if (base ^ addr) & 0xff00 != 0 { (addr & 0x00ff) | ((v as u16) << 8) } else { addr };
        bus.write(addr, v);
    }

    /// The read-operand group (LDA/AND/ORA/EOR/CMP/SBC share addressing).
    fn read_group(&mut self, opcode: u8, bus: &mut impl Bus) -> (u8, u8) {
        match opcode & 0x1f {
            0x09 => {
                let v = bus.read(self.pc);
                self.pc = self.pc.wrapping_add(1);
                (v, 0)
            }
            0x05 => { let a = self.addr_zp(bus); (bus.read(a), 0) },
            0x15 => { let a = self.addr_zpx(bus); (bus.read(a), 0) },
            0x0d => { let a = self.addr_abs(bus); (bus.read(a), 0) },
            0x1d => {
                let (a, c) = self.addr_abx(bus);
                (bus.read(a), c as u8)
            }
            0x19 => {
                let (a, c) = self.addr_aby(bus);
                (bus.read(a), c as u8)
            }
            0x01 => { let a = self.addr_indx(bus); (bus.read(a), 0) },
            0x11 => {
                let (a, c) = self.addr_indy(bus);
                (bus.read(a), c as u8)
            }
            _ => unreachable!("not a read-group opcode: {opcode:#04x}"),
        }
    }

    fn rmw_addr(&mut self, opcode: u8, bus: &mut impl Bus) -> u16 {
        match opcode & 0x1f {
            0x06 => self.addr_zp(bus),
            0x16 => self.addr_zpx(bus),
            0x0e => self.addr_abs(bus),
            0x1e => {
                let b = self.addr_abs(bus);
                Self::indexed_write(bus, b, self.x)
            }
            _ => unreachable!("not a RMW opcode: {opcode:#04x}"),
        }
    }
}

impl Default for Cpu {
    fn default() -> Self { Self::new() }
}

impl Cpu {
    pub fn save(&self, w: &mut crate::state::Writer) {
        w.u8(self.a);
        w.u8(self.x);
        w.u8(self.y);
        w.u8(self.sp);
        w.u8(self.p);
        w.u16(self.pc);
        w.bool(self.nmi_pending);
        w.bool(self.irq_line);
        w.u8(self.last_cycles);
        w.bool(self.polled_i);
    }

    /// Load a state; `v3` is false for format 2, which had no `polled_i`.
    pub fn load(&mut self, r: &mut crate::state::Reader, v3: bool) -> Result<(), String> {
        self.a = r.u8()?;
        self.x = r.u8()?;
        self.y = r.u8()?;
        self.sp = r.u8()?;
        self.p = r.u8()?;
        self.pc = r.u16()?;
        self.nmi_pending = r.bool()?;
        self.irq_line = r.bool()?;
        self.last_cycles = r.u8()?;
        self.polled_i = if v3 { r.bool()? } else { self.p & INTERRUPT_DISABLE != 0 };
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Opcode {
    Brk, Nop, NopDash, NopAbs, NopAbsX, NopZp, NopZpX,
    Lda, Ldx, Ldy, Sta, Stx, Sty,
    Adc, Sbc, And, Ora, Eor, Cmp, Cpx, Cpy, Bit,
    Asl, Lsr, Rol, Ror, Inc, Dec, Inx, Iny, Dex, Dey,
    Tax, Tay, Txa, Tya, Tsx, Txs, Pha, Php, Pla, Plp,
    Jmp, JmpInd, Jsr, Rts, Rti,
    Bpl, Bmi, Bvc, Bvs, Bcc, Bcs, Bne, Beq,
    Clc, Sec, Cli, Sei, Clv, Cld, Sed,
    // Unofficial.
    Slo, Rla, Sre, Rra, Dcp, Isb, Lax, Sax, Anc, Alr, Arr, Axs, Las,
    Shy, Shx, Sha, Tas, Xaa, Lxa, Jam,
}

impl Opcode {
    fn decode(opcode: u8) -> Self {
        use Opcode::*;
        match opcode {
            0x00 => Brk,
            0xea => Nop,
            0x1a | 0x3a | 0x5a | 0x7a | 0xda | 0xfa => Nop,
            0x80 | 0x82 | 0x89 | 0xc2 | 0xe2 => NopDash,
            0x0c => NopAbs,
            0x1c | 0x3c | 0x5c | 0x7c | 0xdc | 0xfc => NopAbsX,
            0x04 | 0x44 | 0x64 => NopZp,
            0x14 | 0x34 | 0x54 | 0x74 | 0xd4 | 0xf4 => NopZpX,
            0xa9 | 0xa5 | 0xb5 | 0xad | 0xbd | 0xb9 | 0xa1 | 0xb1 => Lda,
            0xa2 | 0xa6 | 0xb6 | 0xae | 0xbe => Ldx,
            0xa0 | 0xa4 | 0xb4 | 0xac | 0xbc => Ldy,
            0x85 | 0x95 | 0x8d | 0x9d | 0x99 | 0x81 | 0x91 => Sta,
            0x86 | 0x96 | 0x8e => Stx,
            0x84 | 0x94 | 0x8c => Sty,
            0x69 | 0x65 | 0x75 | 0x6d | 0x7d | 0x79 | 0x61 | 0x71 => Adc,
            0xe9 | 0xeb | 0xe5 | 0xf5 | 0xed | 0xfd | 0xf9 | 0xe1 | 0xf1 => Sbc,
            0x29 | 0x25 | 0x35 | 0x2d | 0x3d | 0x39 | 0x21 | 0x31 => And,
            0x09 | 0x05 | 0x15 | 0x0d | 0x1d | 0x19 | 0x01 | 0x11 => Ora,
            0x49 | 0x45 | 0x55 | 0x4d | 0x5d | 0x59 | 0x41 | 0x51 => Eor,
            0xc9 | 0xc5 | 0xd5 | 0xcd | 0xdd | 0xd9 | 0xc1 | 0xd1 => Cmp,
            0xe0 | 0xe4 | 0xec => Cpx,
            0xc0 | 0xc4 | 0xcc => Cpy,
            0x24 | 0x2c => Bit,
            0x0a | 0x06 | 0x16 | 0x0e | 0x1e => Asl,
            0x4a | 0x46 | 0x56 | 0x4e | 0x5e => Lsr,
            0x2a | 0x26 | 0x36 | 0x2e | 0x3e => Rol,
            0x6a | 0x66 | 0x76 | 0x6e | 0x7e => Ror,
            0xe6 | 0xf6 | 0xee | 0xfe => Inc,
            0xc6 | 0xd6 | 0xce | 0xde => Dec,
            0xe8 => Inx,
            0xc8 => Iny,
            0xca => Dex,
            0x88 => Dey,
            0xaa => Tax,
            0xa8 => Tay,
            0x8a => Txa,
            0x98 => Tya,
            0xba => Tsx,
            0x9a => Txs,
            0x48 => Pha,
            0x08 => Php,
            0x68 => Pla,
            0x28 => Plp,
            0x4c => Jmp,
            0x6c => JmpInd,
            0x20 => Jsr,
            0x60 => Rts,
            0x40 => Rti,
            0x10 => Bpl,
            0x30 => Bmi,
            0x50 => Bvc,
            0x70 => Bvs,
            0x90 => Bcc,
            0xb0 => Bcs,
            0xd0 => Bne,
            0xf0 => Beq,
            0x18 => Clc,
            0x38 => Sec,
            0x58 => Cli,
            0x78 => Sei,
            0xb8 => Clv,
            0xd8 => Cld,
            0xf8 => Sed,
            0x07 | 0x17 | 0x0f | 0x1f | 0x1b | 0x03 | 0x13 => Slo,
            0x27 | 0x37 | 0x2f | 0x3f | 0x3b | 0x23 | 0x33 => Rla,
            0x47 | 0x57 | 0x4f | 0x5f | 0x5b | 0x43 | 0x53 => Sre,
            0x67 | 0x77 | 0x6f | 0x7f | 0x7b | 0x63 | 0x73 => Rra,
            0xc7 | 0xd7 | 0xcf | 0xdf | 0xdb | 0xc3 | 0xd3 => Dcp,
            0xe7 | 0xf7 | 0xef | 0xff | 0xfb | 0xe3 | 0xf3 => Isb,
            0xa7 | 0xb7 | 0xaf | 0xbf | 0xa3 | 0xb3 => Lax,
            0x87 | 0x97 | 0x8f | 0x83 => Sax,
            0x0b | 0x2b => Anc,
            0x4b => Alr,
            0x6b => Arr,
            0xcb => Axs,
            0xbb => Las,
            0x9c => Shy,
            0x9e => Shx,
            0x9f | 0x93 => Sha,
            0x9b => Tas,
            0x8b => Xaa,
            0xab => Lxa,
            0x02 | 0x12 | 0x22 | 0x32 | 0x42 | 0x52 | 0x62 | 0x72 | 0x92 | 0xb2 | 0xd2 | 0xf2 => Jam,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct TestBus {
        mem: [u8; 0x10000],
        cycles: u64,
    }

    impl TestBus {
        fn new() -> Self {
            Self { mem: [0; 0x10000], cycles: 0 }
        }
    }

    impl Bus for TestBus {
        fn read(&mut self, addr: u16) -> u8 { self.mem[addr as usize] }
        fn write(&mut self, addr: u16, value: u8) { self.mem[addr as usize] = value; }
        fn tick(&mut self, cycles: u64) { self.cycles += cycles; }
    }

    fn run(program: &[u8], bus: &mut TestBus) -> Cpu {
        bus.mem[0x8000..0x8000 + program.len()].copy_from_slice(program);
        bus.mem[0xfffc] = 0x00;
        bus.mem[0xfffd] = 0x80;
        let mut cpu = Cpu::new();
        cpu.reset(bus);
        cpu
    }

    #[test]
    fn indexed_addressing_makes_the_dummy_reads() {
        // A bus that records which addresses were read.
        struct Spy(Vec<u16>, [u8; 0x10000]);
        impl Bus for Spy {
            fn read(&mut self, addr: u16) -> u8 { self.0.push(addr); self.1[addr as usize] }
            fn write(&mut self, addr: u16, value: u8) { self.1[addr as usize] = value; }
            fn tick(&mut self, _: u64) {}
        }
        let dummy = |program: &[u8], x: u8, y: u8| {
            let mut bus = Spy(Vec::new(), [0; 0x10000]);
            bus.1[0x8000..0x8000 + program.len()].copy_from_slice(program);
            bus.1[0x0010] = 0xf0; // (zp),Y pointer: $20f0
            bus.1[0x0011] = 0x20;
            bus.1[0xfffd] = 0x80;
            let mut cpu = Cpu::new();
            cpu.reset(&mut bus);
            (cpu.x, cpu.y) = (x, y);
            bus.0.clear();
            cpu.step(&mut bus);
            bus.0[program.len()..].to_vec()
        };
        // LDA $20f0,X crossing a page: reads $2001 (uncarried), then $2101.
        assert_eq!(dummy(&[0xbd, 0xf0, 0x20], 0x11, 0), [0x2001, 0x2101]);
        // Not crossing: one read.
        assert_eq!(dummy(&[0xbd, 0xf0, 0x20], 0x01, 0), [0x20f1]);
        // STA $2000,Y always reads first (here $2007), then writes.
        assert_eq!(dummy(&[0x99, 0x00, 0x20], 0, 7), [0x2007]);
        // LDA ($10),Y crossing: pointer bytes, then $2001 and $2101.
        assert_eq!(dummy(&[0xb1, 0x10], 0, 0x11), [0x0010, 0x0011, 0x2001, 0x2101]);
        // INC $20f0,X: the dummy read, then the read-modify-write's own read.
        assert_eq!(dummy(&[0xfe, 0xf0, 0x20], 0x01, 0), [0x20f1, 0x20f1]);
    }

    #[test]
    fn every_opcode_decodes_and_runs() {
        for op in 0..=255u8 {
            let mut bus = TestBus::new();
            bus.mem[0x8000] = op;
            let mut cpu = Cpu::new();
            cpu.pc = 0x8000;
            let cycles = cpu.step(&mut bus);
            assert!((2..=8).contains(&cycles), "opcode {op:#04x} took {cycles} cycles");
        }
    }

    #[test]
    fn unofficial_combinations() {
        // LAX $10 ; SAX $11 ; DCP $12 ; ISB $13
        let mut bus = TestBus::new();
        bus.mem[0x8000..0x8008].copy_from_slice(&[0xa7, 0x10, 0x87, 0x11, 0xc7, 0x12, 0xe7, 0x13]);
        bus.mem[0x10] = 0x5a;
        bus.mem[0x12] = 0x5b;
        bus.mem[0x13] = 0x0f;
        let mut cpu = Cpu::new();
        cpu.pc = 0x8000;
        cpu.step(&mut bus);
        assert_eq!((cpu.a, cpu.x), (0x5a, 0x5a));
        cpu.x = 0x0f;
        cpu.step(&mut bus);
        assert_eq!(bus.mem[0x11], 0x0a);
        cpu.step(&mut bus);
        assert_eq!(bus.mem[0x12], 0x5a);
        assert!(cpu.flag(ZERO) && cpu.flag(CARRY), "DCP compares A with the decremented value");
        cpu.step(&mut bus);
        assert_eq!(bus.mem[0x13], 0x10);
        assert_eq!(cpu.a, 0x4a, "ISB subtracts the incremented value (carry set)");
    }

    #[test]
    fn instruction_cycle_counts() {
        // (program, expected cycles of its first instruction); X = Y = 0x10.
        let cases: &[(&[u8], u64)] = &[
            (&[0xa9, 0x00], 2),             // LDA #
            (&[0xa5, 0x00], 3),             // LDA zp
            (&[0xb5, 0x00], 4),             // LDA zp,X
            (&[0xad, 0x00, 0x02], 4),       // LDA abs
            (&[0xbd, 0x00, 0x02], 4),       // LDA abs,X
            (&[0xbd, 0xf8, 0x02], 5),       // LDA abs,X page cross
            (&[0xa1, 0x00], 6),             // LDA (zp,X)
            (&[0xb1, 0x40], 5),             // LDA (zp),Y
            (&[0xb1, 0x42], 6),             // LDA (zp),Y page cross
            (&[0x6d, 0x00, 0x02], 4),       // ADC abs
            (&[0xcd, 0x00, 0x02], 4),       // CMP abs
            (&[0xec, 0x00, 0x02], 4),       // CPX abs
            (&[0x85, 0x00], 3),             // STA zp
            (&[0x8d, 0x00, 0x02], 4),       // STA abs
            (&[0x9d, 0x00, 0x02], 5),       // STA abs,X
            (&[0x91, 0x40], 6),             // STA (zp),Y
            (&[0x81, 0x00], 6),             // STA (zp,X)
            (&[0x96, 0x00], 4),             // STX zp,Y
            (&[0x8c, 0x00, 0x02], 4),       // STY abs
            (&[0x0a], 2),                   // ASL A
            (&[0x06, 0x00], 5),             // ASL zp
            (&[0x16, 0x00], 6),             // ASL zp,X
            (&[0x0e, 0x00, 0x02], 6),       // ASL abs
            (&[0x1e, 0x00, 0x02], 7),       // ASL abs,X
            (&[0xfe, 0x00, 0x02], 7),       // INC abs,X
            (&[0xd6, 0x00], 6),             // DEC zp,X
            (&[0x1c, 0xf8, 0x02], 5),       // NOP abs,X page cross
        ];
        for &(program, expected) in cases {
            let mut bus = TestBus::new();
            bus.mem[0x40] = 0x00; // ($40) = $0200
            bus.mem[0x41] = 0x02;
            bus.mem[0x42] = 0xf8; // ($42) = $02f8
            bus.mem[0x43] = 0x02;
            let mut cpu = run(program, &mut bus);
            cpu.x = 0x10;
            cpu.y = 0x10;
            bus.cycles = 0;
            cpu.step(&mut bus);
            assert_eq!(bus.cycles, expected, "opcode {:#04x}", program[0]);
        }
    }

    #[test]
    fn reset_reads_vector_and_sets_registers() {
        let mut bus = TestBus::new();
        let cpu = run(&[0xea], &mut bus);
        assert_eq!(cpu.pc, 0x8000);
        assert_eq!(cpu.sp, 0xfd);
        assert_eq!(cpu.p & UNUSED, UNUSED);
    }

    #[test]
    fn adc_overflow_and_carry() {
        let mut bus = TestBus::new();
        let mut cpu = run(&[0x69, 0x7f, 0x69, 0x01], &mut bus);
        cpu.step(&mut bus);
        assert_eq!(cpu.a, 0x7f);
        cpu.step(&mut bus);
        assert_eq!(cpu.a, 0x80);
        assert!(cpu.flag(OVERFLOW));
        assert!(!cpu.flag(CARRY));
    }

    #[test]
    fn sbc_borrow() {
        let mut bus = TestBus::new();
        let mut cpu = run(&[0x38, 0xe9, 0x01], &mut bus);
        cpu.step(&mut bus);
        cpu.a = 0;
        cpu.step(&mut bus);
        assert_eq!(cpu.a, 0xff);
        assert!(!cpu.flag(CARRY));
    }

    #[test]
    fn jsr_and_rts_round_trip() {
        let mut bus = TestBus::new();
        // JSR $8006; at $8006: RTS. Return address is $8002 -> RTS goes to $8003.
        let mut cpu = run(&[0x20, 0x06, 0x80, 0xa9, 0x42], &mut bus);
        bus.mem[0x8006] = 0x60;
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x8006);
        assert_eq!(cpu.sp, 0xfb);
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x8003);
        assert_eq!(cpu.sp, 0xfd);
    }

    #[test]
    fn brk_uses_irq_vector_and_sets_break() {
        let mut bus = TestBus::new();
        bus.mem[0xfffe] = 0x00;
        bus.mem[0xffff] = 0x90;
        bus.mem[0xfffc] = 0x00;
        bus.mem[0xfffd] = 0x80;
        let mut cpu = run(&[0x00], &mut bus);
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x9000);
        assert!(!cpu.flag(BREAK)); // B is set only in the pushed status byte
        assert!(cpu.flag(INTERRUPT_DISABLE));
    }

    #[test]
    fn indirect_jmp_wraps_within_page() {
        let mut bus = TestBus::new();
        bus.mem[0x8000] = 0x6c;
        bus.mem[0x8001] = 0xff;
        bus.mem[0x8002] = 0x02;
        bus.mem[0x02ff] = 0x34;
        bus.mem[0x0200] = 0x12;
        bus.mem[0x0300] = 0x99;
        let mut cpu = run(&[0x6c, 0xff, 0x02], &mut bus);
        cpu.step(&mut bus);
        assert_eq!(cpu.pc, 0x1234);
    }

    #[test]
    fn nop_variants_consume_expected_bytes() {
        let mut bus = TestBus::new();
        let mut cpu = run(&[0x1a, 0xea], &mut bus);
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(cpu.pc, 0x8001);
        assert_eq!(cpu.step(&mut bus), 2);
        assert_eq!(cpu.pc, 0x8002);
    }
}
