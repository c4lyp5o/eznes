//! NTSC RP2A03 APU: pulse, triangle and noise channels with a frame counter.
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

const CPU_HZ: f64 = 1_789_773.0;
const SAMPLE_HZ: f64 = 44_100.0;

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

    fn clock_timer(&mut self) {
        if self.timer == 0 {
            self.timer = self.timer_period;
            self.duty_pos = (self.duty_pos + 1) & 7;
        } else {
            self.timer -= 1;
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

#[derive(Clone, Debug)]
pub struct Apu {
    pulse1: Pulse,
    pulse2: Pulse,
    triangle: Triangle,
    noise: Noise,
    frame_counter: u64,
    five_step: bool,
    irq_inhibit: bool,
    frame_irq: bool,
    pulse1_enabled: bool,
    pulse2_enabled: bool,
    triangle_enabled: bool,
    noise_enabled: bool,
    cycle_accumulator: f64,
    pub samples: Vec<i16>,
    pub capture: bool,
    cpu_cycles: u64,
    apu_cycle: u64,
}

impl Apu {
    pub fn new() -> Self {
        Self {
            pulse1: Pulse::new(),
            pulse2: Pulse::new(),
            triangle: Triangle::new(),
            noise: Noise::new(),
            frame_counter: 0,
            five_step: false,
            irq_inhibit: false,
            frame_irq: false,
            pulse1_enabled: false,
            pulse2_enabled: false,
            triangle_enabled: false,
            noise_enabled: false,
            cycle_accumulator: 0.0,
            samples: Vec::new(),
            capture: true,
            cpu_cycles: 0,
            apu_cycle: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    pub fn write(&mut self, addr: u16, value: u8) {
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
            }
            0x4017 => {
                self.five_step = value & 0x80 != 0;
                self.irq_inhibit = value & 0x40 != 0;
                if self.irq_inhibit { self.frame_irq = false; }
                self.frame_counter = 0;
            }
            _ => {}
        }
    }

    pub fn read_status(&mut self) -> u8 {
        let mut value = 0u8;
        if self.pulse1.enabled && self.pulse1.length > 0 { value |= 1; }
        if self.pulse2.enabled && self.pulse2.length > 0 { value |= 2; }
        if self.triangle.enabled && self.triangle.length > 0 { value |= 4; }
        if self.noise.enabled && self.noise.length > 0 { value |= 8; }
        if self.frame_irq { value |= 0x40; }
        self.frame_irq = false;
        value
    }

    pub fn irq_pending(&self) -> bool {
        self.frame_irq && !self.irq_inhibit
    }

    pub fn clock(&mut self, cpu_cycles: u64) {
        self.cpu_cycles += cpu_cycles;
        while self.apu_cycle < self.cpu_cycles {
            self.apu_cycle += 1;
            self.tick_one();
        }
    }

    fn tick_one(&mut self) {
        // Pulse timers increment every APU cycle (CPU/2), triangle and noise
        // once per CPU cycle with their own half-rate periods. All channel
        // outputs are sampled at 44.1 kHz.
        if self.apu_cycle & 1 == 0 {
            self.pulse1.clock_timer();
            self.pulse2.clock_timer();
        }
        self.triangle.clock_timer();
        self.noise.clock_timer();

        self.frame_counter += 1;
        // Frame sequencer: quarter frames at 240 Hz, half frames at 120 Hz.
        let quarter = if self.five_step { 37282 } else { 7457 } as u64;
        if self.frame_counter.is_multiple_of(quarter) {
            self.pulse1.clock_envelope();
            self.pulse2.clock_envelope();
            self.pulse1.clock_sweep();
            self.pulse2.clock_sweep();
            self.noise.clock_envelope();
            self.triangle.clock_linear();
        }
        let half = quarter * 2;
        if self.frame_counter.is_multiple_of(half) {
            self.pulse1.clock_length();
            self.pulse2.clock_length();
            self.triangle.clock_length();
            self.noise.clock_length();
        }
        if !self.five_step && self.frame_counter.is_multiple_of(29829) && !self.irq_inhibit {
            self.frame_irq = true;
        }

        if self.capture {
            self.cycle_accumulator += SAMPLE_HZ / CPU_HZ;
            if self.cycle_accumulator >= 1.0 {
                self.cycle_accumulator -= 1.0;
                let sample = self.mix();
                self.samples.push(sample);
            }
        }
    }

    fn mix(&self) -> i16 {
        let p1 = self.pulse1.output() as i32;
        let p2 = self.pulse2.output() as f64 * 0.8;
        let tri = self.triangle.output() as i32;
        let noise = self.noise.output() as i32;
        let pulse_out = if p1 + (p2 as i32) > 0 {
            95.88 / (8128.0 / (p1 as f64 + p2) + 100.0)
        } else {
            0.0
        };
        let tnd = tri as f64 / 8227.0 + noise as f64 / 12241.0;
        let tnd_out = if tnd > 0.0 { 159.79 / (1.0 / tnd + 100.0) } else { 0.0 };
        let mixed = (pulse_out + tnd_out) * 2.0;
        ((mixed - 0.0) * 32767.0).clamp(i16::MIN as f64, i16::MAX as f64) as i16
    }

    pub fn drain_samples(&mut self) -> Vec<i16> {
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

    pub fn save(&self, w: &mut crate::state::Writer) {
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
        w.u64(self.cycle_accumulator.to_bits());
    }

    pub fn load(&mut self, r: &mut crate::state::Reader) -> Result<(), String> {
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
        self.cycle_accumulator = f64::from_bits(r.u64()?);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_reports_active_pulse_length() {
        let mut apu = Apu::new();
        apu.write(0x4015, 0x01);
        apu.write(0x4000, 0x80);
        apu.write(0x4002, 0x80);
        apu.write(0x4003, 0x08);
        assert_eq!(apu.read_status() & 1, 1);
        apu.write(0x4015, 0x00);
        assert_eq!(apu.read_status() & 1, 0);
    }

    #[test]
    fn frame_irq_sets_status_and_clears_on_read() {
        let mut apu = Apu::new();
        apu.write(0x4017, 0x00);
        apu.clock(40_000);
        assert!(apu.irq_pending());
        assert_ne!(apu.read_status() & 0x40, 0);
        assert!(!apu.irq_pending());
    }

    #[test]
    fn capture_produces_expected_sample_rate_over_one_second() {
        let mut apu = Apu::new();
        apu.clock(CPU_HZ as u64);
        let count = apu.samples.len();
        assert!((count as i64 - 44_100).abs() < 100, "got {count} samples");
    }
}
