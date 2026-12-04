// Colours: the maths lives in ytune_core::color; here only the conversion to Slint colours.
pub use ytune_core::color::*;
use slint::Color;

pub fn color(c: [f32; 3]) -> Color {
    Color::from_rgb_u8(c[0].round() as u8, c[1].round() as u8, c[2].round() as u8)
}
