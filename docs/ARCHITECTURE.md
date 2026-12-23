# eznes architecture

## The module contract

Each hardware block owns its state and exposes explicit operations. The machine
is the only place that connects the blocks:

- `cartridge`: iNES parsing, PRG/CHR banking, PRG RAM and mapper IRQ.
- `cpu`: NMOS 6502 execution through a small `CpuBus` trait.
- `ppu`: register interface, nametable/palette/OAM memory and scanline rendering.
- `apu`: channel registers, frame IRQ and mono samples.
- `machine`: the CPU address bus, controller ports, DMA and block timing.
- `frame` / `present`: RGB output and optional window presentation.
- `state`: little-endian save-state writer/reader (no serde).
- `fb`: `0x00RRGGBB` surface for the UI and the window.
- `ui`: self-drawn front end (`font`, `draw`, `widgets`, `config`, `audio`,
  `pad`, and `app` behind `--features window`).

The CPU bus is deliberately a trait. CPU tests can use a tiny fake bus, while
the machine connects it to the real hardware blocks. PPU pattern reads take a
`ChrBus` so the PPU never owns the cartridge and borrows do not fight at runtime.

## Timing

The PPU runs three times per CPU cycle. A machine step executes one CPU
instruction, then advances the PPU and APU by the instruction's cycles (plus OAM
DMA). The PPU emits NMI and completed-frame events; the APU and mapper can emit
IRQ requests. Frames are rendered one scanline at a time from the current scroll,
pattern and OAM state.

## Save states

`Machine::save()` returns a versioned byte blob (`EZNESST2` magic): a
64-bit ROM fingerprint (FNV-1a of PRG+CHR), then CPU, PPU, APU, 2 KiB RAM,
controllers, mapper registers, PRG/CHR RAM and the current frame. The ROM
itself is not stored; loading a state into a different ROM is refused. `Machine::load()` validates what it reads and rejects truncated or
foreign data. Round-trip is tested pixel-for-pixel.

## Output

`Frame` contains RGB8 pixels, not the NES palette indices. PNG and window output
therefore show the same bytes. The default binary is headless; `--features window`
adds the optional `minifb` presenter.

## Scope

Mappers 0, 1, 2, 3 and 4 are implemented. Other mappers fail at load time with
an explicit message rather than silently running the wrong banks. Decimal mode
is disabled, as it is on the NES 2A03. Audio is mono and intended for emulation
and WAV capture, not a cycle-exact APU replacement.
