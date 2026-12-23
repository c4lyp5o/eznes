//! The windowed front end: launcher, ROM browser, running view with a status
//! bar, and a pause menu (save/load state slots, screenshot, scale, sound,
//! frame cap, picture filter, controls). Everything is drawn by `ui::draw`
//! into one 512x480 surface with the game doubled in it. At window scale 2 and
//! up, that surface is presented at twice the size, with the game's pixels
//! replaced by the picture filter's output (see [`compose`]); minifb scales
//! the rest of the way.
//!
//! Emulation runs in wall-clock slices (~16 ms) between window updates. Pad
//! input is applied at slice boundaries.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use minifb::{Key, KeyRepeat, MouseButton, MouseMode, Scale, Window, WindowOptions};

use super::audio::Sound;
use super::config::{self, Config};
use super::draw::{self, color};
use super::gamepad::Gamepads;
use super::pad::{self, PadButtons};
use super::widgets::{Browser, Event, Menu, Pick, UiKey};
use crate::cartridge::Cartridge;
use crate::fb::Framebuffer;
use crate::frame::{HEIGHT as NES_H, WIDTH as NES_W};
use crate::machine::{Machine, button};
use crate::pace::{Pacer, next_speed, speed_label};
use crate::video::{Filter, Scaler};

const W: usize = 512;
const H: usize = 480;
const SLOTS: usize = 4;

/// What the game picture looks like in `App::fb` this frame, for [`compose`].
#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    /// Not shown (launcher, browser).
    None,
    /// Doubled, as drawn by `blit`.
    Game,
    /// Doubled and darkened behind a menu.
    Dimmed,
}

/// How far menus darken the game behind them.
const DIM: u32 = 110;

enum Screen {
    Launcher,
    Browse(Box<Browser>),
    Running,
    Paused,
    Slots { save: bool },
    Help,
}

struct App {
    cfg: Config,
    win: Window,
    fb: Framebuffer,
    /// Last emulated frame, shown under menus.
    frame: Framebuffer,
    screen: Screen,
    machine: Option<Machine>,
    sound: Option<Sound>,
    launcher: Menu,
    /// The launcher items' actions.
    launch: Vec<Launch>,
    pause: Menu,
    slots: Menu,
    toast: Option<(String, Instant)>,
    /// When the pause menu opened: a held Escape must not bounce straight out.
    paused_at: Instant,
    mouse_was_down: bool,
    mouse_last: Option<(i32, i32)>,
    mouse_moves: u32,
    // Speed accounting for the status bar.
    rate_at: Instant,
    rate_frames: u64,
    speed: f64,
    /// Holds emulation to `cfg.fps_cap`.
    pacer: Pacer,
    /// Rewind snapshots of the running game, and whether R was held on
    /// the last tick.
    rewind: crate::rewind::Rewind,
    rewinding: bool,
    /// Tab was held on the last tick (fast-forward).
    fast: bool,
    /// Speed multiplier chosen with F or the pause menu: 1, 2, 4 or 8.
    boost: u32,
    layer: Layer,
    /// Bumped whenever `frame` changes, so the filter only reruns on a new
    /// picture.
    frame_gen: u64,
    scaler: Scaler,
    /// (frame_gen, filter, factor) the scaler's output was made for.
    scaled: Option<(u64, Filter, usize)>,
    /// The window image when it is bigger than `fb`.
    out: Vec<u32>,
    pads: Gamepads,
    /// Gamepad buttons this tick and the one before.
    pad: PadButtons,
    pad_before: PadButtons,
    /// The running game's battery file and the RAM last written to it.
    battery: Option<(PathBuf, Vec<u8>)>,
    battery_checked: Instant,
    quit: bool,
}

/// How many window pixels each 512x480 surface pixel gets before minifb's
/// own scaling: 1 at window scale 1, else 2 (the game drawn at 4x, enough
/// for the filters; minifb doubles it again for 4x and 8x).
fn render_factor(scale: u32) -> usize {
    scale.clamp(1, 2) as usize
}

fn open_window(scale: u32) -> Result<Window, String> {
    let r = render_factor(scale);
    let s = match scale / r as u32 {
        2 => Scale::X2,
        4 => Scale::X4,
        _ => Scale::X1,
    };
    let mut win = Window::new(
        &format!("eznes {}", env!("CARGO_PKG_VERSION")),
        W * r,
        H * r,
        WindowOptions {
            scale: s,
            resize: true,
            ..WindowOptions::default()
        },
    )
    .map_err(|e| format!("window: {e}"))?;
    win.set_target_fps(60);
    Ok(win)
}

fn ui_key(k: Key) -> Option<UiKey> {
    Some(match k {
        Key::Up => UiKey::Up,
        Key::Down => UiKey::Down,
        Key::PageUp => UiKey::PageUp,
        Key::PageDown => UiKey::PageDown,
        Key::Home => UiKey::Home,
        Key::End => UiKey::End,
        Key::Enter | Key::NumPadEnter | Key::Space => UiKey::Enter,
        Key::Backspace => UiKey::Back,
        Key::Escape => UiKey::Escape,
        _ => return None,
    })
}

