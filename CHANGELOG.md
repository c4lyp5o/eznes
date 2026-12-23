# Changelog

## 0.2.0

### New

- Picture filters: Scale2x, xBR, AMD FidelityFX FSR 1 (EASU + RCAS, ported
  to the CPU), a CRT look and NTSC composite. Choose under Picture in the
  menus or with F2; `--filter` for `--window`, `--dump-scale` for upscaled
  PNG dumps.
- Gamepads: XInput on Windows, evdev on Linux, no extra libraries. Back +
  Start opens the pause menu; the pad also drives the menus.
- Rewind: hold R (or LB on a pad) to go back up to 15 seconds, at twice
  real speed. Snapshots leave out the picture, so 15 seconds is ~11 MB.
- Hotkeys: hold Tab to fast-forward, F5/F9 quick save/load, F12
  screenshot, F2 next filter, P pause.
- Frame-rate cap: 60 (real speed), 120, 240, 30 or off, in the pause menu
  and as `--fps`.
- DMC channel: sampled drums and voices now play.
- Mappers 7 (AxROM), 9 (MMC2), 10 (MMC4), 11 (Color Dreams), 34 (BNROM,
  NINA-001), 66 (GxROM) and 71 (Camerica).
- Zipped ROMs load directly, from the browser and `--rom`.
- Launcher: the last five games are one press away; choosing a file in
  the browser starts it; the browser lists only folders, `.nes` and
  `.zip`; a file that will not load leaves the previous game chosen.
- NES 2.0 headers load; old dumps with junk in header bytes 12-15
  ("DiskDude!") get the right mapper.
- Every unofficial 6502 opcode. A game that used one used to stop the
  emulator.

### Fixed

- Nametable writes in vblank with rendering left on could land at the
  start of the row: the horizontal scroll copy ran on vblank lines too.
  Games that update a status bar or text this way lost letters.
- An IRQ pending at CLI now waits one instruction, and one arriving
  just as SEI or PLP sets I still gets in, as on hardware.
- The CPU makes the 6502's dummy reads: indexed addressing that crosses a
  page, and every indexed store and read-modify-write, first reads the
  address before the carry. Registers that react to reads ($2002, $2007,
  $4015, controllers) see them as on hardware. Read-modify-write
  instructions write the old value back before the new one, and MMC1
  ignores the second of such back-to-back writes, as the real chip does.
- Reading a write-only PPU register, or the undriven bits of $2002 and
  palette reads, gives the last value written to the PPU (open bus),
  fading after about 600 ms; OAM attribute bytes read back without bits
  2-4.
- `--help` prints to stdout and succeeds; `--version` added.
- CPU cycle counts for all addressing modes (nestest matches all 8991
  instructions; blargg instr_timing passes).
- MMC3 scanline IRQ: clocked by PPU A12 at the hardware's fetch times and
  from $2006/$2007, fixing split screens such as Super Mario Bros. 3's
  status bar. The IRQ lands on the right PPU dot in both pattern-table
  layouts (blargg mmc3_test_2 scanline timing passes): the CPU samples the
  line before an instruction's last cycle, and A12 follows the VRAM
  address through vblank.
- MMC1 PRG mode 2 mapped the wrong bank at $8000.
- APU: the frame sequencer follows the hardware steps in both modes and
  restarts 3 or 4 cycles after a $4017 write, register accesses land on
  their own bus cycle, a $4017 write with bit 7 clocks at once, and the output goes through the
  console's filters (it used to sit on a large DC offset and clip).
- PPU: register accesses see the PPU at their own cycle; the $2002/vblank
  race; NMI enable edge and delay; the odd-frame short line; sprite 0 hit
  becomes visible at its own dot rather than at the start of the line
  (steadier status-bar splits); sprite overflow with background-only
  rendering and for sprites at Y=239.
- The front end now keeps games' battery-backed saves (`saves/<rom>.sav`).
  They used to be lost on exit.
- Four-screen carts had only two nametables.
- The Controls screen no longer closes the window.
- The pause menu keeps its width as labels change.

### Faster

- About 5.5x faster overall than 0.1 (SMB3: 435 to about 2,500 frames
  per second headless, with sound): bank tables, an event-driven PPU, a
  per-line renderer with a SIMD palette lookup (SSSE3, when the CPU has
  it), a lazy APU with an exact integer sample clock, and fewer copies
  per frame.

### Compatibility

- Save states are format 3, which stores the picture as colour indices:
  about 75 KB instead of 200 KB. Format 2 states load (the DMC starts
  silent).
- Library: `Machine::frame_rgb` is still filled after every frame by
  default; `rgb_each_frame = false` plus `refresh_rgb()` lets a front end
  skip frames it does not show.

## 0.1.0

First release: CPU, PPU, APU (pulse, triangle, noise), mappers 0-4, save
states, the launcher and pause menu, headless PNG/WAV output.
