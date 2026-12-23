//! Rewind: a snapshot of the machine every few frames, kept for a while,
//! stepped back through on request.

use std::collections::VecDeque;

use crate::machine::Machine;

/// Snapshot every this many frames.
const EVERY: u64 = 2;
/// Seconds of play kept (at 60 frames per second).
const SECONDS: u64 = 15;

pub struct Rewind {
    snaps: VecDeque<Vec<u8>>,
    keep: usize,
}

impl Rewind {
    pub fn new() -> Self {
        let keep = (SECONDS * 60 / EVERY) as usize;
        Self { snaps: VecDeque::with_capacity(keep), keep }
    }

    /// Call after each frame: keeps a snapshot every [`EVERY`] frames.
    pub fn record(&mut self, m: &Machine) {
        if !m.frames_run.is_multiple_of(EVERY) {
            return;
        }
        if self.snaps.len() == self.keep {
            self.snaps.pop_front();
        }
        self.snaps.push_back(m.snapshot());
    }

    /// Go back one snapshot and run a frame from it, so the picture is that
    /// moment's. False when there is nothing further back.
    pub fn step_back(&mut self, m: &mut Machine) -> bool {
        let Some(snap) = self.snaps.pop_back() else {
            return false;
        };
        if m.load(&snap).is_err() {
            self.snaps.clear();
            return false;
        }
        m.step_frame();
        m.apu.samples.clear();
        true
    }

    /// Forget everything (a new game, a loaded state).
    pub fn clear(&mut self) {
        self.snaps.clear();
    }

    /// Seconds that can still be rewound.
    pub fn seconds(&self) -> f64 {
        (self.snaps.len() as u64 * EVERY) as f64 / 60.0
    }
}

impl Default for Rewind {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Cartridge;

    /// NROM that counts frames in $00 from its NMI handler.
    fn counter_machine() -> Machine {
        let mut prg = vec![0xea; 0x4000];
        // $C000: enable NMI, spin. NMI at $C010: INC $00, RTI.
        let reset = [0xa9, 0x80, 0x8d, 0x00, 0x20, 0x4c, 0x05, 0xc0];
        prg[..reset.len()].copy_from_slice(&reset);
        prg[0x10..0x13].copy_from_slice(&[0xe6, 0x00, 0x40]);
        prg[0x3ffa..].copy_from_slice(&[0x10, 0xc0, 0x00, 0xc0, 0x00, 0xc0]);
        let mut rom = b"NES\x1a\x01\x01\0\0\0\0\0\0\0\0\0\0".to_vec();
        rom.extend_from_slice(&prg);
        rom.extend_from_slice(&[0; 0x2000]);
        Machine::new(Cartridge::from_ines(&rom).unwrap())
    }

    #[test]
    fn snapshots_are_small_and_step_back_in_order() {
        let mut m = counter_machine();
        let mut rw = Rewind::new();
        for _ in 0..20 {
            m.step_frame();
            rw.record(&m);
        }
        assert!(m.snapshot().len() < 32 * 1024, "{} bytes", m.snapshot().len());
        let now = m.ram[0];
        assert!(rw.step_back(&mut m));
        // Back to frame 20's snapshot, plus the frame that redraws it.
        assert_eq!(m.ram[0], now.wrapping_add(1));
        assert!(rw.step_back(&mut m));
        assert_eq!(m.ram[0], now.wrapping_sub(1));
        while rw.step_back(&mut m) {}
        assert_eq!(rw.seconds(), 0.0);
    }

    #[test]
    fn keeps_only_the_last_stretch() {
        let mut m = counter_machine();
        let mut rw = Rewind::new();
        for _ in 0..(SECONDS * 60 + 200) {
            m.step_frame();
            rw.record(&m);
        }
        assert_eq!(rw.seconds(), SECONDS as f64);
    }
}