/// The NES controller from the keyboard.
fn pad_from_keys(win: &Window) -> u8 {
    let map = [
        (Key::X, button::A),
        (Key::Z, button::B),
        (Key::Backspace, button::SELECT),
        (Key::Enter, button::START),
        (Key::Up, button::UP),
        (Key::Down, button::DOWN),
        (Key::Left, button::LEFT),
        (Key::Right, button::RIGHT),
    ];
    map.iter()
        .filter(|(k, _)| win.is_key_down(*k))
        .fold(0u8, |b, (_, bit)| b | bit)
}

/// The window's size at `scale`: the UI is drawn at twice the NES picture.
fn size_label(scale: u32) -> String {
    format!("Window size: {}x{}", W * scale as usize, H * scale as usize)
}

fn cap_label(cap: u32) -> String {
    match cap {
        0 => "off".into(),
        60 => "60 (real time)".into(),
        n => format!("{n} ({:.1}x)", n as f64 / 60.0),
    }
}

/// What each launcher item does, in menu order.
#[derive(Clone, Debug)]
enum Launch {
    Boot,
    Browse,
    Recent(PathBuf),
    LoadState,
    Scale,
    Picture,
    Controls,
    Quit,
}

fn name_of(p: &Option<PathBuf>) -> String {
    p.as_ref()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "(not set)".into())
}

impl App {
    fn new(cfg: Config) -> Result<Self, String> {
        let win = open_window(cfg.scale)?;
        let mut app = Self {
            win,
            fb: Framebuffer::new(W, H),
            frame: Framebuffer::new(NES_W, NES_H),
            screen: Screen::Launcher,
            machine: None,
            sound: None,
            launcher: Menu::new("eznes", Vec::new()),
            launch: Vec::new(),
            pause: Menu::new("Paused", Vec::new()),
            slots: Menu::new("", Vec::new()),
            toast: None,
            paused_at: Instant::now(),
            mouse_was_down: false,
            mouse_last: None,
            mouse_moves: 0,
            rate_at: Instant::now(),
            rate_frames: 0,
            speed: 0.0,
            pacer: Pacer::new(cfg.fps()),
            fast: false,
            boost: 1,
            layer: Layer::None,
            frame_gen: 0,
            scaler: Scaler::new(cfg.filter),
            scaled: None,
            out: Vec::new(),
            pads: Gamepads::new(),
            rewind: crate::rewind::Rewind::new(),
            rewinding: false,
            pad: PadButtons::default(),
            pad_before: PadButtons::default(),
            battery: None,
            battery_checked: Instant::now(),
            quit: false,
            cfg,
        };
        app.pause.min_width = draw::text_width("FPS cap: 60 (real time)", 2);
        app.open_sound();
        app.refresh_launcher();
        Ok(app)
    }

    fn toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn open_sound(&mut self) {
        self.sound = None;
        if self.cfg.sound {
            match Sound::open() {
                Ok(s) => self.sound = Some(s),
                Err(e) => self.toast(format!("No sound: {e}")),
            }
        }
    }

    fn refresh_launcher(&mut self) {
        let mut items: Vec<(String, Launch)> = vec![
            match &self.cfg.rom {
                Some(_) => (format!("Play {}", name_of(&self.cfg.rom)), Launch::Boot),
                None => ("Choose a game...".into(), Launch::Browse),
            },
            ("Browse for a game...".into(), Launch::Browse),
        ];
        if self.cfg.rom.is_none() {
            items.pop();
        }
        for r in self.cfg.recent.iter().filter(|r| Some(*r) != self.cfg.rom.as_ref()).take(4) {
            items.push((format!("  {}", name_of(&Some(r.clone()))), Launch::Recent(r.clone())));
        }
        items.extend([
            ("Load state...".into(), Launch::LoadState),
            (size_label(self.cfg.scale), Launch::Scale),
            (format!("Filter: {}", self.cfg.filter.label()), Launch::Picture),
            ("Controls".into(), Launch::Controls),
            ("Quit".into(), Launch::Quit),
        ]);
        let (labels, actions) = items.into_iter().unzip();
        self.launcher.set_items(labels);
        self.launch = actions;
    }

    fn refresh_pause(&mut self) {
        let status = if self.cfg.status {
            "Hide status bar"
        } else {
            "Show status bar"
        };
        let sound = if self.cfg.sound { "on" } else { "off" };
        let cap = cap_label(self.cfg.fps_cap);
        self.pause.set_items(vec![
            "Resume".into(),
            "Save state...".into(),
            "Load state...".into(),
            "Screenshot".into(),
            status.into(),
            format!("Sound: {sound}"),
            format!("Speed: {}", speed_label(self.boost)),
            format!("FPS cap: {cap}"),
            size_label(self.cfg.scale),
            format!("Filter: {}", self.cfg.filter.label()),
            "Controls".into(),
            "Back to launcher".into(),
        ]);
    }

