use tauri::{Runtime, WebviewUrl, WebviewWindowBuilder, Manager};

/// Finds the monitor whose bounds contain the given physical point.
/// Falls back to the closest monitor if none contains the point.
pub fn monitor_at<R: Runtime>(app: &tauri::AppHandle<R>, px: i32, py: i32) -> Option<tauri::Monitor> {
    let monitors = app.available_monitors().ok()?;
    monitors.iter()
        .find(|m| {
            let p = m.position();
            let s = m.size();
            px >= p.x && px < p.x + s.width  as i32 &&
            py >= p.y && py < p.y + s.height as i32
        })
        .or_else(|| {
            monitors.iter().min_by_key(|m| {
                let p = m.position();
                let s = m.size();
                let mx = p.x + s.width  as i32 / 2;
                let my = p.y + s.height as i32 / 2;
                (px - mx).abs() + (py - my).abs()
            })
        })
        .cloned()
}

fn popup_pos_path<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("popup_pos"))
}

fn discord_pref_path<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("discord_enabled"))
}

pub fn discord_enabled_get<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    discord_pref_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim() != "false")
        .unwrap_or(true)
}

pub fn discord_enabled_set<R: Runtime>(app: &tauri::AppHandle<R>, enabled: bool) {
    if let Some(path) = discord_pref_path(app) {
        if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
        let _ = std::fs::write(path, if enabled { "true" } else { "false" });
    }
}

fn discord_song_link_path<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("discord_song_link"))
}

pub fn discord_song_link_get<R: Runtime>(app: &tauri::AppHandle<R>) -> bool {
    discord_song_link_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|s| s.trim() == "true")
        .unwrap_or(true)
}

pub fn discord_song_link_set<R: Runtime>(app: &tauri::AppHandle<R>, enabled: bool) {
    if let Some(path) = discord_song_link_path(app) {
        if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
        let _ = std::fs::write(path, if enabled { "true" } else { "false" });
    }
}

fn discord_bar_style_path<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<std::path::PathBuf> {
    app.path().app_data_dir().ok().map(|d| d.join("discord_bar_style"))
}

pub fn discord_bar_style_get<R: Runtime>(app: &tauri::AppHandle<R>) -> u8 {
    discord_bar_style_path(app)
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| s.trim().parse::<u8>().ok())
        .unwrap_or(0)
}

pub fn discord_bar_style_set<R: Runtime>(app: &tauri::AppHandle<R>, style: u8) {
    if let Some(path) = discord_bar_style_path(app) {
        if let Some(parent) = path.parent() { let _ = std::fs::create_dir_all(parent); }
        let _ = std::fs::write(path, style.to_string());
    }
}

fn save_popup_pos<R: Runtime>(app: &tauri::AppHandle<R>, popup: &tauri::WebviewWindow<R>) {
    let Ok(pos) = popup.outer_position() else { return };
    let Ok(size) = popup.outer_size() else { return };
    // Save physical pixels — unambiguous across monitors and DPI settings.
    // The bottom edge is stored because resizes keep the bottom anchored: a fresh popup
    // starts at the default height and grows back up to its saved size.
    if let Some(path) = popup_pos_path(app) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, format!("{},{},b", pos.x, pos.y + size.height as i32));
    }
}

/// Destroys the popup (frees its renderer instead of keeping it hidden).
/// Rust keeps the last player state and replays it on the next ytune-popup-ready.
pub fn close_tray_popup<R: Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(popup) = app.get_webview_window("tray-popup") {
        save_popup_pos(app, &popup);
        let _ = popup.destroy();
    }
    crate::commands::viz_off(app);
}

fn load_popup_pos<R: Runtime>(app: &tauri::AppHandle<R>) -> Option<(i32, i32, bool)> {
    let path = popup_pos_path(app)?;
    let content = std::fs::read_to_string(path).ok()?;
    let mut parts = content.split(',');
    let x = parts.next()?.trim().parse().ok()?;
    let y = parts.next()?.trim().parse().ok()?;
    Some((x, y, parts.next().map(str::trim) == Some("b")))
}

pub fn toggle_tray_popup<R: Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(popup) = app.get_webview_window("tray-popup") {
        if popup.is_visible().unwrap_or(false) {
            close_tray_popup(app);
            return;
        }
        let _ = popup.show();
        let _ = popup.set_focus();
        crate::commands::sync_viz(app);
        crate::commands::request_full_state(app);
    } else {
        let _builder = WebviewWindowBuilder::new(
            app,
            "tray-popup",
            WebviewUrl::App("tray".into()),
        )
        .title("")
        .inner_size(330.0, 225.0)
        .decorations(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .resizable(true)
        .min_inner_size(275.0, 225.0)
        .max_inner_size(800.0, 600.0)
        .additional_browser_args(crate::BROWSER_ARGS)
        .visible(false);

        #[cfg(not(target_os = "macos"))]
        let _builder = _builder.transparent(true);

        if let Ok(popup) = _builder.build()
        {
            if let Some((x, y, is_bottom)) = load_popup_pos(app) {
                let h = if is_bottom { popup.outer_size().map(|s| s.height as i32).unwrap_or(0) } else { 0 };
                let y = y - h;
                let _ = popup.set_position(tauri::Position::Physical(tauri::PhysicalPosition { x, y }));
            } else {
                position_popup(app, &popup, 225.0);
            }
            let _ = popup.show();
            let _ = popup.set_focus();
        }
    }
}

pub fn position_popup<R: Runtime>(app: &tauri::AppHandle<R>, popup: &tauri::WebviewWindow<R>, height: f64) {
    if let Ok(Some(monitor)) = app.primary_monitor() {
        let scale   = monitor.scale_factor();
        let size    = monitor.size();
        let w       = 340.0_f64;
        let margin  = 12.0_f64;
        let taskbar = 48.0_f64;
        let x = (size.width  as f64 / scale) - w - margin;
        let y = (size.height as f64 / scale) - height - margin - taskbar;
        let _ = popup.set_position(tauri::Position::Logical(tauri::LogicalPosition { x, y }));
    }
}
