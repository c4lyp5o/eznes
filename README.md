# eznes

A Nintendo Entertainment System emulator written from scratch in Rust. One
crate, one binary, a software renderer, its own UI toolkit, and no runtime
dependency on another emulator.

- **Fast**: about 2,300 frames per second headless on one core (Super Mario
  Bros. 3 with sound), so even the heaviest picture filter leaves plenty of
  headroom at 60.
- **Picture filters**: sharp pixels, Scale2x, xBR, AMD FidelityFX FSR 1, a
  CRT look (scanlines, aperture grille) and NTSC composite.
- **Front end**: launcher with recent games, ROM browser, pause menu, four
  save-state slots per game, quick save/load, rewind, fast-forward,
  screenshots, frame-rate cap, mouse
  and gamepad support, battery saves. Settings persist.
- **Headless**: run a ROM for N frames and dump a PNG, a WAV and/or a save
  state. Deterministic: the same inputs give the same bytes.

The ROM is not included. Use a legally obtained iNES/NES 2.0 image; zipped
ROMs load directly.

## Build and run

```sh
cargo build --release --features window
./target/release/eznes                       # launcher
./target/release/eznes --rom game.nes --ui   # boot straight in
```

Sound: Windows plays through WASAPI (`cpal`). Linux pipes to the desktop's
own player (`pacat`, `pw-cat` or `aplay`), so nothing extra is linked. macOS
runs without sound for now.

The default build (no features) is headless and has no GUI dependencies:

```sh
cargo build --release
./target/release/eznes --rom game.nes --frames 600 --dump frame.png --wav out.wav
./target/release/eznes --rom game.nes --frames 600 --dump big.png --filter xbr --dump-scale 4
```

Save states work headless too, and resuming is byte-identical to an
uninterrupted run:

```sh
./target/release/eznes --rom game.nes --frames 10 --save-state s.state
./target/release/eznes --rom game.nes --load-state s.state --frames 5 --dump out.png
```

`--window` opens a plain game window without the UI (`--scale`, `--filter`
and `--fps` apply). `eznes --help` lists every option.

## Keys

| Key | In game |
| --- | --- |
| Arrows | D-pad |
| X / Z | A / B |
| Enter / Backspace | Start / Select |
| Tab (hold) | Fast-forward |
| R (hold) | Rewind (up to 15 seconds) |
| F5 / F9 | Quick save / quick load (slot 1) |
| F2 | Next picture filter |
| F12 | Screenshot |
| Esc or P | Pause menu |

Menus take arrows, Enter and Esc, or the mouse.

**Gamepads** work without setup: XInput pads (Xbox and compatibles) on
Windows, and any pad the kernel reports as a gamepad on Linux (Xbox,
PlayStation, Switch Pro, 8BitDo...). D-pad or left stick move; the bottom
and left face buttons are NES B, the right and top NES A; Back/Select and
Start are Select and Start. Hold LB to rewind and RB to fast-forward.
**Back + Start** opens the pause menu. In menus,
A or Start chooses and B goes back. Older DirectInput-only pads on Windows
are not supported.

Settings live in `ui.conf`, with save slots in `states/`, games' own
battery saves in `saves/` (written within two seconds of a change, and on
exit) and screenshots in `screens/`, under `%LOCALAPPDATA%\eznes` on Windows and
`$XDG_CONFIG_HOME/eznes` (usually `~/.config/eznes`) elsewhere.

## Picture filters

Pick one under **Picture** in the pause menu (or press F2). From window scale
2 up, the game is filtered at four times its size while menus and text stay
crisp.