    fn state_path(&self, slot: usize) -> PathBuf {
        let stem = self
            .cfg
            .rom
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "norom".into());
        config::dir()
            .join("states")
            .join(format!("{stem}-slot{slot}.state"))
    }

    fn refresh_slots(&mut self, save: bool) {
        self.slots.title = if save { "Save state" } else { "Load state" }.into();
        let items = (1..=SLOTS)
            .map(|s| {
                let p = self.state_path(s);
                match std::fs::metadata(&p).and_then(|m| m.modified()) {
                    Ok(t) => {
                        let age = t.elapsed().map(|d| d.as_secs()).unwrap_or(0);
                        format!("Slot {s}   saved {} ago", human_age(age))
                    }
                    Err(_) => format!("Slot {s}   (empty)"),
                }
            })
            .collect();
        self.slots.set_items(items);
        self.screen = Screen::Slots { save };
    }

    /// Where the game's battery-backed RAM is kept.
    fn battery_path(&self) -> PathBuf {
        let stem = self
            .cfg
            .rom
            .as_ref()
            .and_then(|p| p.file_stem())
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "norom".into());
        config::dir().join("saves").join(format!("{stem}.sav"))
    }

    fn new_machine(&mut self) -> Result<Machine, String> {
        let rom = self.cfg.rom.as_ref().ok_or("choose a ROM first")?;
        let bytes = crate::rom::read(rom).map_err(|e| format!("ROM: {e}"))?;
        let mut cart = Cartridge::from_ines(&bytes).map_err(|e| format!("ROM: {e}"))?;
        if let Err(e) = cart.load_battery(self.battery_path()) {
            self.toast(format!("Save RAM not loaded: {e}"));
        }
        let mut m = Machine::new(cart);
        m.apu.capture = self.sound.is_some();
        // Several frames may run per window tick; only the last is shown.
        m.rgb_each_frame = false;
        Ok(m)
    }

    /// Make `m` the running game, writing out the previous one's save RAM.
    fn set_machine(&mut self, m: Option<Machine>) {
        self.flush_battery();
        self.battery = m
            .as_ref()
            .filter(|m| m.cart.battery)
            .map(|m| (self.battery_path(), m.cart.prg_ram.clone()));
        self.machine = m;
        self.rewind.clear();
        self.update_title();
        // Every game starts at normal speed.
        self.set_boost(1);
    }

    /// Run at `boost` times the frame-rate cap (no cap stays no cap).
    fn set_boost(&mut self, boost: u32) {
        self.boost = boost;
        self.pacer.set_fps(self.cfg.fps() * boost as f64);
    }

    /// "eznes 1.0.0", plus the game's name while one is loaded.
    fn update_title(&mut self) {
        let mut title = format!("eznes {}", env!("CARGO_PKG_VERSION"));
        if self.machine.is_some()
            && let Some(stem) = self.cfg.rom.as_ref().and_then(|p| p.file_stem())
        {
            title = format!("{} - {title}", stem.to_string_lossy());
        }
        self.win.set_title(&title);
    }

    /// Write the game's battery-backed RAM if it changed since last time.
    fn flush_battery(&mut self) {
        self.battery_checked = Instant::now();
        let (Some(m), Some((path, saved))) = (&self.machine, &mut self.battery) else {
            return;
        };
        if m.cart.prg_ram == *saved {
            return;
        }
        match config::write_file(path, &m.cart.prg_ram) {
            Ok(()) => saved.clone_from(&m.cart.prg_ram),
            Err(e) => {
                let msg = format!("Save RAM not written: {e}");
                // Do not retry every tick; the next change tries again.
                saved.clone_from(&m.cart.prg_ram);
                self.toast(msg);
            }
        }
    }

    fn boot(&mut self) {
        match self.new_machine() {
            Ok(m) => {
                self.set_machine(Some(m));
                self.screen = Screen::Running;
                self.rate_at = Instant::now();
                self.rate_frames = 0;
                if let Some(rom) = self.cfg.rom.clone() {
                    self.cfg.remember(&rom);
                    let _ = self.cfg.save();
                    self.refresh_launcher();
                }
                self.toast("Arrows move, X/Z are A/B, Enter is Start. F speeds up, Esc opens the menu.");
            }
            Err(e) => self.toast(e),
        }
    }

    fn save_slot(&mut self, slot: usize) {
        let path = self.state_path(slot);
        let Some(m) = self.machine.as_ref() else {
            return;
        };
        let bytes = m.save();
        match config::write_file(&path, &bytes) {
            Ok(()) => self.toast(format!("Saved slot {slot}")),
            Err(e) => self.toast(format!("Save failed: {e}")),
        }
    }

    fn load_slot(&mut self, slot: usize) {
        let path = self.state_path(slot);
        let bytes = match std::fs::read(&path) {
            Ok(b) => b,
            Err(_) => return self.toast(format!("Slot {slot} is empty")),
        };
        match self.new_machine().and_then(|mut m| {
            m.load(&bytes).map_err(|e| format!("load: {e}"))?;
            Ok(m)
        }) {
            Ok(m) => {
                self.frame = Framebuffer::from_rgb8(&m.frame_rgb, NES_W, NES_H);
                self.frame_gen += 1;
                self.set_machine(Some(m));
                self.screen = Screen::Running;
                self.toast(format!("Loaded slot {slot}"));
            }
            Err(e) => self.toast(e),
        }
    }

    fn screenshot(&mut self) {
        let n = self.machine.as_ref().map_or(0, |m| m.frames_run);
        let path = config::dir().join("screens").join(format!("eznes-{n}.png"));
        let r = (|| -> Result<(), String> {
            std::fs::create_dir_all(path.parent().unwrap())
                .map_err(|e| format!("screens: {e}"))?;
            let file = std::fs::File::create(&path).map_err(|e| format!("{e}"))?;
            let mut enc = png::Encoder::new(file, NES_W as u32, NES_H as u32);
            enc.set_color(png::ColorType::Rgb);
            enc.set_depth(png::BitDepth::Eight);
            let mut w = enc.write_header().map_err(|e| format!("{e}"))?;
            let rgb8 = self.machine.as_ref().map_or(&[][..], |m| &m.frame_rgb[..]);
            w.write_image_data(rgb8).map_err(|e| format!("{e}"))?;
            Ok(())
        })();
        match r {
            Ok(()) => self.toast(format!("Screenshot: {}", path.display())),
            Err(e) => self.toast(format!("Screenshot failed: {e}")),
        }
    }

    fn set_scale(&mut self, scale: u32) {
        self.cfg.scale = scale;
        match open_window(scale) {
            Ok(w) => {
                self.win = w;
                self.update_title();
            }
            Err(e) => self.toast(e),
        }
        let _ = self.cfg.save();
    }

    /// 1, 2, 4, then back to 1. (8 is still accepted from settings files,
    /// but at 4096x3840 no screen shows it, so the menu does not offer it.)
    fn next_scale(&self) -> u32 {
        match self.cfg.scale {
            1 => 2,
            2 => 4,
            _ => 1,
        }
    }

    /// Run emulation for about `budget` wall time, keeping the newest frame.
    fn emulate(&mut self, budget: Duration) {
        let Some(m) = self.machine.as_mut() else {
            self.screen = Screen::Launcher;
            return;
        };
        let started = Instant::now();
        m.set_controller(0, pad_from_keys(&self.win) | self.pad.nes());
        // Run whole frames so the picture and the audio stay coherent: as
        // many as the cap says are due (at least one when uncapped), within
        // the time budget of this window tick.
        // Tab held: run flat out for the slice. R held: step back one
        // snapshot per tick. On release the cap starts afresh rather than
        // owing (or being owed) the skipped time.
        let rewinding = self.win.is_key_down(Key::R) || self.pad.has(PadButtons::LB);
        let fast = !rewinding && (self.win.is_key_down(Key::Tab) || self.pad.has(PadButtons::RB));
        if (self.fast && !fast) || (self.rewinding && !rewinding) {
            self.pacer.reset();
        }
        self.fast = fast;
        self.rewinding = rewinding;
        let before = m.frames_run;
        if rewinding {
            self.rewind.step_back(m);
        } else {
            let due = if fast { u64::MAX } else { self.pacer.due() };
            let mut ran = 0;
            while ran < due && (ran == 0 || started.elapsed() < budget) {
                m.step_frame();
                self.rewind.record(m);
                ran += 1;
            }
            if !fast {
                self.pacer.ran(ran);
            }
        }
        // Only the last frame of the slice is shown.
        m.refresh_rgb();
        self.frame = Framebuffer::from_rgb8(&m.frame_rgb, NES_W, NES_H);
        self.frame_gen += 1;
        if let Some(sound) = &self.sound {
            // Fast-forwarded sound would only pile up behind the picture.
            let samples = m.drain_samples();
            if !samples.is_empty() && !fast && !rewinding && self.boost == 1 {
                sound.feed_mono(&samples);
            }
        }
        let frames = m.frames_run.saturating_sub(before);
        if self.battery_checked.elapsed() >= Duration::from_secs(2) {
            self.flush_battery();
        }
        self.rate_frames += frames;
        let dt = self.rate_at.elapsed().as_secs_f64();
        if dt >= 1.0 {
            self.speed = self.rate_frames as f64 / dt;
            self.rate_at = Instant::now();
            self.rate_frames = 0;
        }
    }

    fn draw_status(&mut self) {
        let Some(m) = &self.machine else { return };
        let scale = 1;
        let lh = draw::line_height(scale);
        let y = (H - lh - 2) as i32;
        draw::shade(&mut self.fb, 0, y - 2, W, lh + 4, color::BG, 200);
        let cap = if self.rewinding {
            format!("<< rewind, {:.0} s left", self.rewind.seconds())
        } else if self.fast {
            ">> fast-forward".into()
        } else if self.boost > 1 {
            format!(">> speed x{}", self.boost)
        } else {
            match self.cfg.fps_cap {
                0 => "no cap".into(),
                n => format!("cap {n}"),
            }
        };
        let s = format!("{} frames   {:.1} fps   {cap}   Esc: menu", m.frames_run, self.speed);
        draw::text(&mut self.fb, 6, y, &s, color::TEXT, scale);
    }

    fn draw_toast(&mut self) {
        if let Some((msg, at)) = &self.toast {
            if at.elapsed() > Duration::from_secs(4) {
                self.toast = None;
                return;
            }
            let scale = 1;
            let msg = draw::ellipsize(msg, W - 24, scale);
            let w = draw::text_width(&msg, scale) + 16;
            let x = ((W - w) / 2) as i32;
            draw::panel(&mut self.fb, x, 8, w, draw::line_height(scale) + 8, true);
            draw::text(&mut self.fb, x + 8, 13, &msg, color::WARN, scale);
        }
    }

    fn draw_launcher(&mut self) {
        draw::fill(&mut self.fb, 0, 0, W, H, color::BG);
        let title = "eznes";
        let tw = draw::text_width(title, 6) as i32;
        draw::text(&mut self.fb, (W as i32 - tw) / 2, 34, title, color::ACCENT, 6);
        let sub = "a Nintendo Entertainment System emulator, written from scratch";
        let sw = draw::text_width(sub, 1) as i32;
        draw::text(&mut self.fb, (W as i32 - sw) / 2, 92, sub, color::DIM, 1);
        self.launcher.title = "Start".into();
        self.launcher.draw(&mut self.fb, 10, 2, false);
        let foot = "Up/Down select   Enter choose   mouse works too";
        let fw = draw::text_width(foot, 1) as i32;
        draw::text(&mut self.fb, (W as i32 - fw) / 2, H as i32 - 20, foot, color::DIM, 1);
        if self.cfg.rom.is_none() {
            // First run: say what to do, above the footer.
            let hint = "New here? Choose a game: any .nes or .zip ROM file. Controls lists every key.";
            let hw = draw::text_width(hint, 1) as i32;
            draw::text(&mut self.fb, (W as i32 - hw) / 2, H as i32 - 36, hint, color::TEXT, 1);
        }
    }

    fn draw_help(&mut self) {
        if self.machine.is_some() {
            self.draw_game(true);
        } else {
            draw::fill(&mut self.fb, 0, 0, W, H, color::BG);
        }
        let lines: Vec<String> = pad::KEYS
            .iter()
            .map(|(_, label)| label.to_string())
            .chain([String::new()])
            .chain(pad::HOTKEYS.iter().map(|s| s.to_string()))
            .collect();
        let rows = lines.len();
        let mut m = Menu::new("Controls (any key closes)", lines);
        m.highlight = false;
        m.draw(&mut self.fb, rows, 2, true);
    }

    fn mouse(&mut self) -> Option<(i32, i32, bool)> {
        let down = self.win.get_mouse_down(MouseButton::Left);
        let clicked = down && !self.mouse_was_down;
        self.mouse_was_down = down;
        let r = render_factor(self.cfg.scale) as f32;
        let pos = self
            .win
            .get_mouse_pos(MouseMode::Discard)
            .map(|(x, y)| ((x / r) as i32, (y / r) as i32))?;
        if self.mouse_last.is_some_and(|l| l != pos) {
            self.mouse_moves += 1;
        }
        let moved = self.mouse_last != Some(pos) && self.mouse_moves >= 2;
        self.mouse_last = Some(pos);
        (moved || clicked).then_some((pos.0, pos.1, clicked))
    }

    fn launcher_action(&mut self, i: usize) {
        let Some(action) = self.launch.get(i).cloned() else { return };
        match action {
            Launch::Boot => self.boot(),
            Launch::Recent(path) => {
                if path.is_file() {
                    self.cfg.last_dir = path.parent().map(Path::to_path_buf);
                    self.cfg.rom = Some(path);
                    self.boot();
                } else {
                    self.cfg.recent.retain(|r| *r != path);
                    let _ = self.cfg.save();
                    self.refresh_launcher();
                    self.toast("That game is no longer there");
                }
            }
            Launch::Browse => {
                let start = self
                    .cfg
                    .last_dir
                    .clone()
                    .filter(|d| d.is_dir())
                    .or_else(std::env::home_dir)
                    .unwrap_or_else(|| PathBuf::from("/"));
                let browser = Browser::new("Choose a game (.nes or .zip)", &start).only(&["nes", "zip"]);
                self.screen = Screen::Browse(Box::new(browser));
            }
            Launch::LoadState => self.refresh_slots(false),
            Launch::Scale => {
                let s = self.next_scale();
                self.set_scale(s);
                self.refresh_launcher();
            }
            Launch::Picture => {
                self.next_filter();
                self.refresh_launcher();
            }
            Launch::Controls => self.screen = Screen::Help,
            Launch::Quit => self.quit = true,
        }
    }

    fn pause_action(&mut self, i: usize) {
        match i {
            0 => self.screen = Screen::Running,
            1 => self.refresh_slots(true),
            2 => self.refresh_slots(false),
            3 => self.screenshot(),
            4 => {
                self.cfg.status = !self.cfg.status;
                let _ = self.cfg.save();
                self.refresh_pause();
            }
            5 => {
                self.cfg.sound = !self.cfg.sound;
                self.open_sound();
                let _ = self.cfg.save();
                self.refresh_pause();
            }
            6 => {
                self.set_boost(next_speed(self.boost));
                self.refresh_pause();
            }
            7 => {
                self.cfg.fps_cap = self.cfg.next_fps_cap();
                self.set_boost(self.boost);
                let _ = self.cfg.save();
                self.refresh_pause();
            }
            8 => {
                let s = self.next_scale();
                self.set_scale(s);
                self.refresh_pause();
            }
            9 => {
                self.next_filter();
                self.refresh_pause();
            }
            10 => self.screen = Screen::Help,
            _ => {
                self.set_machine(None);
                self.refresh_launcher();
                self.screen = Screen::Launcher;
            }
        }
    }

    fn next_filter(&mut self) {
        self.cfg.filter = self.cfg.filter.next();
        let _ = self.cfg.save();
    }

    /// The last frame, doubled into `fb` over the background; `dim` darkens it
    /// behind a menu.
    fn draw_game(&mut self, dim: bool) {
        draw::fill(&mut self.fb, 0, 0, W, H, color::BG);
        blit(&self.frame, &mut self.fb);
        if dim {
            draw::shade(&mut self.fb, 0, 0, W, H, color::BG, DIM);
        }
        self.layer = if dim { Layer::Dimmed } else { Layer::Game };
    }

    /// Show `fb`, through the picture filter where it shows the game.
    fn present(&mut self) -> Result<(), String> {
        let r = render_factor(self.cfg.scale);
        let filtered = self.layer != Layer::None && self.cfg.filter != Filter::Nearest;
        if r == 1 && !filtered {
            return self
                .win
                .update_with_buffer(self.fb.as_u32_slice(), W, H)
                .map_err(|e| format!("present: {e}"));
        }
        let hi = if filtered {
            let key = (self.frame_gen, self.cfg.filter, r);
            if self.scaled != Some(key) {
                self.scaler.filter = self.cfg.filter;
                self.scaler.run(self.frame.as_u32_slice(), NES_W, NES_H, 2 * r);
                self.scaled = Some(key);
            }
            Some(self.scaler.output())
        } else {
            None
        };
        let dim = (self.layer == Layer::Dimmed).then_some(DIM);
        compose(self.fb.as_u32_slice(), self.frame.as_u32_slice(), hi, dim, r, &mut self.out);
        self.win
            .update_with_buffer(&self.out, W * r, H * r)
            .map_err(|e| format!("present: {e}"))
    }

    /// A file chosen in the browser: play it. If it will not load, the
    /// previous game stays chosen and the toast says why.
    fn picked(&mut self, path: PathBuf) {
        self.cfg.last_dir = path.parent().map(Path::to_path_buf);
        let before = self.cfg.rom.replace(path);
        self.screen = Screen::Launcher;
        self.boot();
        if !matches!(self.screen, Screen::Running) {
            self.cfg.rom = before;
        }
        let _ = self.cfg.save();
        self.refresh_launcher();
        self.launcher.selected = 0;
    }

    fn frame(&mut self) -> Result<(), String> {
        let mut keys: Vec<UiKey> = self
            .win
            .get_keys_pressed(KeyRepeat::Yes)
            .into_iter()
            .filter_map(ui_key)
            .collect();
        self.pad_before = self.pad;
        self.pad = self.pads.poll();
        let mut pad_keys = self.pad.menu_keys(self.pad_before);
        if matches!(self.screen, Screen::Launcher) {
            // B backs out of menus, but must not quit the app.
            pad_keys.retain(|k| *k != UiKey::Escape);
        }
        keys.extend(pad_keys);
        if matches!(self.screen, Screen::Running) {
            keys.clear();
        }
        let mouse = self.mouse();
        self.layer = Layer::None;
        let screen = std::mem::replace(&mut self.screen, Screen::Launcher);
        self.screen = match screen {
            Screen::Launcher => {
                let mut ev = Event::None;
                for k in keys {
                    ev = self.launcher.key(k);
                    if ev != Event::None {
                        break;
                    }
                }
                if let (Event::None, Some((x, y, c))) = (&ev, mouse) {
                    ev = self.launcher.mouse(x, y, c);
                }
                match ev {
                    Event::Activate(i) => self.launcher_action(i),
                    Event::Cancel => self.quit = true,
                    Event::None => {}
                }
                if matches!(self.screen, Screen::Launcher) {
                    self.draw_launcher();
                }
                std::mem::replace(&mut self.screen, Screen::Launcher)
            }
            Screen::Browse(mut b) => {
                let mut pick = Pick::None;
                for k in keys {
                    pick = b.key(k);
                    if pick != Pick::None {
                        break;
                    }
                }
                if let (Pick::None, Some((x, y, c))) = (&pick, mouse) {
                    pick = b.mouse(x, y, c);
                }
                match pick {
                    Pick::File(p) => {
                        // Boots the game, or stays on the launcher with
                        // the reason if it cannot.
                        self.picked(p);
                        if matches!(self.screen, Screen::Launcher) {
                            self.draw_launcher();
                        }
                        std::mem::replace(&mut self.screen, Screen::Launcher)
                    }
                    Pick::Cancel => {
                        self.draw_launcher();
                        Screen::Launcher
                    }
                    Pick::None => {
                        draw::fill(&mut self.fb, 0, 0, W, H, color::BG);
                        b.draw(&mut self.fb, 2);
                        Screen::Browse(b)
                    }
                }
            }
            Screen::Running => {
                let pressed = |k| self.win.is_key_pressed(k, KeyRepeat::No);
                let (save, load, shot, filter, speed) =
                    (pressed(Key::F5), pressed(Key::F9), pressed(Key::F12), pressed(Key::F2), pressed(Key::F));
                if save {
                    self.save_slot(1);
                }
                if load {
                    self.load_slot(1);
                }
                if shot {
                    self.screenshot();
                }
                if filter {
                    self.next_filter();
                    self.toast(format!("Filter: {}", self.cfg.filter.label()));
                }
                if speed {
                    self.set_boost(next_speed(self.boost));
                    let sound = if self.boost > 1 { " (sound off)" } else { "" };
                    self.toast(format!("Speed: {}{sound}", speed_label(self.boost)));
                }
                if self.win.is_key_pressed(Key::Escape, KeyRepeat::No)
                    || self.win.is_key_pressed(Key::P, KeyRepeat::No)
                    || self.pad.menu_combo(self.pad_before)
                {
                    self.refresh_pause();
                    self.pause.selected = 0;
                    self.paused_at = Instant::now();
                    Screen::Paused
                } else {
                    // emulate() sets Launcher when there is no machine; the
                    // replace below then returns whatever it settled on.
                    self.screen = Screen::Running;
                    self.emulate(Duration::from_millis(16));
                    self.draw_game(false);
                    if self.cfg.status {
                        self.draw_status();
                    }
                    std::mem::replace(&mut self.screen, Screen::Running)
                }
            }
            Screen::Paused => {
                // The Escape that opened the menu may still be held (and
                // repeating): don't let it immediately close it again.
                if self.paused_at.elapsed() < Duration::from_millis(250) {
                    keys.retain(|k| *k != UiKey::Escape);
                }
                let mut ev = Event::None;
                for k in keys {
                    ev = self.pause.key(k);
                    if ev != Event::None {
                        break;
                    }
                }
                if let (Event::None, Some((x, y, c))) = (&ev, mouse) {
                    ev = self.pause.mouse(x, y, c);
                }
                self.screen = Screen::Paused;
                match ev {
                    Event::Activate(i) => self.pause_action(i),
                    Event::Cancel => self.screen = Screen::Running,
                    Event::None => {}
                }
                if matches!(self.screen, Screen::Paused) {
                    self.draw_game(true);
                    self.pause.draw(&mut self.fb, 12, 2, true);
                }
                std::mem::replace(&mut self.screen, Screen::Launcher)
            }
            Screen::Slots { save } => {
                let mut ev = Event::None;
                for k in keys {
                    ev = self.slots.key(k);
                    if ev != Event::None {
                        break;
                    }
                }
                if let (Event::None, Some((x, y, c))) = (&ev, mouse) {
                    ev = self.slots.mouse(x, y, c);
                }
                let back = if self.machine.is_some() {
                    Screen::Paused
                } else {
                    Screen::Launcher
                };
                match ev {
                    Event::Activate(i) => {
                        // Back to where we came from; a successful load
                        // switches to Running from inside load_slot.
                        self.screen = back;
                        if save {
                            self.save_slot(i + 1);
                        } else {
                            self.load_slot(i + 1);
                        }
                        self.refresh_pause();
                        std::mem::replace(&mut self.screen, Screen::Launcher)
                    }
                    Event::Cancel => back,
                    Event::None => {
                        if self.machine.is_some() {
                            self.draw_game(true);
                        } else {
                            draw::fill(&mut self.fb, 0, 0, W, H, color::BG);
                        }
                        self.slots.draw(&mut self.fb, SLOTS, 2, true);
                        Screen::Slots { save }
                    }
                }
            }
            Screen::Help => {
                if !keys.is_empty() || mouse.is_some_and(|m| m.2) {
                    if self.machine.is_some() {
                        Screen::Paused
                    } else {
                        Screen::Launcher
                    }
                } else {
                    if self.machine.is_none() {
                        self.frame = Framebuffer::new(NES_W, NES_H);
                    }
                    self.draw_help();
                    Screen::Help
                }
            }
        };
        match self.screen {
            Screen::Launcher if self.machine.is_none() => {}
            Screen::Paused => {
                self.draw_game(true);
                self.pause.draw(&mut self.fb, 12, 2, true);
            }
            _ => {}
        }
        self.draw_toast();
        self.present()
    }
}

