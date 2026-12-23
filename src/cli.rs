//! Hand-rolled argument parser. Zero dependencies; every flag is documented here.

use std::path::PathBuf;

pub const USAGE: &str = "\
eznes — Nintendo Entertainment System emulator written from scratch.

USAGE:
    eznes [--rom <PATH>] [OPTIONS]

OPTIONS:
    --rom <PATH>        iNES/NES 2.0 ROM image, or a zip holding one
                        (required for headless runs)
    --ui                Open the front end (launcher, ROM browser, pause menu,
                        save states); needs a build with `--features window`.
                        A window build with no arguments opens it too.
    --frames <N>        Frames to emulate (default 60)
    --dump <PATH>       Write the final frame as an RGB PNG
    --wav <PATH>        Write captured APU audio as mono 44.1 kHz WAV
    --window            Open a window (requires a `--features window` build)
    --scale <N>         Window integer scale (default 2)
    --save-state <PATH> Write a snapshot of the whole machine at the end of the run
    --load-state <PATH> Resume from a snapshot instead of booting from reset
    --save-ram <PATH>   Save battery-backed PRG RAM at exit
    --load-ram <PATH>   Load battery-backed PRG RAM before reset
    --fps <N>           Frame-rate cap; 60.0988 is the NES's real speed and 0
                        is no cap (default: no cap headless, real speed with
                        --window)
    --filter <NAME>     Picture filter: nearest, scale2x, xbr, fsr, crt or ntsc
                        (used by --window and by --dump with --dump-scale)
    --dump-scale <N>    Upscale the --dump picture 1, 2, 4 or 8 times
                        through --filter (default 1)
    --quiet             Suppress progress output
    --version, -V       Print the version
    --help, -h          Print this help
";

#[derive(Clone, Debug)]
pub struct Options {
    pub rom: Option<PathBuf>,
    pub ui: bool,
    pub frames: u64,
    pub dump: Option<PathBuf>,
    pub wav: Option<PathBuf>,
    pub window: bool,
    pub scale: u32,
    pub save_state: Option<PathBuf>,
    pub load_state: Option<PathBuf>,
    pub save_ram: Option<PathBuf>,
    pub load_ram: Option<PathBuf>,
    pub quiet: bool,
    /// `--fps`, if given (0 = no cap).
    pub fps: Option<f64>,
    pub filter: crate::video::Filter,
    pub dump_scale: usize,
}

impl Options {
    pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Self, String> {
        let mut rom = None;
        let mut ui = false;
        let mut frames = 60u64;
        let mut dump = None;
        let mut wav = None;
        let mut window = false;
        let mut scale = 2u32;
        let mut save_state = None;
        let mut load_state = None;
        let mut save_ram = None;
        let mut load_ram = None;
        let mut quiet = false;
        let mut fps = None;
        let mut filter = crate::video::Filter::Nearest;
        let mut dump_scale = 1usize;
        let mut iter = args.into_iter();
        while let Some(arg) = iter.next() {
            let mut need = |name: &str| -> Result<String, String> {
                iter.next().ok_or_else(|| format!("{name} requires a value"))
            };
            match arg.as_str() {
                "--help" | "-h" => return Err(USAGE.to_string()),
                "--rom" => rom = Some(PathBuf::from(need("--rom")?)),
                "--ui" => ui = true,
                "--frames" => {
                    frames = need("--frames")?
                        .parse()
                        .map_err(|_| "--frames must be a number".to_string())?;
                }
                "--dump" => dump = Some(PathBuf::from(need("--dump")?)),
                "--wav" => wav = Some(PathBuf::from(need("--wav")?)),
                "--window" => window = true,
                "--scale" => {
                    scale = need("--scale")?
                        .parse()
                        .map_err(|_| "--scale must be a number".to_string())?;
                    if !(1..=8).contains(&scale) {
                        return Err("--scale must be between 1 and 8".into());
                    }
                }
                "--save-state" => save_state = Some(PathBuf::from(need("--save-state")?)),
                "--load-state" => load_state = Some(PathBuf::from(need("--load-state")?)),
                "--save-ram" => save_ram = Some(PathBuf::from(need("--save-ram")?)),
                "--load-ram" => load_ram = Some(PathBuf::from(need("--load-ram")?)),
                "--quiet" => quiet = true,
                "--filter" => {
                    let v = need("--filter")?;
                    filter = crate::video::Filter::from_name(&v).ok_or_else(|| {
                        format!("unknown filter {v:?}; use nearest, scale2x, xbr, fsr, crt or ntsc")
                    })?;
                }
                "--dump-scale" => {
                    dump_scale = need("--dump-scale")?
                        .parse()
                        .map_err(|_| "--dump-scale must be a number".to_string())?;
                    if !matches!(dump_scale, 1 | 2 | 4 | 8) {
                        return Err("--dump-scale must be 1, 2, 4 or 8".into());
                    }
                }
                "--fps" => {
                    let v: f64 = need("--fps")?
                        .parse()
                        .map_err(|_| "--fps must be a number".to_string())?;
                    if !(0.0..=100_000.0).contains(&v) {
                        return Err("--fps must be between 0 (no cap) and 100000".into());
                    }
                    fps = Some(v);
                }
                _ => return Err(format!("unknown argument: {arg}\n\n{USAGE}")),
            }
        }
        let window_build = cfg!(feature = "window");
        if rom.is_none() && !ui && !window_build {
            return Err(format!("--rom is required\n\n{USAGE}"));
        }
        Ok(Self {
            rom,
            ui,
            frames,
            dump,
            wav,
            window,
            scale,
            save_state,
            load_state,
            save_ram,
            load_ram,
            quiet,
            fps,
            filter,
            dump_scale,
        })
    }
}
