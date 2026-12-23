//! eznes — a Nintendo Entertainment System emulator written from scratch.

use eznes::{cartridge::Cartridge, cli::Options, machine::Machine};
use std::path::Path;

fn main() {
    if let Err(e) = run() {
        eprintln!("{e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // Asked-for help and version go to stdout and succeed.
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print!("{}", eznes::cli::USAGE);
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("eznes {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    let options = Options::parse(args.clone())?;

    // The front end: `--ui`, or no arguments at all in a window build.
    #[cfg(feature = "window")]
    if options.ui || (args.is_empty() && options.rom.is_none()) {
        #[cfg(windows)]
        hide_own_console();
        return eznes::ui::app::run(options.rom);
    }
    #[cfg(not(feature = "window"))]
    if options.ui {
        return Err("this build has no window support; rebuild with `--features window`".into());
    }

    let rom = options
        .rom
        .as_ref()
        .ok_or_else(|| "no ROM given; use `--ui` or `--rom <PATH>`".to_string())?;
    let bytes = eznes::rom::read(rom)?;
    let mut cart = Cartridge::from_ines(&bytes)?;
    if let Some(path) = &options.load_ram {
        cart.load_battery(path)?;
    }
    let mut machine = Machine::new(cart);
    // Capturing samples costs memory; keep it off unless a WAV was asked for.
    machine.apu.capture = options.wav.is_some();
    if let Some(path) = &options.load_state {
        let bytes = std::fs::read(path)
            .map_err(|e| format!("cannot read state {}: {e}", path.display()))?;
        machine
            .load(&bytes)
            .map_err(|e| format!("{}: {e}", path.display()))?;
    }

    if options.window {
        let fps = options.fps.unwrap_or(eznes::pace::NES_FPS);
        eznes::present::run_window(&mut machine, options.frames, options.scale, fps, options.filter)?;
    } else {
        let mut pacer = eznes::pace::Pacer::new(options.fps.unwrap_or(0.0));
        // Only the last frame is looked at.
        machine.rgb_each_frame = false;
        for _ in 0..options.frames {
            pacer.wait();
            machine.step_frame();
            pacer.ran(1);
        }
        machine.refresh_rgb();
        if options.frames > 0
            && let Some(path) = &options.dump {
                eznes::frame::write_scaled_png(path, &machine.frame_rgb, options.filter, options.dump_scale)?;
            }
    }

    let samples = machine.drain_samples();
    if options.wav.is_some() || !samples.is_empty() {
        // Keep capture deterministic for a requested WAV. Draining every run is
        // equivalent; samples are only retained for the CLI writer below.
        if let Some(path) = &options.wav {
            write_wav(path, &samples)?;
        }
    }
    if let Some(path) = &options.save_state {
        std::fs::write(path, machine.save())
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    if let Some(path) = &options.save_ram {
        machine.cart.save_battery(path)?;
    }
    if !options.quiet {
        println!(
            "eznes: {} frames, {} samples, PC=${:04X}",
            machine.frames_run,
            samples.len(),
            machine.cpu.pc
        );
    }
    Ok(())
}

fn write_wav(path: &Path, samples: &[i16]) -> Result<(), String> {
    let data_len = (samples.len() * 2) as u32;
    let mut out = Vec::with_capacity(44 + data_len as usize);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data_len).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes()); // PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&44_100u32.to_le_bytes());
    out.extend_from_slice(&88_200u32.to_le_bytes()); // byte rate
    out.extend_from_slice(&2u16.to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data_len.to_le_bytes());
    for &sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    std::fs::write(path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

/// Started by a double-click, Windows gives eznes a console window of its
/// own behind the game; close it. Started from a terminal, the console is
/// shared and stays.
#[cfg(all(windows, feature = "window"))]
fn hide_own_console() {
    unsafe extern "system" {
        fn GetConsoleProcessList(list: *mut u32, count: u32) -> u32;
        fn FreeConsole() -> i32;
    }
    let mut ids = [0u32; 2];
    // SAFETY: plain kernel32 calls; the buffer holds `count` entries.
    unsafe {
        if GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) == 1 {
            FreeConsole();
        }
    }
}