/// Build the window image, `r` times the size of the UI surface `fb`
/// (512x480). Each surface pixel becomes an `r`x`r` block, except where it
/// still shows the game exactly as `blit` drew it (darkened by `dim`, if
/// given): there the block comes from `hi`, the game picture filtered to the
/// window's size. Menus, text and the status bar keep their crisp pixels.
fn compose(fb: &[u32], frame: &[u32], hi: Option<&[u32]>, dim: Option<u32>, r: usize, out: &mut Vec<u32>) {
    let ow = W * r;
    out.resize(ow * H * r, 0);
    for y in 0..H {
        let line = &fb[y * W..][..W];
        let game = &frame[(y / 2) * NES_W..][..NES_W];
        for (x, &p) in line.iter().enumerate() {
            let base = y * r * ow + x * r;
            let shown = |g: u32| dim.map_or(g, |a| draw::mix(g, color::BG, a));
            match hi {
                Some(hi) if p == shown(game[x / 2]) => {
                    for dy in 0..r {
                        let row = base + dy * ow;
                        for dx in 0..r {
                            out[row + dx] = shown(hi[row + dx]);
                        }
                    }
                }
                _ => {
                    for dy in 0..r {
                        out[base + dy * ow..][..r].fill(p);
                    }
                }
            }
        }
    }
}

