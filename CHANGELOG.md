# Changelog

## [Unreleased]

## [1.0.0] - 2026-12-24

First release.

### Added
- **Plays NES games on Windows, Linux, macOS and Android.** One program with
  nothing else to install. Linux and macOS come for x86_64 and Arm.
- **Runs most of the licensed library.** Mappers 0 (NROM), 1 (MMC1), 2
  (UxROM), 3 (CNROM), 4 (MMC3), 7 (AxROM), 9 (MMC2), 10 (MMC4), 11 (Color
  Dreams), 34 (BNROM, NINA-001), 66 (GxROM) and 71 (Camerica). iNES and
  NES 2.0 files load, plain or zipped.
- **Fast-forward at x2, x4 or x8.** F on a computer, the **>>** button on
  Android, a shoulder button on an Android gamepad. Tab (or RB) still runs as
  fast as the computer goes while held.
- **Keeps your progress.** In-game saves are written within two seconds.
  Four save-state slots per game on a computer, one on Android, and Android
  resumes where you left off.
- **Rewind** up to 15 seconds: hold R, or LB on a gamepad.
- **Picture filters:** sharp pixels, Scale2x, xBR, AMD FidelityFX FSR 1, CRT
  and NTSC composite.
- **Easy to start.** A launcher with your recent games and a file browser on
  a computer. A game list, touch buttons for portrait and landscape and a
  **How to play** card on Android. Gamepads work without setup.
- **Accurate where games look.** Every 6502 opcode with exact cycle counts,
  dummy reads and writes, the PPU's vblank race and open bus, and the MMC3's
  scanline IRQ to the dot. nestest matches all 8991 instructions.
- **Fast.** About 2,500 frames per second on one core without a window.
- **Runs without a window too.** Write a game's frames as PNG, its sound as
  WAV, and save states, from the command line. The same inputs give the same
  bytes.
