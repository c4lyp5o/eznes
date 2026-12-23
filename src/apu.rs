//! NTSC RP2A03 APU: pulse, triangle, noise and DMC channels with a frame
//! counter.
//!
//! The mixer is intentionally simple and deterministic. It produces mono PCM at
//! 44.1 kHz for WAV capture; it is not a drop-in replacement for a cycle-exact
//! APU model.

const LENGTH_TABLE: [u8; 32] = [
    10, 254, 20, 2, 40, 4, 80, 6, 160, 8, 60, 10, 14, 12, 26, 14,
    12, 16, 24, 18, 48, 20, 96, 22, 192, 24, 72, 26, 16, 28, 32, 30,
];

const DUTY_TABLE: [[u8; 8]; 4] = [
    [0, 1, 0, 0, 0, 0, 0, 0],
    [0, 1, 1, 0, 0, 0, 0, 0],
    [0, 1, 1, 1, 1, 0, 0, 0],
    [1, 0, 0, 1, 1, 1, 1, 1],
];

const TRIANGLE_TABLE: [u8; 32] = [
    15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0,
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15,
];

const NOISE_PERIODS: [u16; 16] = [
    4, 8, 16, 32, 64, 96, 128, 160, 202, 254, 380, 508, 762, 1016, 2034, 4068,
];

/// DMC output periods in CPU cycles (NTSC), by rate index.
const DMC_RATES: [u16; 16] = [428, 380, 340, 320, 286, 254, 226, 214, 190, 160, 142, 128, 106, 84, 72, 54];

/// CPU cycles from a $4017 write to the sequence restart, by the parity
/// of the cycle it was written on.
const FRAME_HOLD_EVEN: u64 = 3;
const FRAME_HOLD_ODD: u64 = 4;

/// Frame-sequence length in CPU cycles: 4-step and 5-step mode. The
/// position wraps to 0 at these.
const SEQ4_LEN: u64 = 29830;
const SEQ5_LEN: u64 = 37282;

const CPU_HZ: u32 = 1_789_773;
const SAMPLE_HZ: u32 = 44_100;

/// A down-counter that reloads `period` when clocked at zero, clocked `n`
/// times from `timer`: returns (number of reloads, new timer value).
#[inline]
fn advance_divider(timer: u16, period: u16, n: u32) -> (u32, u16) {
    let timer = timer as u32;
    if n <= timer {
        return (0, (timer - n) as u16);
    }
    let r = n - (timer + 1);
    let len = period as u32 + 1;
    if r < len {
        return (1, (period as u32 - r) as u16);
    }
    (1 + r / len, (period as u32 - r % len) as u16)
}

#[derive(Clone, Debug)]
struct Pulse {
    enabled: bool,
    duty: u8,
    length_halt: bool,
    constant_volume: bool,
    volume: u8,
    sweep_enabled: bool,
    sweep_period: u8,
    sweep_negate: bool,
    sweep_shift: u8,
    sweep_reload: bool,
    timer: u16,
    timer_period: u16,
    duty_pos: u8,
    length: u8,
    envelope_start: bool,
    envelope_divider: u8,
    envelope_decay: u8,
    sweep_divider: u8,
}

impl Pulse {
    fn new() -> Self {
        Self {
            enabled: false,
            duty: 0,
            length_halt: false,
            constant_volume: false,
            volume: 0,
            sweep_enabled: false,
            sweep_period: 0,
            sweep_negate: false,
            sweep_shift: 0,
            sweep_reload: false,
            timer: 0,
            timer_period: 0,
            duty_pos: 0,
            length: 0,
            envelope_start: false,
            envelope_divider: 0,
            envelope_decay: 0,
            sweep_divider: 0,
        }
    }

    fn write_control(&mut self, value: u8) {
        self.duty = (value >> 6) & 3;
        self.length_halt = value & 0x20 != 0;
        self.constant_volume = value & 0x10 != 0;
        self.volume = value & 0x0f;
    }

    fn write_sweep(&mut self, value: u8) {
        self.sweep_enabled = value & 0x80 != 0;
        self.sweep_period = (value >> 4) & 7;
        self.sweep_negate = value & 0x08 != 0;
        self.sweep_shift = value & 7;
        self.sweep_reload = true;
    }

    fn write_timer_low(&mut self, value: u8) {
        self.timer_period = (self.timer_period & 0x0700) | value as u16;
    }

    fn write_timer_high(&mut self, value: u8) {
        self.timer_period = (self.timer_period & 0x00ff) | (((value & 7) as u16) << 8);
        if self.enabled {
            self.length = LENGTH_TABLE[((value >> 3) & 0x1f) as usize];
        }
        self.duty_pos = 0;
        self.envelope_start = true;
    }

