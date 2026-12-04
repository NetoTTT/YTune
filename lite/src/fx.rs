// Window backdrop effects (Windows 11 DWM): none, Mica, Acrylic, Tabbed, or the legacy acrylic blur
// (undocumented SetWindowCompositionAttribute, also works on Windows 10). The Slint window draws its
// surfaces with alpha on top of it (see App::apply_glass).
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::UI::Controls::MARGINS;

/// Setting index (0 plain window, 1 see-through, 2 Mica, 3 Acrylic, 4 Tabbed, 5 legacy blur).
pub const NAMES: [&str; 6] = ["Desligado", "Transparente", "Mica", "Acrylic", "Tabbed", "Blur"];

#[repr(C)]
struct AccentPolicy {
    state: u32,
    flags: u32,
    color: u32,
    anim: u32,
}
#[repr(C)]
struct WinCompAttr {
    attr: u32,
    data: *mut std::ffi::c_void,
    size: usize,
}

unsafe fn accent(h: HWND, state: u32) -> bool {
    use windows::core::{s, w};
    use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
    let Ok(m) = GetModuleHandleW(w!("user32.dll")) else { return false };
    let Some(f) = GetProcAddress(m, s!("SetWindowCompositionAttribute")) else { return false };
    let f: unsafe extern "system" fn(HWND, *mut WinCompAttr) -> i32 = std::mem::transmute(f);
    let mut a = AccentPolicy { state, flags: 2, color: 0x2014141c, anim: 0 };
    let mut d = WinCompAttr { attr: 19, data: &mut a as *mut _ as _, size: std::mem::size_of::<AccentPolicy>() };
    f(h, &mut d) != 0
}

/// Applies effect `i` (setting index) to the window. Index 0 restores a plain window.
pub fn apply(h: HWND, i: i32) -> bool {
    unsafe {
        let dark: i32 = 1;
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as _, 4);
        let m = if i == 0 { 0 } else { -1 };
        let marg = MARGINS { cxLeftWidth: m, cxRightWidth: m, cyTopHeight: m, cyBottomHeight: m };
        let _ = DwmExtendFrameIntoClientArea(h, &marg);
        if i == 5 {
            let none: i32 = 1;
            let _ = DwmSetWindowAttribute(h, DWMWA_SYSTEMBACKDROP_TYPE, &none as *const _ as _, 4);
            return accent(h, 4); // ACCENT_ENABLE_ACRYLICBLURBEHIND
        }
        accent(h, 0);
        // 1 = no system backdrop (see-through), 2 Mica, 3 Acrylic, 4 Tabbed
        let v: i32 = if (2..=4).contains(&i) { i } else { 1 };
        DwmSetWindowAttribute(h, DWMWA_SYSTEMBACKDROP_TYPE, &v as *const _ as _, 4).is_ok()
    }
}
