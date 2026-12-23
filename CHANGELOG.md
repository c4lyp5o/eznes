# Changelog

## 0.1.0

First release.

### Emulation

- CPU: every official and unofficial 6502 opcode with exact cycle counts,
  the dummy reads and double writes the real chip makes, and interrupt
  polling before an instruction's last cycle (nestest matches all 8991
  instructions).
- PPU: a per-line renderer whose register accesses see the PPU at their
  own cycle; the $2002/vblank race, NMI enable edge and delay, the
  odd-frame short line, sprite 0 hit at its own dot, sprite overflow, and
  open-bus reads.
- APU: all five channels (pulse, triangle, noise, DMC), the frame
  sequencer in both modes, and the console's output filters.
- Mappers 0 (NROM), 1 (MMC1), 2 (UxROM), 3 (CNROM), 4 (MMC3, scanline IRQ
  to the PPU dot), 7 (AxROM), 9 (MMC2), 10 (MMC4), 11 (Color Dreams), 34
  (BNROM, NINA-001), 66 (GxROM) and 71 (Camerica).
- iNES and NES 2.0 headers; old dumps with junk in header bytes 12-15
  ("DiskDude!") get the right mapper; zipped ROMs load directly.
- Results against the standard test ROMs are listed in the README.

### Front end (`--features window`)

- Launcher with the last five games, a ROM browser (folders, `.nes` and
  `.zip` only) and a pause menu, all usable by keyboard, mouse or gamepad.
- Picture filters: sharp pixels, Scale2x, xBR, AMD FidelityFX FSR 1 (EASU
  + RCAS, ported to the CPU), a CRT look and NTSC composite. Choose under
  Filter in the menus or with F2.
- Rewind: hold R (or LB on a pad) to go back up to 15 seconds.
- Hold Tab (or RB) to fast-forward; F5/F9 quick save/load; four save-state
  slots per game; F12 screenshot; P pause.
- Frame-rate cap: 60 (real speed), 120, 240, 30 or off.
- Gamepads: XInput on Windows, evdev on Linux, no extra libraries. Back +
  Start opens the pause menu.
- Games' battery-backed saves are kept in `saves/<rom>.sav`.
- Sound through WASAPI on Windows and the desktop's own player on Linux.

### Android

- An APK for phones (arm64) and emulators (x86_64), Android 8.0 or newer.
- Touch controls laid out for portrait and landscape, or a gamepad.
- Games picked with the system file picker and kept in a list. Pause menu
  with save states, reset, the picture filters and sound. Your place is
  kept when the app is left.

### Headless

- Run a ROM for N frames and write a PNG (optionally upscaled through a
  filter), a WAV and/or a save state. The same inputs give the same bytes.

### Speed

- About 2,500 frames per second headless on one core (Super Mario Bros. 3
  with sound): bank tables, an event-driven PPU, a per-line renderer with
  a SIMD palette lookup (SSSE3, when the CPU has it), and a lazy APU with
  an exact integer sample clock.