    #[cfg(test)]
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period;
            self.duty_pos = (self.duty_pos + 1) & 7;
        } else {
            self.timer -= 1;
        }
    }

    /// `clock_timer` applied `n` times.
    #[inline]
    fn advance_timer(&mut self, n: u32) {
        let (steps, timer) = advance_divider(self.timer, self.timer_period, n);
        self.timer = timer;
        self.duty_pos = ((self.duty_pos as u32 + steps) & 7) as u8;
    }

    fn clock_length(&mut self) {
        if !self.length_halt && self.length > 0 {
            self.length -= 1;
        }
    }

    fn clock_envelope(&mut self) {
        if self.envelope_start {
            self.envelope_start = false;
            self.envelope_decay = 15;
            self.envelope_divider = self.volume;
        } else if self.envelope_divider == 0 {
            self.envelope_divider = self.volume;
            if self.envelope_decay > 0 {
                self.envelope_decay -= 1;
            } else {
                self.envelope_decay = 15;
            }
        } else {
            self.envelope_divider -= 1;
        }
    }

    fn clock_sweep(&mut self) {
        if self.sweep_divider == 0 {
            if self.sweep_enabled && self.sweep_shift > 0 {
                let change = self.timer_period >> self.sweep_shift;
                let next = if self.sweep_negate {
                    self.timer_period.saturating_sub(change).saturating_sub(1)
                } else {
                    self.timer_period.saturating_add(change)
                };
                if self.timer_period >= 8 && next <= 0x7ff {
                    self.timer_period = next;
                }
            }
            self.sweep_divider = self.sweep_period;
        } else {
            self.sweep_divider -= 1;
        }
        if self.sweep_reload {
            self.sweep_divider = self.sweep_period;
            self.sweep_reload = false;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled || self.length == 0 || self.timer_period < 8 || self.timer_period > 0x7ff {
            return 0;
        }
        if self.duty_pos >= 8 || DUTY_TABLE[self.duty as usize][self.duty_pos as usize] == 0 {
            return 0;
        }
        if self.constant_volume { self.volume } else { self.envelope_decay }
    }
}

#[derive(Clone, Debug)]
struct Triangle {
    enabled: bool,
    length_halt: bool,
    linear_control: bool,
    linear_reload_flag: bool,
    linear_reload_value: u8,
    linear_counter: u8,
    timer: u16,
    timer_period: u16,
    sequence_pos: u8,
    length: u8,
}

impl Triangle {
    fn new() -> Self {
        Self {
            enabled: false,
            length_halt: false,
            linear_control: false,
            linear_reload_flag: false,
            linear_reload_value: 0,
            linear_counter: 0,
            timer: 0,
            timer_period: 0,
            sequence_pos: 0,
            length: 0,
        }
    }

    fn write_control(&mut self, value: u8) {
        self.length_halt = value & 0x80 != 0;
        self.linear_control = value & 0x80 != 0;
        self.linear_reload_value = value & 0x7f;
    }

    fn write_timer_low(&mut self, value: u8) {
        self.timer_period = (self.timer_period & 0x0700) | value as u16;
    }

    fn write_timer_high(&mut self, value: u8) {
        self.timer_period = (self.timer_period & 0x00ff) | (((value & 7) as u16) << 8);
        if self.enabled {
            self.length = LENGTH_TABLE[((value >> 3) & 0x1f) as usize];
        }
        self.linear_reload_flag = true;
    }

    #[cfg(test)]
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period;
            if !self.enabled || self.length == 0 || self.linear_counter == 0 || self.timer_period < 2 {
                return;
            }
            self.sequence_pos = (self.sequence_pos + 1) & 31;
        } else {
            self.timer -= 1;
        }
    }

    /// `clock_timer` applied `n` times. The sequencer gate only changes on
    /// register writes and frame-sequencer clocks, never inside a run.
    #[inline]
    fn advance_timer(&mut self, n: u32) {
        let (steps, timer) = advance_divider(self.timer, self.timer_period, n);
        self.timer = timer;
        if steps != 0
            && !(!self.enabled || self.length == 0 || self.linear_counter == 0 || self.timer_period < 2)
        {
            self.sequence_pos = ((self.sequence_pos as u32 + steps) & 31) as u8;
        }
    }

    fn clock_linear(&mut self) {
        if self.linear_reload_flag {
            self.linear_counter = self.linear_reload_value;
        } else if self.linear_counter > 0 {
            self.linear_counter -= 1;
        }
        if !self.linear_control {
            self.linear_reload_flag = false;
        }
    }

    fn clock_length(&mut self) {
        if !self.length_halt && self.length > 0 {
            self.length -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled || self.length == 0 || self.linear_counter == 0 || self.timer_period < 2 {
            0
        } else {
            TRIANGLE_TABLE[(self.sequence_pos & 31) as usize]
        }
    }
}

#[derive(Clone, Debug)]
struct Noise {
    enabled: bool,
    length_halt: bool,
    constant_volume: bool,
    volume: u8,
    mode: bool,
    timer_period: u16,
    timer: u16,
    shift: u16,
    length: u8,
    envelope_start: bool,
    envelope_divider: u8,
    envelope_decay: u8,
}

impl Noise {
    fn new() -> Self {
        Self {
            enabled: false,
            length_halt: false,
            constant_volume: false,
            volume: 0,
            mode: false,
            timer_period: NOISE_PERIODS[0],
            timer: 0,
            shift: 1,
            length: 0,
            envelope_start: false,
            envelope_divider: 0,
            envelope_decay: 0,
        }
    }

    fn write_control(&mut self, value: u8) {
        self.length_halt = value & 0x20 != 0;
        self.constant_volume = value & 0x10 != 0;
        self.volume = value & 0x0f;
    }

    fn write_period(&mut self, value: u8) {
        self.mode = value & 0x80 != 0;
        self.timer_period = NOISE_PERIODS[(value & 0x0f) as usize];
    }

    fn write_length(&mut self, value: u8) {
        if self.enabled {
            self.length = LENGTH_TABLE[((value >> 3) & 0x1f) as usize];
        }
        self.envelope_start = true;
    }