/// Blit a 256x240 frame into the 512x480 surface, doubled, centred horizontally.
fn blit(frame: &Framebuffer, dst: &mut Framebuffer) {
    if frame.width() == 0 || frame.height() == 0 {
        return;
    }
    let x0 = (W - frame.width() * 2) / 2;
    for y in 0..frame.height() * 2 {
        for x in 0..frame.width() * 2 {
            let px = frame.pixel(x / 2, y / 2);
            if x0 + x < W && y < H {
                dst.set_pixel(x0 + x, y, px);
            }
        }
    }
}

fn human_age(secs: u64) -> String {
    match secs {
        0..=59 => format!("{secs}s"),
        60..=3599 => format!("{}m", secs / 60),
        3600..=86_399 => format!("{}h", secs / 3600),
        _ => format!("{}d", secs / 86_400),
    }
}

/// Run the front end. `rom` (from the CLI) overrides the saved setting; with
/// one present the ROM boots straight away.
pub fn run(rom: Option<PathBuf>) -> Result<(), String> {
    let mut cfg = Config::load();
    let direct = rom.is_some();
    let full = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
    if let Some(p) = rom {
        cfg.rom = Some(full(p));
    }
    let mut app = App::new(cfg)?;
    if direct {
        app.boot();
    }
    let mut end = Ok(());
    while app.win.is_open() && !app.quit && end.is_ok() {
        end = app.frame();
    }
    app.flush_battery();
    let _ = app.cfg.save();
    end
}

