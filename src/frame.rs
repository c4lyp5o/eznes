//! Present-stage framebuffer and PNG output.
//!
//! Pixels are RGB8, row-major, 256 × 240. Keeping this separate from PPU memory
//! makes a PNG dump an exact stand-in for the pixels shown by the window.

use std::path::Path;

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 240;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub rgb: Vec<u8>,
    pub number: u64,
}

impl Frame {
    pub fn new(number: u64) -> Self {
        Self { rgb: vec![0; WIDTH * HEIGHT * 3], number }
    }

    pub fn write_png(&self, path: impl AsRef<Path>) -> Result<(), String> {
        let path = path.as_ref();
        let file = std::fs::File::create(path)
            .map_err(|e| format!("cannot create {}: {e}", path.display()))?;
        let mut encoder = png::Encoder::new(file, WIDTH as u32, HEIGHT as u32);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("cannot write PNG header: {e}"))?;
        writer
            .write_image_data(&self.rgb)
            .map_err(|e| format!("cannot write PNG pixels: {e}"))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_has_rgb8_dimensions() {
        let frame = Frame::new(7);
        assert_eq!(frame.rgb.len(), WIDTH * HEIGHT * 3);
        assert_eq!(frame.number, 7);
    }
}
