# eznes developer guide

How to build eznes, test it, find your way around the code and cut a release.
[README.md](README.md) is for players.

## Build from source

You need [Rust](https://rustup.rs), the current stable release. On Linux you also need the
window libraries:

```bash
sudo apt install pkg-config libx11-dev libxcursor-dev libxrandr-dev libxi-dev libxkbcommon-dev libwayland-dev
```

Build and start the game window:

```bash
cargo build --release --features window
./target/release/eznes
```

`--rom my-game.nes --ui` starts a game straight away.

Sound on Windows goes through WASAPI (`cpal`). On Linux it is piped to
`pacat`, `pw-cat` or `aplay`, so nothing is linked for it. macOS has no sound
yet.

### Without a window

The default build has no window and no GUI libraries. It runs a game for a
number of frames and writes what it made:

```bash
cargo build --release
./target/release/eznes --rom my-game.nes --frames 600 --dump frame.png --wav sound.wav
```

The same inputs give the same bytes, every time. Save states work here too,
and a resumed run matches an uninterrupted one byte for byte:

```bash
./target/release/eznes --rom my-game.nes --frames 10 --save-state s.state
./target/release/eznes --rom my-game.nes --load-state s.state --frames 5 --dump out.png
```

`--filter xbr --dump-scale 4` writes the picture through a filter.
`--window` opens a plain game window without menus. `eznes --help` lists
every option.

### Android

You need the Android SDK with NDK 27, JDK 17 or newer, Gradle 8.14 and
[cargo-ndk](https://github.com/bbqsrc/cargo-ndk).

1. Add the Android targets and cargo-ndk:

   ```bash
   rustup target add aarch64-linux-android x86_64-linux-android
   cargo install cargo-ndk --locked
   ```

2. Build the APK:

   ```bash
   cd android
   gradle assembleRelease
   ```

You should see `BUILD SUCCESSFUL`. The APK is
`android/app/build/outputs/apk/release/app-release.apk`. Gradle runs cargo-ndk
first, for 64-bit Arm phones and x86_64 emulators.

The APK is signed with your own key when `android/keystore.properties`
exists. It names the key file and its passwords, one per line:
`storeFile=/home/you/keys/upload.jks`, `storePassword=…`, `keyAlias=…`,
`keyPassword=…`. Without it the APK is signed with your debug key. Git
ignores both files.

## Test

```bash
cargo test
cargo test --features window
cargo clippy --all-targets -- -D warnings
cargo clippy --all-targets --features window -- -D warnings
```

The Android app's logic is plain Rust and its tests run on any computer:

```bash
cd android
cargo test
cargo clippy --all-targets -- -D warnings
cargo clippy --target aarch64-linux-android -- -D warnings
```

CI runs all of these on Linux, Windows and macOS. The tests build their own
tiny ROM images, so no game is needed. Never commit a game ROM, or a picture
or sound made from one.

## How the code fits together

`src/` is one crate: the library (`eznes::…`) and the `eznes` program.

| Module | Holds |
| --- | --- |
| `cartridge` | iNES and NES 2.0 headers, the mappers' bank switching, PRG RAM and mapper IRQs |
| `cpu` | The 6502, through a small `CpuBus` trait |
| `ppu` | The picture chip: registers, nametables, palette, sprites, rendering a line at a time |
| `apu` | The sound chip: pulse, triangle, noise and DMC channels, the frame sequencer, output filters |
| `machine` | The CPU's address bus, controllers, DMA, and timing between the chips |
| `rom` | Reading a ROM file, plain or from a zip (its own DEFLATE decoder and CRC-32) |
| `state`, `rewind` | Save states, and the snapshots rewind steps back through |
| `frame`, `present`, `fb` | The finished picture, the plain window, and the `0x00RRGGBB` surface menus draw on |
| `video` | Picture filters, on the CPU across threads |
| `pace` | Holding the game to a frame rate, and the fast-forward speeds |
| `ui` | The menus and front end: `font`, `draw`, `widgets`, `config`, `audio`, `pad`, `gamepad`, and `app` behind `--features window` |

Each chip owns its state; only `machine` connects them. The CPU bus is a trait
so CPU tests can use a fake bus. The PPU reads cartridge graphics through a
`ChrBus` and never owns the cartridge.

`android/` is a separate Cargo workspace and Gradle project.
`android/src/app.rs` is the whole app as a state machine with no Android in
it: touch, keys and file picks go in, a picture and sound come out. `layout`
places the touch buttons, `overlay` draws them, `store` keeps files, and
`platform` is the Android side (event loop, window, sound). `EzActivity.java`
adds full screen, the file picker and the Back button.

### Timing

The PPU runs three dots per CPU cycle. Each CPU bus access is one cycle, and
a PPU register access first brings the PPU up to that cycle. Between the few
dots per line that do anything, the PPU skips ahead. The APU counts cycles
until the CPU touches it or its next event, then catches up in one step.

### Save states

`Machine::save()` returns a versioned blob (`EZNESST3`). It starts with a
fingerprint of the ROM, so a state never loads into another game. The ROM
itself is not stored. `Machine::load()` checks everything it reads and refuses
truncated or foreign data. Older `EZNESST2` states still load.

## Which games run

Games run when eznes has their cartridge's mapper: 0 (NROM), 1 (MMC1), 2
(UxROM), 3 (CNROM), 4 (MMC3), 7 (AxROM), 9 (MMC2), 10 (MMC4), 11 (Color
Dreams), 34 (BNROM, NINA-001), 66 (GxROM) and 71 (Camerica). Together these
cover most of the licensed library, Super Mario Bros. 1 to 3, Zelda, Metroid
and Mega Man among them. Any other mapper is refused when the game loads, with
its number in the message.

### Accuracy

eznes is checked against the community test ROMs
([christopherpow/nes-test-roms](https://github.com/christopherpow/nes-test-roms)):

| Suite | Passes |
| --- | --- |
| nestest (log compare, unofficial opcodes included) | all 8991 instructions |
| blargg instr_test-v5 | 16 / 16 |
| blargg instr_timing | 2 / 2 |
| blargg instr_misc | 4 / 4 |
| bisqwit cpu_dummy_reads | 1 / 1 |
| bisqwit cpu_dummy_writes | 2 / 2 |
| blargg cpu_interrupts_v2 | 1 / 5 |
| blargg ppu_vbl_nmi | 6 / 10 |
| blargg sprite_hit_tests | 11 / 11 |
| blargg sprite_overflow_tests | 3 / 5 |
| blargg apu_test | 8 / 8 |
| blargg apu 2005 | 7 / 11 |
| blargg mmc3_test_2 | 5 / 6 (test 6 is the other MMC3 revision) |
| blargg ppu_tests 2005 | 4 / 5 |
| blargg ppu_open_bus | 1 / 1 |
| bisqwit test_ppu_read_buffer | 1 / 1 |

The failures are timing inside one CPU instruction (interrupt latency, NMI to
the exact dot) and the hardware's sprite-overflow bug. Games rarely depend on
them. The DMC's DMA stalls are not modelled. Sound is mono.

### Speed

About 2,500 frames per second without a window on one core (Super Mario
Bros. 3 with sound), so 60 frames leave plenty of room for filters. At 4x on
four cores, FSR takes about 13 ms a frame, xBR about 7 ms and NTSC about 4 ms.

## Release

1. Set the new version in `Cargo.toml` and `android/Cargo.toml`, then refresh
   the lockfiles:

   ```bash
   cargo update -p eznes --offline
   (cd android && cargo update -p eznes -p eznes-android --offline)
   ```

2. In `CHANGELOG.md`, move what is under `## [Unreleased]` to a new
   `## [X.Y.Z] - YYYY-MM-DD` section. It becomes the release notes.
3. Build every platform without publishing: run the **release** workflow by
   hand from the Actions tab, or:

   ```bash
   gh workflow run release.yml --ref master
   ```

4. When it passes, tag and push:

   ```bash
   git tag vX.Y.Z
   git push origin vX.Y.Z
   ```

You should see a release with Windows, Linux (x86_64 and arm64), macOS (Arm
and Intel) and Android files, plus `SHA256SUMS`.

The Android APK is signed with the release key when the repository has four
secrets: `ANDROID_KEYSTORE_BASE64` (the `.jks` file, base64), and
`ANDROID_STORE_PASSWORD`, `ANDROID_KEY_ALIAS` and `ANDROID_KEY_PASSWORD`.
Keep the key safe: an APK signed with another key cannot update an installed
one.
