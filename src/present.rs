//! Optional window presenter. The default build is GUI-free.

#[cfg(feature = "window")]
use crate::frame::{HEIGHT, WIDTH};
use crate::machine::Machine;
use crate::video::Filter;
#[cfg(feature = "window")]
use crate::video::Scaler;

#[cfg(feature = "window")]
pub struct WindowPresenter {
    window: minifb::Window,
    src: Vec<u32>,
    scaler: Scaler,
    scale: u32,
}

#[cfg(feature = "window")]
impl WindowPresenter {
    pub fn new(title: &str, scale: u32, filter: Filter) -> Result<Self, String> {
        let width = WIDTH * scale as usize;
        let height = HEIGHT * scale as usize;
        let mut window = minifb::Window::new(
            title,
            width,
            height,
            minifb::WindowOptions {
                resize: false,
                scale: minifb::Scale::X1,
                ..Default::default()
            },
        )
        .map_err(|e| format!("cannot open window: {e}"))?;
        // Pacing is done by `run_window`; presenting is limited there too.
        window.set_target_fps(0);
        Ok(Self { window, src: vec![0; WIDTH * HEIGHT], scaler: Scaler::new(filter), scale })
    }

    pub fn is_open(&self) -> bool { self.window.is_open() }

    /// Show an RGB8 NES picture, upscaled through the filter.
    pub fn present(&mut self, rgb8: &[u8]) -> Result<(), String> {
        let scale = self.scale as usize;
        crate::video::pack_rgb8(rgb8, &mut self.src);
        let out = self.scaler.run(&self.src, WIDTH, HEIGHT, scale);
        self.window
            .update_with_buffer(out, WIDTH * scale, HEIGHT * scale)
            .map_err(|e| format!("window update failed: {e}"))?;
        Ok(())
    }

    pub fn keys(&self) -> u8 {
        let mut state = 0u8;
        if self.window.is_key_down(minifb::Key::Z) { state |= 0x01; }
        if self.window.is_key_down(minifb::Key::X) { state |= 0x02; }
        if self.window.is_key_down(minifb::Key::A) { state |= 0x04; }
        if self.window.is_key_down(minifb::Key::S) { state |= 0x08; }
        if self.window.is_key_down(minifb::Key::Up) { state |= 0x10; }
        if self.window.is_key_down(minifb::Key::Down) { state |= 0x20; }
        if self.window.is_key_down(minifb::Key::Left) { state |= 0x40; }
        if self.window.is_key_down(minifb::Key::Right) { state |= 0x80; }
        state
    }
}

/// Run `frames` frames in a window, capped at `fps` (0 = no cap), shown
/// through `filter`. The window is redrawn at most 60 times a second; faster
/// caps run frames in between.
pub fn run_window(machine: &mut Machine, frames: u64, scale: u32, fps: f64, filter: Filter) -> Result<(), String> {
    #[cfg(feature = "window")]
    {
        use std::time::{Duration, Instant};
        let mut window = WindowPresenter::new(&format!("eznes {}", env!("CARGO_PKG_VERSION")), scale, filter)?;
        let mut pacer = crate::pace::Pacer::new(fps);
        let redraw = Duration::from_secs_f64(1.0 / 60.0);
        let mut drawn: Option<Instant> = None;
        for i in 0..frames {
            if !window.is_open() {
                break;
            }
            pacer.wait();
            machine.set_controller(0, window.keys());
            machine.step_frame();
            pacer.ran(1);
            if i + 1 == frames || drawn.is_none_or(|t| t.elapsed() >= redraw) {
                window.present(&machine.frame_rgb)?;
                drawn = Some(Instant::now());
            }
        }
        Ok(())
    }
    #[cfg(not(feature = "window"))]
    {
        let _ = (machine, frames, scale, fps, filter);
        Err("this build has no window support; rebuild with `--features window`".into())
    }
}