| Filter | What it does |
| --- | --- |
| Sharp pixels | Plain nearest-neighbour. The default. |
| Scale2x | Rounds diagonal stair steps by copying neighbours. Never blurs. |
| xBR smooth | Hyllian's edge-directed xBR: smooth curves with clean edges. The best fit for pixel art. |
| FSR 1 (AMD) | AMD FidelityFX Super Resolution 1 (edge-adaptive upscale plus contrast-adaptive sharpening), ported to the CPU. Made for 3D scenes, so on pixel art it reads as soft. |
| CRT | Scanlines whose width follows brightness, an aperture grille and a little horizontal glow, mixed in linear light. |
| NTSC composite | The picture as a composite TV decoded it: each pixel's colour on the 3.58 MHz subcarrier at the NES's own timing (8 samples per pixel, the phase stepping each line), then filtered like a TV. Flat colours stay true; edges soften and pick up the colour fringes NES artists drew for. |

All filters run on the CPU, split across threads. At 4x on a four-core
machine the heaviest (FSR) takes about 13 ms per frame, xBR about 7 ms and
NTSC about 4 ms.

## Hardware support

- **CPU**: the full NMOS 6502 instruction set, including every unofficial
  opcode, with correct cycle counts, NMI/IRQ (with the one-instruction
  delay after CLI, SEI and PLP) and the indirect-JMP page-wrap bug.
- **PPU**: background and sprites, 8x16 sprites, sprite 0 hit, sprite
  overflow, fine scrolling, left-column clipping. Register accesses see the
  PPU at their own bus cycle; the vblank/NMI race behaves as on hardware;
  odd frames are one dot shorter.
- **APU**: both pulse channels, triangle, noise and DMC (sampled sound),
  the exact frame sequencer in both modes, frame and DMC IRQs, and the
  console's output filters.
- **Mappers**: 0 (NROM), 1 (MMC1), 2 (UxROM), 3 (CNROM), 4 (MMC3, with a
  scanline IRQ clocked by PPU A12 like the hardware), 7 (AxROM), 9 (MMC2),
  10 (MMC4), 11 (Color Dreams), 34 (BNROM and NINA-001), 66 (GxROM) and
  71 (Camerica). Together these cover most of the licensed library. Other
  mappers are refused at load time with a clear message.
- **ROM images**: iNES and NES 2.0 headers, plain or zipped (the first
  `.nes` in the archive; a small built-in decoder, CRC-checked);
  four-screen nametables.
- **Battery RAM**: saved and loaded with the game.

### Test ROM results

Checked against the standard community test ROMs
([christopherpow/nes-test-roms](https://github.com/christopherpow/nes-test-roms)):

| Suite | Passes |
| --- | --- |
| nestest (log compare, unofficial opcodes included) | all 8991 instructions |
| blargg instr_test-v5 | 16 / 16 |
| blargg instr_timing | 2 / 2 |
| blargg instr_misc | 4 / 4 |
| bisqwit cpu_dummy_reads | 1 / 1 |
| blargg cpu_interrupts_v2 | 1 / 5 |
| blargg ppu_vbl_nmi | 6 / 10 |
| blargg sprite_hit_tests | 11 / 11 |
| blargg sprite_overflow_tests | 3 / 5 |
| blargg apu_test | 8 / 8 |
| blargg apu 2005 | 7 / 11 |
| blargg mmc3_test_2 | 4 / 6 (6 tests the other MMC3 revision) |
| blargg ppu_tests 2005 | 4 / 5 |
| blargg ppu_open_bus | 1 / 1 |
| bisqwit test_ppu_read_buffer | 1 / 1 |

The failures are timing within a single CPU instruction (interrupt
latency, NMI timing to the dot, the double write of read-modify-write
instructions) and the hardware's sprite-overflow evaluation bug. Games
rarely depend on these.

## Tests

```sh
cargo test
cargo test --features window
cargo clippy --all-targets -- -D warnings
```

The tests use synthetic ROM images; no game ROM is needed. See
`docs/ARCHITECTURE.md` for how the parts fit together.

## Licence

MIT (see `LICENSE`). The FSR 1 and xBR filters are ports of MIT-licensed
code; their notices are in `THIRD_PARTY.md`.
