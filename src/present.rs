//! Optional window presenter. The default build is GUI-free.

#[cfg(feature = "window")]
use crate::frame::{Frame, HEIGHT, WIDTH};
use crate::machine::Machine;

#[cfg(feature = "window")]
pub struct WindowPresenter {
    window: minifb::Window,
    buffer: Vec<u32>,
    scale: u32,
}

#[cfg(feature = "window")]
impl WindowPresenter {
    pub fn new(title: &str, scale: u32) -> Result<Self, String> {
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
        window.set_target_fps(60);
        Ok(Self { window, buffer: vec![0; width * height], scale })
    }

    pub fn is_open(&self) -> bool { self.window.is_open() }

    pub fn present(&mut self, frame: &Frame) -> Result<(), String> {
        let scale = self.scale as usize;
        let width = WIDTH * scale;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let src = (y * WIDTH + x) * 3;
                let rgb = ((frame.rgb[src] as u32) << 16)
                    | ((frame.rgb[src + 1] as u32) << 8)
                    | frame.rgb[src + 2] as u32;
                for sy in 0..scale {
                    let dst_row = (y * scale + sy) * width;
                    for sx in 0..scale {
                        self.buffer[dst_row + x * scale + sx] = rgb;
                    }
                }
            }
        }
        self.window
            .update_with_buffer(&self.buffer, width, HEIGHT * scale)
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

pub fn run_window(machine: &mut Machine, frames: u64, scale: u32) -> Result<(), String> {
    #[cfg(feature = "window")]
    {
        let mut window = WindowPresenter::new(&format!("eznes {}", env!("CARGO_PKG_VERSION")), scale)?;
        for _ in 0..frames {
            if !window.is_open() {
                break;
            }
            machine.set_controller(0, window.keys());
            let frame = machine.run_frame();
            window.present(&frame)?;
        }
        Ok(())
    }
    #[cfg(not(feature = "window"))]
    {
        let _ = (machine, frames, scale);
        Err("this build has no window support; rebuild with `--features window`".into())
    }
}