    #[cfg(test)]
    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period.max(1);
            let tap = if self.mode { 6 } else { 1 };
            let feedback = (self.shift ^ (self.shift >> tap)) & 1;
            self.shift = (self.shift >> 1) | (feedback << 14);
        } else {
            self.timer -= 1;
        }
    }

    /// `clock_timer` applied `n` times.
    #[inline]
    fn advance_timer(&mut self, n: u32) {
        if n <= self.timer as u32 {
            self.timer -= n as u16;
            return;
        }
        // The first reload uses the current timer; later ones `max(period, 1)`.
        let (steps, timer) = advance_divider(self.timer, self.timer_period.max(1), n);
        self.timer = timer;
        let tap = if self.mode { 6 } else { 1 };
        for _ in 0..steps {
            let feedback = (self.shift ^ (self.shift >> tap)) & 1;
            self.shift = (self.shift >> 1) | (feedback << 14);
        }
    }

    fn clock_length(&mut self) {
        if !self.length_halt && self.length > 0 {
            self.length -= 1;
        }
    }

    fn clock_envelope(&mut self) {
        if self.envelope_start {
            self.envelope_start = false;
            self.envelope_decay = 15;
            self.envelope_divider = self.volume;
        } else if self.envelope_divider == 0 {
            self.envelope_divider = self.volume;
            if self.envelope_decay > 0 {
                self.envelope_decay -= 1;
            } else {
                self.envelope_decay = 15;
            }
        } else {
            self.envelope_divider -= 1;
        }
    }

    fn output(&self) -> u8 {
        if !self.enabled || self.length == 0 || (self.shift & 1) != 0 {
            0
        } else if self.constant_volume {
            self.volume
        } else {
            self.envelope_decay
        }
    }
}

/// Delta modulation channel: 1-bit delta samples read from CPU memory.
#[derive(Clone, Debug)]
struct Dmc {
    irq_enabled: bool,
    looping: bool,
    /// Output period (CPU cycles) and cycles left in the current one.
    rate: u16,
    timer: u16,
    /// 7-bit output level.
    level: u8,
    sample_addr: u16,
    sample_len: u16,
    /// Next byte to fetch and bytes left in the sample.
    addr: u16,
    remaining: u16,
    buffer: Option<u8>,
    shift: u8,
    /// Bits left in the output cycle (1..=8).
    bits: u8,
    silent: bool,
    irq: bool,
}

impl Dmc {
    fn new() -> Self {
        Self {
            irq_enabled: false,
            looping: false,
            rate: DMC_RATES[0],
            timer: DMC_RATES[0],
            level: 0,
            sample_addr: 0xc000,
            sample_len: 1,
            addr: 0xc000,
            remaining: 0,
            buffer: None,
            shift: 0,
            bits: 8,
            silent: true,
            irq: false,
        }
    }

    fn write_control(&mut self, value: u8) {
        self.irq_enabled = value & 0x80 != 0;
        self.looping = value & 0x40 != 0;
        self.rate = DMC_RATES[(value & 0x0f) as usize];
        if !self.irq_enabled {
            self.irq = false;
        }
    }

    fn enable(&mut self, on: bool, read: &mut impl FnMut(u16) -> u8) {
        self.irq = false;
        if !on {
            self.remaining = 0;
        } else if self.remaining == 0 {
            self.addr = self.sample_addr;
            self.remaining = self.sample_len;
            self.fill(read);
        }
    }

    /// The memory reader: refill an empty buffer from the sample.
    fn fill(&mut self, read: &mut impl FnMut(u16) -> u8) {
        if self.buffer.is_some() || self.remaining == 0 {
            return;
        }
        self.buffer = Some(read(self.addr));
        self.addr = if self.addr == 0xffff { 0x8000 } else { self.addr + 1 };
        self.remaining -= 1;
        if self.remaining == 0 {
            if self.looping {
                self.addr = self.sample_addr;
                self.remaining = self.sample_len;
            } else if self.irq_enabled {
                self.irq = true;
            }
        }
    }

    /// The timer ran out: move the level by one delta bit.
    fn clock_output(&mut self, read: &mut impl FnMut(u16) -> u8) {
        self.timer = self.rate;
        if !self.silent {
            if self.shift & 1 != 0 {
                if self.level <= 125 {
                    self.level += 2;
                }
            } else if self.level >= 2 {
                self.level -= 2;
            }
        }
        self.shift >>= 1;
        self.bits -= 1;
        if self.bits == 0 {
            self.bits = 8;
            match self.buffer.take() {
                Some(b) => {
                    self.shift = b;
                    self.silent = false;
                }
                None => self.silent = true,
            }
            self.fill(read);
        }
    }

    /// Fetching or able to raise its IRQ.
    fn busy(&self) -> bool {
        self.remaining > 0 || self.buffer.is_some()
    }
}

/// First-order filters at the output sample rate, like the NES's analog
/// output stage: they remove the DC offset of the unipolar mixer.
#[derive(Clone, Debug, Default, PartialEq)]
struct OutputFilter {
    hp90: (f64, f64),
    hp440: (f64, f64),
    lp14k: f64,
}

impl OutputFilter {
    fn coefficient(cutoff: f64) -> (f64, f64) {
        let dt = 1.0 / SAMPLE_HZ as f64;
        let rc = 1.0 / (2.0 * std::f64::consts::PI * cutoff);
        (rc / (rc + dt), dt / (rc + dt))
    }

