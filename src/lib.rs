//! eznes — a Nintendo Entertainment System emulator written from scratch.
//!
//! The crate is deliberately split into hardware blocks. The binary is only a
//! thin CLI/presenter over [`machine::Machine`].

pub mod apu;
pub mod cartridge;
pub mod cli;
pub mod cpu;
pub mod fb;
pub mod frame;
pub mod machine;
pub mod pace;
pub mod ppu;
pub mod rewind;
pub mod rom;
pub mod state;
pub mod ui;
pub mod video;

// `present` is always compiled: headless builds return an explicit error from
// `run_window`, and `--features window` enables the real presenter.
pub mod present;
