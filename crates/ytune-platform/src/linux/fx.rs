// Linux: no backdrop effects (compositor blur is not portable); the Slint window stays opaque.
pub fn apply(_h: super::chrome::Handle, _i: i32) -> bool {
    false
}

pub fn supported() -> bool {
    false
}