    fn run(&mut self, x: f64) -> f64 {
        let high_pass = |(prev_in, prev_out): &mut (f64, f64), x: f64, a: f64| {
            let y = a * (*prev_out + x - *prev_in);
            *prev_in = x;
            *prev_out = y;
            y
        };
        let y = high_pass(&mut self.hp90, x, Self::coefficient(90.0).0);
        let y = high_pass(&mut self.hp440, y, Self::coefficient(440.0).0);
        self.lp14k += Self::coefficient(14_000.0).1 * (y - self.lp14k);
        self.lp14k
    }
}

#[derive(Clone, Debug)]
pub struct Apu {
    pulse1: Pulse,
    pulse2: Pulse,
    triangle: Triangle,
    noise: Noise,
    dmc: Dmc,
    /// CPU cycles into the current frame sequence (wraps at its length).
    frame_counter: u64,
    /// After a $4017 write the sequence restarts 3 or 4 cycles later: the
    /// cycles still to wait, during which the counter holds.
    frame_hold: u64,
    five_step: bool,
    irq_inhibit: bool,
    frame_irq: bool,
    pulse1_enabled: bool,
    pulse2_enabled: bool,
    triangle_enabled: bool,
    noise_enabled: bool,
    /// Progress to the next output sample in units of 1/CPU_HZ sample: each
    /// CPU cycle adds SAMPLE_HZ, and a sample is taken on reaching CPU_HZ.
    /// Exact integer arithmetic, so the next sample point is one division
    /// away instead of a per-cycle float loop.
    sample_phase: u32,
    /// The console's output filters: high-pass at 90 Hz and 440 Hz, then
    /// low-pass at 14 kHz (state: last input and output of each).
    filter: OutputFilter,
    pub samples: Vec<i16>,
    pub capture: bool,
    cpu_cycles: u64,
    apu_cycle: u64,
    /// The APU runs lazily: `clock` only counts cycles until `cpu_cycles`
    /// reaches this point (the next point an IRQ could be raised), or until
    /// the CPU touches the APU. Derived, not saved.
    sync_at: u64,
}