#[cfg(test)]
mod tests {
    use super::*;

    fn game() -> Framebuffer {
        let mut f = Framebuffer::new(NES_W, NES_H);
        for y in 0..NES_H {
            for x in 0..NES_W {
                f.set_pixel(x, y, ((x * 7 + y * 13) as u32) << 8);
            }
        }
        f
    }

    #[test]
    fn compose_takes_the_filtered_game_and_keeps_ui_pixels() {
        let frame = game();
        let mut fb = Framebuffer::new(W, H);
        blit(&frame, &mut fb);
        fb.set_pixel(10, 20, 0xabcdef); // a UI pixel over the game
        let hi: Vec<u32> = (0..W * 2 * H * 2).map(|i| i as u32 | 0x0100_0000).collect();
        let mut out = Vec::new();
        compose(fb.as_u32_slice(), frame.as_u32_slice(), Some(&hi), None, 2, &mut out);
        assert_eq!(out.len(), W * 2 * H * 2);
        let at = |x: usize, y: usize| out[y * W * 2 + x];
        assert_eq!(at(0, 0), hi[0], "game pixels come from the filtered picture");
        assert_eq!(at(101, 77), hi[77 * W * 2 + 101]);
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            assert_eq!(at(20 + dx, 40 + dy), 0xabcdef, "UI pixels are enlarged as they are");
        }
    }

    #[test]
    fn compose_dims_the_filtered_game_behind_menus() {
        let frame = game();
        let mut fb = Framebuffer::new(W, H);
        blit(&frame, &mut fb);
        draw::shade(&mut fb, 0, 0, W, H, color::BG, DIM);
        let hi = vec![0xffffff; W * 2 * H * 2];
        let mut out = Vec::new();
        compose(fb.as_u32_slice(), frame.as_u32_slice(), Some(&hi), Some(DIM), 2, &mut out);
        assert!(out.iter().all(|&p| p == draw::mix(0xffffff, color::BG, DIM)));
    }

    #[test]
    fn compose_without_a_filter_enlarges_everything() {
        let frame = game();
        let mut fb = Framebuffer::new(W, H);
        blit(&frame, &mut fb);
        let mut out = Vec::new();
        compose(fb.as_u32_slice(), frame.as_u32_slice(), None, None, 2, &mut out);
        assert_eq!(out[3 * W * 2 + 5], fb.pixel(2, 1));
    }
}
