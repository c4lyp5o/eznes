# eznes

A Nintendo Entertainment System emulator written from scratch in Rust. One crate,
one binary, a software renderer, and no runtime dependency on another emulator.

## Build and run

```sh
cargo build --release
./target/release/eznes --rom game.nes --frames 60 --dump frame.png
```

Save states work headless too, and resume is byte-identical to an
uninterrupted run:

```sh
./target/release/eznes --rom game.nes --frames 10 --save-state s.state
./target/release/eznes --rom game.nes --load-state s.state --frames 5 --dump out.png
```

The default build is headless. To open the self-drawn front end (launcher,
ROM browser, pause menu, save states, screenshots) on a machine with a display:

```sh
cargo build --release --features window
./target/release/eznes --ui                  # launcher
./target/release/eznes --rom game.nes --ui   # boot straight in
```

The front end is the same kind as ezps2's: its own 5x7 bitmap font and
widgets drawn into the framebuffer, no GUI toolkit in the default build.
`--window` still gives the plain nearest-neighbour presenter without UI.

The ROM is not included. Use a legally obtained iNES/NES 2.0 image.

## Current hardware support

- 6502 CPU, including NMI/IRQ and the NMOS indirect-JMP page-wrap bug.
- PPU registers, nametable/palette memory, background and sprite rendering.
- APU pulse, triangle, noise, frame-counter IRQ, and mono sample capture.
- Cartridge mappers 0 (NROM), 1 (MMC1), 2 (UxROM), 3 (CNROM), and 4 (MMC3).
- Battery-backed 8 KiB PRG RAM when the iNES header requests it.
- Save states (all hardware state + mapper state + RAM) in the front end.

Timing is cycle-driven but not a cycle-exact PPU/APU model. The first goal is
correct game execution and deterministic frames, not cycle-perfect raster tricks.
See `docs/ARCHITECTURE.md` for the module contracts.

## Front-end keys

In the window: arrows + Enter/Esc navigate menus, mouse works too. While
playing: arrows = D-pad, X = A, Z = B, Enter = Start, Backspace = Select,
Esc = pause menu. Settings live in `~/.config/eznes/ui.conf`, save slots in
`~/.config/eznes/states/<rom>-slotN.state`, screenshots in
`~/.config/eznes/screens/`.

## Tests

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo test --features window
```

Tests use synthetic ROM images; no game ROM is needed.