impl Apu {
    pub fn new() -> Self {
        Self {
            pulse1: Pulse::new(),
            pulse2: Pulse::new(),
            triangle: Triangle::new(),
            noise: Noise::new(),
            dmc: Dmc::new(),
            frame_counter: 0,
            frame_hold: 0,
            five_step: false,
            irq_inhibit: false,
            frame_irq: false,
            pulse1_enabled: false,
            pulse2_enabled: false,
            triangle_enabled: false,
            noise_enabled: false,
            sample_phase: 0,
            filter: OutputFilter::default(),
            samples: Vec::new(),
            capture: true,
            cpu_cycles: 0,
            apu_cycle: 0,
            sync_at: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Write an APU register. `read` is CPU memory, for the DMC.
    pub fn write(&mut self, addr: u16, value: u8, read: &mut impl FnMut(u16) -> u8) {
        self.sync(read);
        // Register writes can move the frame IRQ; recompute it next clock.
        self.sync_at = 0;
        match addr {
            0x4000 => self.pulse1.write_control(value),
            0x4001 => self.pulse1.write_sweep(value),
            0x4002 => self.pulse1.write_timer_low(value),
            0x4003 => self.pulse1.write_timer_high(value),
            0x4004 => self.pulse2.write_control(value),
            0x4005 => self.pulse2.write_sweep(value),
            0x4006 => self.pulse2.write_timer_low(value),
            0x4007 => self.pulse2.write_timer_high(value),
            0x4008 => self.triangle.write_control(value),
            0x400a => self.triangle.write_timer_low(value),
            0x400b => self.triangle.write_timer_high(value),
            0x400c => self.noise.write_control(value),
            0x400e => self.noise.write_period(value),
            0x400f => self.noise.write_length(value),
            0x4010 => self.dmc.write_control(value),
            0x4011 => self.dmc.level = value & 0x7f,
            0x4012 => self.dmc.sample_addr = 0xc000 | (value as u16) << 6,
            0x4013 => self.dmc.sample_len = (value as u16) << 4 | 1,
            0x4015 => {
                self.pulse1_enabled = value & 1 != 0;
                self.pulse2_enabled = value & 2 != 0;
                self.triangle_enabled = value & 4 != 0;
                self.noise_enabled = value & 8 != 0;
                self.pulse1.enabled = self.pulse1_enabled;
                self.pulse2.enabled = self.pulse2_enabled;
                self.triangle.enabled = self.triangle_enabled;
                self.noise.enabled = self.noise_enabled;
                if !self.pulse1_enabled { self.pulse1.length = 0; }
                if !self.pulse2_enabled { self.pulse2.length = 0; }
                if !self.triangle_enabled { self.triangle.length = 0; }
                if !self.noise_enabled { self.noise.length = 0; }
                self.dmc.enable(value & 0x10 != 0, read);
            }
            0x4017 => {
                self.five_step = value & 0x80 != 0;
                self.irq_inhibit = value & 0x40 != 0;
                if self.irq_inhibit { self.frame_irq = false; }
                self.frame_counter = 0;
                // Written on an APU cycle (even CPU cycle): 3 cycles, else 4.
                self.frame_hold = if self.apu_cycle & 1 == 0 { FRAME_HOLD_EVEN } else { FRAME_HOLD_ODD };
                // 5-step mode clocks the units at once.
                if self.five_step {
                    self.quarter_frame();
                    self.half_frame();
                }
            }
            _ => {}
        }
    }

    pub fn read_status(&mut self, read: &mut impl FnMut(u16) -> u8) -> u8 {
        self.sync(read);
        let mut value = 0u8;
        if self.pulse1.enabled && self.pulse1.length > 0 { value |= 1; }
        if self.pulse2.enabled && self.pulse2.length > 0 { value |= 2; }
        if self.triangle.enabled && self.triangle.length > 0 { value |= 4; }
        if self.noise.enabled && self.noise.length > 0 { value |= 8; }
        if self.dmc.remaining > 0 { value |= 0x10; }
        if self.frame_irq { value |= 0x40; }
        if self.dmc.irq { value |= 0x80; }
        self.frame_irq = false;
        value
    }

    pub fn irq_pending(&self) -> bool {
        (self.frame_irq && !self.irq_inhibit) || self.dmc.irq
    }

    /// The DMC may fetch from CPU memory: bank switches must sync first.
    pub fn dmc_busy(&self) -> bool {
        self.dmc.busy()
    }

    /// Advance by `cpu_cycles`. Equivalent to calling `tick_one` once per
    /// cycle, but the channel timers advance in runs that end at the next
    /// frame-sequencer clock or output sample, whichever is first.
    #[inline]
    pub fn clock(&mut self, cpu_cycles: u64, read: &mut impl FnMut(u16) -> u8) {
        self.cpu_cycles += cpu_cycles;
        if self.cpu_cycles >= self.sync_at {
            self.sync(read);
        }
    }

    /// Bring the APU up to `cpu_cycles`.
    pub fn sync(&mut self, read: &mut impl FnMut(u16) -> u8) {
        self.run_to_cpu(read);
        // What the CPU sees without touching a register is the IRQ line, so
        // the next forced sync is the next point an IRQ could be raised: the
        // frame IRQ, or a DMC clock while its IRQ is armed.
        let mut next = u64::MAX;
        if !self.five_step && !self.irq_inhibit {
            next = self.apu_cycle + self.frame_hold + (SEQ4_LEN - 2).saturating_sub(self.frame_counter).max(1);
        }
        if self.dmc.irq_enabled && self.dmc.busy() {
            next = next.min(self.apu_cycle + self.dmc.timer as u64);
        }
        self.sync_at = next;
    }

    fn run_to_cpu(&mut self, read: &mut impl FnMut(u16) -> u8) {
        while self.apu_cycle < self.cpu_cycles {
            let remaining = (self.cpu_cycles - self.apu_cycle).min(u32::MAX as u64) as u32;
            let step = self.next_step();
            let to_step = (self.frame_hold + step - self.frame_counter) as u32;
            let mut n = remaining.min(to_step).min(self.dmc.timer as u32);

            // The sample accumulator is stepped cycle by cycle so the float
            // sums (and the sample points) are exactly those of `tick_one`.
            let mut sample = false;
            if self.capture {
                let to_sample = (CPU_HZ - self.sample_phase).div_ceil(SAMPLE_HZ);
                if to_sample <= n {
                    n = to_sample;
                    self.sample_phase = self.sample_phase + SAMPLE_HZ * n - CPU_HZ;
                    sample = true;
                } else {
                    self.sample_phase += SAMPLE_HZ * n;
                }
            }

            // Pulse timers tick on even APU cycles.
            let start = self.apu_cycle;
            self.apu_cycle += n as u64;
            let even = (self.apu_cycle / 2 - start / 2) as u32;
            self.pulse1.advance_timer(even);
            self.pulse2.advance_timer(even);
            self.triangle.advance_timer(n);
            self.noise.advance_timer(n);

            let held = (n as u64).min(self.frame_hold);
            self.frame_hold -= held;
            self.frame_counter += n as u64 - held;
            if self.frame_counter == step {
                self.frame_step();
            }
            self.dmc.timer -= n as u16;
            if self.dmc.timer == 0 {
                self.dmc.clock_output(read);
            }

            if sample {
                let sample = self.mix();
                self.samples.push(sample);
            }
        }
    }

    /// Envelopes, the triangle's linear counter.
    fn quarter_frame(&mut self) {
        self.pulse1.clock_envelope();
        self.pulse2.clock_envelope();
        self.noise.clock_envelope();
        self.triangle.clock_linear();
    }

    /// Length counters and sweeps.
    fn half_frame(&mut self) {
        self.pulse1.clock_sweep();
        self.pulse2.clock_sweep();
        self.pulse1.clock_length();
        self.pulse2.clock_length();
        self.triangle.clock_length();
        self.noise.clock_length();
    }

    /// The next frame-sequence position with something to do.
    #[inline]
    fn next_step(&self) -> u64 {
        let steps: &[u64] = if self.five_step {
            &[7457, 14913, 22371, 37281, SEQ5_LEN]
        } else {
            &[7457, 14913, 22371, SEQ4_LEN - 2, SEQ4_LEN - 1, SEQ4_LEN]
        };
        steps.iter().copied().find(|&s| s > self.frame_counter).unwrap_or(SEQ5_LEN)
    }

    /// The frame sequencer at `frame_counter` (one of `next_step`'s points).
    fn frame_step(&mut self) {
        let irq = !self.five_step && !self.irq_inhibit;
        match (self.five_step, self.frame_counter) {
            (_, 7457) | (_, 22371) => self.quarter_frame(),
            (_, 14913) | (true, 37281) | (false, 29829) => {
                self.quarter_frame();
                self.half_frame();
            }
            _ => {}
        }
        if irq && self.frame_counter >= SEQ4_LEN - 2 {
            self.frame_irq = true;
        }
        let len = if self.five_step { SEQ5_LEN } else { SEQ4_LEN };
        if self.frame_counter >= len {
            self.frame_counter = 0;
        }
    }

    /// One CPU cycle, the straightforward way. `clock` must stay equivalent;
    /// kept as the reference for the batching test.
    #[cfg(test)]
    fn tick_one(&mut self, read: &mut impl FnMut(u16) -> u8) {
        // Pulse timers increment every APU cycle (CPU/2), triangle and noise
        // once per CPU cycle with their own half-rate periods. All channel
        // outputs are sampled at 44.1 kHz.
        if self.apu_cycle & 1 == 0 {
            self.pulse1.clock_timer();
            self.pulse2.clock_timer();
        }
        self.triangle.clock_timer();
        self.noise.clock_timer();

        if self.frame_hold > 0 {
            self.frame_hold -= 1;
        } else {
            self.frame_counter += 1;
        }
        let at_step = matches!(
            (self.five_step, self.frame_counter),
            (_, 7457 | 14913 | 22371) | (false, 29828..=29830) | (true, 37281 | 37282)
        );
        if at_step {
            self.frame_step();
        }
        self.dmc.timer -= 1;
        if self.dmc.timer == 0 {
            self.dmc.clock_output(read);
        }

        if self.capture {
            self.sample_phase += SAMPLE_HZ;
            if self.sample_phase >= CPU_HZ {
                self.sample_phase -= CPU_HZ;
                let sample = self.mix();
                self.samples.push(sample);
            }
        }
    }

    /// The mixer's output (0.0 to about 1.0), through the output filters,
    /// as a sample.
    fn mix(&mut self) -> i16 {
        let x = self.mix_raw();
        let y = self.filter.run(x);
        (y * 2.5 * 32767.0).clamp(i16::MIN as f64, i16::MAX as f64) as i16
    }

    /// The nonlinear NES mixer: pulse and TND groups.
    fn mix_raw(&self) -> f64 {
        let p1 = self.pulse1.output() as i32;
        let p2 = self.pulse2.output() as f64 * 0.8;
        let tri = self.triangle.output() as i32;
        let noise = self.noise.output() as i32;
        let pulse_out = if p1 + (p2 as i32) > 0 {
            95.88 / (8128.0 / (p1 as f64 + p2) + 100.0)
        } else {
            0.0
        };
        let dmc = self.dmc.level as f64;
        let tnd = tri as f64 / 8227.0 + noise as f64 / 12241.0 + dmc / 22638.0;
        let tnd_out = if tnd > 0.0 { 159.79 / (1.0 / tnd + 100.0) } else { 0.0 };
        pulse_out + tnd_out
    }

    pub fn drain_samples(&mut self, read: &mut impl FnMut(u16) -> u8) -> Vec<i16> {
        self.sync(read);
        std::mem::take(&mut self.samples)
    }
}

impl Default for Apu {
    fn default() -> Self { Self::new() }
}

impl Apu {
    fn save_pulse(p: &Pulse, w: &mut crate::state::Writer) {
        w.bool(p.enabled);
        w.u8(p.duty);
        w.bool(p.length_halt);
        w.bool(p.constant_volume);
        w.u8(p.volume);
        w.bool(p.sweep_enabled);
        w.u8(p.sweep_period);
        w.bool(p.sweep_negate);
        w.u8(p.sweep_shift);
        w.bool(p.sweep_reload);
        w.u16(p.timer);
        w.u16(p.timer_period);
        w.u8(p.duty_pos);
        w.u8(p.length);
        w.bool(p.envelope_start);
        w.u8(p.envelope_divider);
        w.u8(p.envelope_decay);
        w.u8(p.sweep_divider);
    }

    fn load_pulse(p: &mut Pulse, r: &mut crate::state::Reader) -> Result<(), String> {
        p.enabled = r.bool()?;
        p.duty = r.u8()?;
        p.length_halt = r.bool()?;
        p.constant_volume = r.bool()?;
        p.volume = r.u8()?;
        p.sweep_enabled = r.bool()?;
        p.sweep_period = r.u8()?;
        p.sweep_negate = r.bool()?;
        p.sweep_shift = r.u8()?;
        p.sweep_reload = r.bool()?;
        p.timer = r.u16()?;
        p.timer_period = r.u16()?;
        p.duty_pos = r.u8()?;
        p.length = r.u8()?;
        p.envelope_start = r.bool()?;
        p.envelope_divider = r.u8()?;
        p.envelope_decay = r.u8()?;
        p.sweep_divider = r.u8()?;
        Ok(())
    }

    pub fn save(&self, w: &mut crate::state::Writer, read: &mut impl FnMut(u16) -> u8) {
        if self.apu_cycle < self.cpu_cycles {
            // Save the state as if fully clocked, without disturbing `self`.
            let mut synced = self.clone();
            synced.sync(read);
            return synced.save(w, read);
        }
        Self::save_pulse(&self.pulse1, w);
        Self::save_pulse(&self.pulse2, w);
        w.bool(self.triangle.enabled);
        w.bool(self.triangle.length_halt);
        w.bool(self.triangle.linear_control);
        w.bool(self.triangle.linear_reload_flag);
        w.u8(self.triangle.linear_reload_value);
        w.u8(self.triangle.linear_counter);
        w.u16(self.triangle.timer);
        w.u16(self.triangle.timer_period);
        w.u8(self.triangle.sequence_pos);
        w.u8(self.triangle.length);
        w.bool(self.noise.enabled);
        w.bool(self.noise.length_halt);
        w.bool(self.noise.constant_volume);
        w.u8(self.noise.volume);
        w.bool(self.noise.mode);
        w.u16(self.noise.timer_period);
        w.u16(self.noise.timer);
        w.u16(self.noise.shift);
        w.u8(self.noise.length);
        w.bool(self.noise.envelope_start);
        w.u8(self.noise.envelope_divider);
        w.u8(self.noise.envelope_decay);
        w.u64(self.frame_counter);
        w.bool(self.five_step);
        w.bool(self.irq_inhibit);
        w.bool(self.frame_irq);
        w.bool(self.pulse1_enabled);
        w.bool(self.pulse2_enabled);
        w.bool(self.triangle_enabled);
        w.bool(self.noise_enabled);
        w.u64(self.cpu_cycles);
        w.u64(self.apu_cycle);
        // Stored as the fraction of a sample, as earlier versions did.
        w.u64((self.sample_phase as f64 / CPU_HZ as f64).to_bits());
        let d = &self.dmc;
        w.bool(d.irq_enabled);
        w.bool(d.looping);
        w.u16(d.rate);
        w.u16(d.timer);
        w.u8(d.level);
        w.u16(d.sample_addr);
        w.u16(d.sample_len);
        w.u16(d.addr);
        w.u16(d.remaining);
        w.bool(d.buffer.is_some());
        w.u8(d.buffer.unwrap_or(0));
        w.u8(d.shift);
        w.u8(d.bits);
        w.bool(d.silent);
        w.bool(d.irq);
        let f = &self.filter;
        for v in [f.hp90.0, f.hp90.1, f.hp440.0, f.hp440.1, f.lp14k] {
            w.u64(v.to_bits());
        }
        w.u8(self.frame_hold as u8);
    }

    /// Load a state; `with_dmc` is false for states from before the DMC
    /// (format 2), whose frame counter also counted without wrapping.
    pub fn load(&mut self, r: &mut crate::state::Reader, with_dmc: bool) -> Result<(), String> {
        Self::load_pulse(&mut self.pulse1, r)?;
        Self::load_pulse(&mut self.pulse2, r)?;
        self.triangle.enabled = r.bool()?;
        self.triangle.length_halt = r.bool()?;
        self.triangle.linear_control = r.bool()?;
        self.triangle.linear_reload_flag = r.bool()?;
        self.triangle.linear_reload_value = r.u8()?;
        self.triangle.linear_counter = r.u8()?;
        self.triangle.timer = r.u16()?;
        self.triangle.timer_period = r.u16()?;
        self.triangle.sequence_pos = r.u8()?;
        self.triangle.length = r.u8()?;
        self.noise.enabled = r.bool()?;
        self.noise.length_halt = r.bool()?;
        self.noise.constant_volume = r.bool()?;
        self.noise.volume = r.u8()?;
        self.noise.mode = r.bool()?;
        self.noise.timer_period = r.u16()?;
        self.noise.timer = r.u16()?;
        self.noise.shift = r.u16()?;
        self.noise.length = r.u8()?;
        self.noise.envelope_start = r.bool()?;
        self.noise.envelope_divider = r.u8()?;
        self.noise.envelope_decay = r.u8()?;
        self.frame_counter = r.u64()?;
        self.five_step = r.bool()?;
        self.irq_inhibit = r.bool()?;
        self.frame_irq = r.bool()?;
        self.pulse1_enabled = r.bool()?;
        self.pulse2_enabled = r.bool()?;
        self.triangle_enabled = r.bool()?;
        self.noise_enabled = r.bool()?;
        self.cpu_cycles = r.u64()?;
        self.apu_cycle = r.u64()?;
        let fraction = f64::from_bits(r.u64()?);
        self.sample_phase = ((fraction * CPU_HZ as f64).round() as u32).min(CPU_HZ - 1);
        if with_dmc {
            let d = &mut self.dmc;
            d.irq_enabled = r.bool()?;
            d.looping = r.bool()?;
            d.rate = r.u16()?;
            d.timer = r.u16()?;
            d.level = r.u8()?;
            d.sample_addr = r.u16()?;
            d.sample_len = r.u16()?;
            d.addr = r.u16()?;
            d.remaining = r.u16()?;
            let full = r.bool()?;
            let b = r.u8()?;
            d.buffer = full.then_some(b);
            d.shift = r.u8()?;
            d.bits = r.u8()?;
            d.silent = r.bool()?;
            d.irq = r.bool()?;
            if !DMC_RATES.contains(&d.rate) || d.timer == 0 || d.timer > d.rate || !(1..=8).contains(&d.bits) {
                return Err("state: bad DMC timer".into());
            }
            let mut f = [0.0; 5];
            for v in &mut f {
                *v = f64::from_bits(r.u64()?);
            }
            self.filter = OutputFilter { hp90: (f[0], f[1]), hp440: (f[2], f[3]), lp14k: f[4] };
            self.frame_hold = r.u8()?.min(FRAME_HOLD_ODD as u8) as u64;
        } else {
            self.frame_hold = 0;
            self.dmc = Dmc::new();
            self.filter = OutputFilter::default();
            let len = if self.five_step { SEQ5_LEN } else { SEQ4_LEN };
            self.frame_counter %= len;
        }
        self.sync_at = 0;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn batched_clock_matches_cycle_by_cycle_reference() {
        // xorshift so the test is deterministic without a dependency.
        let mut seed = 0x9e37_79b9_7f4a_7c15u64;
        let mut rand = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed
        };
        let regs = [
            0x4000, 0x4001, 0x4002, 0x4003, 0x4004, 0x4005, 0x4006, 0x4007, 0x4008, 0x400a,
            0x400b, 0x400c, 0x400e, 0x400f, 0x4010, 0x4011, 0x4012, 0x4013, 0x4015, 0x4017,
        ];
        let mut mem = |a: u16| (a as u8).wrapping_mul(37) ^ (a >> 8) as u8;
        let mut fast = Apu::new();
        let mut slow = Apu::new();
        for _ in 0..20_000 {
            let r = rand();
            if r % 3 == 0 {
                let addr = regs[(r >> 8) as usize % regs.len()];
                let value = (r >> 16) as u8;
                fast.write(addr, value, &mut mem);
                slow.write(addr, value, &mut mem);
            }
            let cycles = (r >> 32) % 200;
            fast.clock(cycles, &mut mem);
            for _ in 0..cycles {
                slow.cpu_cycles += 1;
                slow.apu_cycle += 1;
                slow.tick_one(&mut mem);
            }
            assert_eq!(fast.irq_pending(), slow.irq_pending());
        }
        let (mut a, mut b) = (crate::state::Writer::new(), crate::state::Writer::new());
        fast.save(&mut a, &mut mem);
        fast.sync(&mut mem);
        slow.save(&mut b, &mut mem);
        assert_eq!(a.bytes, b.bytes);
        assert_eq!(fast.samples, slow.samples);
        assert!(fast.samples.len() > 40_000);
    }

    #[test]
    fn status_reports_active_pulse_length() {
        let mut apu = Apu::new();
        let mem = &mut |_| 0;
        apu.write(0x4015, 0x01, mem);
        apu.write(0x4000, 0x80, mem);
        apu.write(0x4002, 0x80, mem);
        apu.write(0x4003, 0x08, mem);
        assert_eq!(apu.read_status(mem) & 1, 1);
        apu.write(0x4015, 0x00, mem);
        assert_eq!(apu.read_status(mem) & 1, 0);
    }

    #[test]
    fn frame_irq_sets_status_and_clears_on_read() {
        let mut apu = Apu::new();
        let mem = &mut |_| 0;
        apu.write(0x4017, 0x00, mem);
        apu.clock(40_000, mem);
        assert!(apu.irq_pending());
        assert_ne!(apu.read_status(mem) & 0x40, 0);
        assert!(!apu.irq_pending());
    }

    #[test]
    fn capture_produces_expected_sample_rate_over_one_second() {
        let mut apu = Apu::new();
        apu.clock(CPU_HZ as u64, &mut |_| 0);
        let count = apu.samples.len();
        assert!((count as i64 - 44_100).abs() < 100, "got {count} samples");
    }

    #[test]
    fn dmc_plays_a_sample_and_raises_its_irq() {
        let mut apu = Apu::new();
        let mut fetched = Vec::new();
        let mut mem = |a: u16| {
            fetched.push(a);
            0xff // all ones: the level climbs
        };
        apu.write(0x4011, 0x10, &mut mem);
        apu.write(0x4010, 0x8f, &mut mem); // IRQ on, fastest rate (54 cycles)
        apu.write(0x4012, 0x01, &mut mem); // $C040
        apu.write(0x4013, 0x01, &mut mem); // 17 bytes
        apu.write(0x4015, 0x10, &mut mem);
        assert_ne!(apu.read_status(&mut mem) & 0x10, 0, "sample playing");
        // 17 bytes x 8 bits x 54 cycles, and some slack.
        apu.clock(17 * 8 * 54 + 1000, &mut mem);
        assert!(apu.irq_pending());
        let status = apu.read_status(&mut mem);
        assert_eq!(status & 0x90, 0x80, "done, IRQ flagged");
        assert!(apu.dmc.level > 0x10 + 100);
        drop(mem);
        assert_eq!(fetched.len(), 17);
        assert_eq!(fetched[0], 0xc040);
        assert_eq!(fetched[16], 0xc050);
    }

    #[test]
    fn frame_sequence_follows_the_hardware_steps() {
        let mut apu = Apu::new();
        let mem = &mut |_| 0;
        // Pulse 1 on, length index 1 (254), not halted: each half frame
        // takes one off.
        apu.write(0x4015, 0x01, mem);
        apu.write(0x4000, 0x00, mem);
        apu.write(0x4003, 0x08, mem);
        apu.write(0x4017, 0x00, mem);
        let length = |apu: &mut Apu| {
            apu.sync(&mut |_| 0);
            apu.pulse1.length
        };
        // Written on an even cycle: the sequence starts 3 cycles later.
        apu.clock(FRAME_HOLD_EVEN + 14912, mem);
        assert_eq!(length(&mut apu), 254);
        apu.clock(1, mem);
        assert_eq!(length(&mut apu), 253, "first half frame at 3 + 14913");
        apu.clock(29829 - 14913, mem);
        assert_eq!(length(&mut apu), 252, "second at 3 + 29829");
        assert!(apu.irq_pending(), "4-step mode flags the frame IRQ");
        // 5-step mode clocks the length counter at once; bit 6 clears the
        // IRQ, and 5-step mode raises none.
        apu.write(0x4017, 0xc0, mem);
        assert_eq!(length(&mut apu), 251);
        assert!(!apu.irq_pending());
        apu.write(0x4017, 0x80, mem);
        apu.clock(100_000, mem);
        apu.sync(mem);
        assert!(!apu.irq_pending());
    }
}
