pub mod headless;
pub mod kms;
pub mod video;

use slint::platform::software_renderer::{PremultipliedRgbaColor, TargetPixel};

/// XRGB8888 as the scanout buffer stores it (little endian u32).
#[repr(transparent)]
#[derive(Clone, Copy, Default)]
pub struct Xrgb(pub u32);

impl TargetPixel for Xrgb {
    #[inline]
    fn blend(&mut self, c: PremultipliedRgbaColor) {
        let a = 255 - c.alpha as u32;
        let ch = |shift: u32, add: u8| -> u32 { (((self.0 >> shift) & 0xff) * a / 255 + add as u32).min(255) };
        self.0 = (ch(16, c.red) << 16) | (ch(8, c.green) << 8) | ch(0, c.blue);
    }

    #[inline]
    fn from_rgb(r: u8, g: u8, b: u8) -> Self {
        Xrgb(((r as u32) << 16) | ((g as u32) << 8) | b as u32)
    }
}
