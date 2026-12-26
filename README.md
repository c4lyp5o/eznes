# eznes

eznes plays Nintendo Entertainment System (NES) games on your computer or
Android phone. It is one small program with nothing else to install. You
bring the games: eznes does not come with any.

[![CI](https://github.com/c4lyp5o/eznes/actions/workflows/ci.yml/badge.svg)](https://github.com/c4lyp5o/eznes/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

## What it does

- **Runs most of the NES library.** eznes has the cartridge chips (mappers)
  behind most licensed games. See [which games run](DEVELOPER.md#which-games-run).
- **Speeds games up.** Fast-forward at 2, 4 or 8 times normal speed, for the
  slow parts.
- **Keeps your progress.** In-game saves are kept as you play. Save states
  freeze the game at any moment, and Android carries on where you left off.
- **Rewinds.** Hold a key to go back up to 15 seconds (on a computer).
- **Picture filters.** Sharp pixels, smoothed pixel art (Scale2x, xBR), AMD
  FSR 1, an old TV (CRT) or a composite cable (NTSC).
- **Keyboard, mouse, gamepad or touch.** Xbox, PlayStation, Switch Pro and
  8BitDo pads work without setup.

## Quick start

### What you need

- A computer with Windows 10 or 11, Linux from 2022 or newer (such as Ubuntu
  22.04 or Debian 12; on arm64 from 2024, such as Ubuntu 24.04), or macOS 11 or
  newer; or an Android phone with Android 8.0 or newer.
- A game: a ROM file (`.nes`, or a `.zip` with a `.nes` inside) of a game you
  own.

### 1. Get eznes

Pick one:

- **[Windows](#windows)**
- **[Linux](#linux)**
- **[macOS](#macos)**
- **[Android](#android)**

#### Windows

1. Open the [latest release](https://github.com/c4lyp5o/eznes/releases/latest).
2. Download `eznes-vX.Y.Z-windows-x86_64.zip`.
3. Right-click the zip, choose **Extract All**, then **Extract**.
4. Open the new folder and double-click `eznes.exe`.

Windows may say *Windows protected your PC*, because eznes is not signed by
Microsoft. Click **More info**, then **Run anyway**.

#### Linux

This gets the latest release for your PC, checks it and starts it:

```bash
VER=$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/c4lyp5o/eznes/releases/latest | sed 's|.*/v||')
NAME=eznes-v${VER}-linux-$(uname -m | sed 's/aarch64/arm64/')
curl -fsSLO https://github.com/c4lyp5o/eznes/releases/download/v$VER/$NAME.tar.gz
curl -fsSLO https://github.com/c4lyp5o/eznes/releases/download/v$VER/SHA256SUMS
grep " $NAME.tar.gz\$" SHA256SUMS | sha256sum -c
tar xzf $NAME.tar.gz
./$NAME/eznes
```

You should see `eznes-v….tar.gz: OK`, then the eznes window.

Sound plays through your desktop's own player (`pacat`, `pw-cat` or `aplay`),
which most desktops already have.

#### macOS

This gets the latest release for your Mac, checks it and starts it:

```bash
VER=$(curl -fsSLI -o /dev/null -w '%{url_effective}' https://github.com/c4lyp5o/eznes/releases/latest | sed 's|.*/v||')
NAME=eznes-v${VER}-macos-$(uname -m)
curl -fsSLO https://github.com/c4lyp5o/eznes/releases/download/v$VER/$NAME.tar.gz
curl -fsSLO https://github.com/c4lyp5o/eznes/releases/download/v$VER/SHA256SUMS
grep " $NAME.tar.gz\$" SHA256SUMS | shasum -a 256 -c
tar xzf $NAME.tar.gz
./$NAME/eznes
```

You should see `eznes-v….tar.gz: OK`, then the eznes window. On macOS, eznes
plays without sound for now.

#### Android

1. On your phone, open the
   [latest release](https://github.com/c4lyp5o/eznes/releases/latest).
2. Tap `eznes-vX.Y.Z-android.apk` to download it.
3. Open the download. If Android asks, allow your browser to install apps.
4. Tap **Install**, then **Open**.

### 2. Start a game

On a computer:

1. Click **Choose a game...**.
2. Go to the folder with your games: **Enter** opens a folder, **Backspace**
   goes up one.
3. Choose a `.nes` or `.zip` file.

On Android:

1. Tap **+ Add a game...**.
2. Pick a `.nes` or `.zip` file from your phone.

You should see the game's title screen. eznes remembers the game, so next time
it is in the list.

Not working? See [Not working?](#not-working)

## Play

### On a computer

| Key | Does |
| --- | --- |
| Arrows | D-pad |
| X / Z | A / B |
| Enter / Backspace | Start / Select |
| F | Speed: normal, x2, x4, x8 |
| Tab (hold) | Fast-forward, as fast as your computer goes |
| R (hold) | Rewind, up to 15 seconds |
| F5 / F9 | Quick save / quick load |
| F2 | Next picture filter |
| F12 | Screenshot |
| Esc or P | Menu |

Menus take the arrows, Enter and Esc, or the mouse. **Controls** in the menu
lists every key.

A gamepad works without setup. The D-pad or left stick moves. The bottom and
left buttons are B, the right and top buttons are A. Hold LB to rewind and RB
to fast-forward. **Back + Start** opens the menu.

### On Android

- **D-pad, A and B** play the game. Slide between A and B to press both.
- **START** and **SELECT** are the console's own buttons.
- **>>** speeds the game up. Tap it again for x4, x8 and back to normal.
- **MENU**, or your phone's Back gesture, pauses the game.

A Bluetooth or USB gamepad works too, and the touch buttons hide while you use
it. Its shoulder buttons step the speed.

The first game you start shows **How to play**. It is in the menu if you want
it again.

## Speed up a game

Fast-forward makes the slow parts quick: walking, grinding, long intros.

1. Press **F** on a computer, or tap **>>** on Android.
2. Press or tap again to go from x2 to x4, then x8, then back to normal.

You should see the speed in the status bar (computer) or on the button
(Android). Sound is off while the game runs fast, and comes back at normal
speed. Each game starts at normal speed.

## Save your progress

- **In-game saves.** Games that save on the cartridge, like The Legend of
  Zelda, save as they did on the console. eznes writes the save within two
  seconds.
- **Save states** freeze the whole game at one moment. Open the menu and
  choose **Save state**. **Load state** goes back to it. A computer has four
  slots per game; F5 and F9 use slot 1. Android has one per game.
- **Leaving Android keeps your place.** Next time, the game starts where you
  were.

## Change the picture

Open the menu and choose **Filter**, or press **F2** on a computer.

| Filter | Looks like |
| --- | --- |
| Sharp pixels | The game as drawn: square pixels. The default. |
| Scale2x | Rounder diagonals, still sharp. |
| xBR smooth | Smooth curves with clean edges. The best fit for pixel art. |
| FSR 1 (AMD) | AMD FidelityFX Super Resolution 1. Soft on pixel art. |
| CRT | An old TV: scanlines and a slight glow. |
| NTSC composite | A composite cable: softer edges with the colour fringes NES artists drew for. |

On a computer, filters look best at **Window size** 1024x960 or larger.

## Where your files are

| | Windows | Linux and macOS |
| --- | --- | --- |
| Settings | `%LOCALAPPDATA%\eznes\ui.conf` | `~/.config/eznes/ui.conf` |
| In-game saves | `%LOCALAPPDATA%\eznes\saves\` | `~/.config/eznes/saves/` |
| Save states | `%LOCALAPPDATA%\eznes\states\` | `~/.config/eznes/states/` |
| Screenshots | `%LOCALAPPDATA%\eznes\screens\` | `~/.config/eznes/screens/` |

Android keeps your games and saves inside the app. Uninstalling eznes deletes
them.

## Not working?

| You see | Do this |
| --- | --- |
| *Windows protected your PC* | Click **More info**, then **Run anyway**. eznes is not signed by Microsoft. |
| macOS says eznes *cannot be opened* | You downloaded it with a browser. Run `xattr -d com.apple.quarantine eznes` in the eznes folder, or use the commands in [macOS](#macos). |
| *ROM: mapper N is not implemented* | The game uses a cartridge chip eznes does not have yet. See [which games run](DEVELOPER.md#which-games-run). |
| *ROM: not an iNES image* | The file is not a NES ROM, or it is damaged. Get a clean copy. |
| *ROM: … zip: no .nes file inside* | The zip has no `.nes` file. Check what is in it. |
| *Not a ROM this can run* (Android) | The same as the *ROM:* rows above. eznes does not keep the file. |
| *No sound: none of pacat, pw-cat, aplay works here* (Linux) | Install your desktop's sound tools, for example `sudo apt install pulseaudio-utils`. |
| Android: *App not installed* | An older eznes signed with another key is on the phone. Uninstall it first. This deletes its saves. |
| The game runs slowly | Choose **Sharp pixels**, or a smaller **Window size**. |

Still stuck? [Open an issue](https://github.com/c4lyp5o/eznes/issues) with
the message you see.

## How it works

eznes is written from scratch in Rust: the console's processor, its picture
and sound chips, and its own menus. [DEVELOPER.md](DEVELOPER.md) covers
building from source, the command line, how the parts fit together and how
accurate eznes is.

## Licence

MIT. See [LICENSE](LICENSE). The FSR 1 and xBR filters are ports of
MIT-licensed code; their notices are in [THIRD_PARTY.md](THIRD_PARTY.md).
