use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{Emitter, Runtime, Manager};
use discord_rich_presence::DiscordIpc;
use crate::tray::{monitor_at, discord_enabled_get, discord_enabled_set,
    discord_song_link_get as tray_song_link_get,
    discord_song_link_set as tray_song_link_set,
    discord_bar_style_get as tray_bar_style_get,
    discord_bar_style_set as tray_bar_style_set};

// Visualizer gate: the popup says whether its bg mode wants FFT data; Rust ANDs that
// with popup visibility and tells the YTM page whether to run its emit loop at all.
pub static VIZ_WANTED: AtomicBool = AtomicBool::new(false);
pub static VIZ_ON: AtomicBool = AtomicBool::new(false);

pub fn sync_viz<R: Runtime>(app: &tauri::AppHandle<R>) {
    let visible = app.get_webview_window("tray-popup")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    let on = visible && VIZ_WANTED.load(Ordering::Relaxed);
    VIZ_ON.store(on, Ordering::Relaxed);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(&format!("window.__ytune__?.setViz?.({})", on));
    }
}

/// Popup is gone: force the gate off without asking a window that may still be tearing down
pub fn viz_off<R: Runtime>(app: &tauri::AppHandle<R>) {
    VIZ_ON.store(false, Ordering::Relaxed);
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval("window.__ytune__?.setViz?.(false)");
    }
}

/// Asks the YTM page to resend thumbnail/queue on the next state emit (popup (re)shown).
pub fn request_full_state<R: Runtime>(app: &tauri::AppHandle<R>) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval("window.__ytune__?.resendFull?.()");
    }
}

#[tauri::command]
pub fn set_viz_enabled<R: Runtime>(app: tauri::AppHandle<R>, on: bool) {
    VIZ_WANTED.store(on, Ordering::Relaxed);
    sync_viz(&app);
}

#[tauri::command]
pub fn discord_get<R: Runtime>(app: tauri::AppHandle<R>) -> bool {
    discord_enabled_get(&app)
}

#[tauri::command]
pub fn discord_set<R: Runtime>(app: tauri::AppHandle<R>, enabled: bool) {
    discord_enabled_set(&app, enabled);
    if !enabled {
        if let Some(discord) = app.try_state::<crate::discord::DiscordState>() {
            let mut guard = discord.0.lock().unwrap();
            if let Some(client) = guard.as_mut() {
                let _ = client.clear_activity();
            }
        }
    }
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(&format!("window.__ytune__?.setDiscordState?.({})", enabled));
    }
    let _ = app.emit("ytune-discord-state", enabled);
}

#[tauri::command]
pub fn discord_song_link_get<R: Runtime>(app: tauri::AppHandle<R>) -> bool {
    tray_song_link_get(&app)
}

#[tauri::command]
pub fn discord_song_link_set<R: Runtime>(app: tauri::AppHandle<R>, enabled: bool) {
    tray_song_link_set(&app, enabled);
    // Force Discord to re-render on the next poll cycle
    if let Some(ts) = app.try_state::<crate::DiscordTrackState>() {
        ts.0.lock().unwrap().2 = 0;
    }
}

#[tauri::command]
pub fn discord_bar_style_get<R: Runtime>(app: tauri::AppHandle<R>) -> u8 {
    tray_bar_style_get(&app)
}

#[tauri::command]
pub fn discord_bar_style_set<R: Runtime>(app: tauri::AppHandle<R>, style: u8) {
    tray_bar_style_set(&app, style);
    if let Some(ts) = app.try_state::<crate::DiscordTrackState>() {
        ts.0.lock().unwrap().2 = 0;
    }
}

#[tauri::command]
pub fn show_main_window<R: Runtime>(app: tauri::AppHandle<R>) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.set_focus();
        crate::set_mem_low(&w, false);
    }
}

#[tauri::command]
pub fn hide_tray_popup<R: Runtime>(app: tauri::AppHandle<R>) {
    crate::tray::close_tray_popup(&app);
}

#[tauri::command]
pub fn player_control<R: Runtime>(app: tauri::AppHandle<R>, action: String) {
    if let Some(main) = app.get_webview_window("main") {
        if let Some(idx_str) = action.strip_prefix("queue_jump_") {
            if let Ok(idx) = idx_str.parse::<usize>() {
                let _ = main.eval(&format!("window.__ytune__?.queueJump({})", idx));
            }
            return;
        }
        let js = match action.as_str() {
            "play_pause" => "window.__ytune__?.playPause()",
            "next"       => "window.__ytune__?.next()",
            "previous"   => "window.__ytune__?.previous()",
            "like"       => "window.__ytune__?.like()",
            "dislike"    => "window.__ytune__?.dislike()",
            "shuffle"    => "window.__ytune__?.shuffle()",
            "repeat"     => "window.__ytune__?.repeat()",
            _ => return,
        };
        let _ = main.eval(js);
    }
}

fn animate_popup(
    popup: tauri::WebviewWindow<impl Runtime>,
    start_w: i32, start_h: i32,
    target_w: i32, target_h: i32,
    start_x: i32, bottom: i32,
    mp_x: i32, mp_y: i32, ms_w: i32, ms_h: i32,
    margin: i32,
) {
    std::thread::spawn(move || {
        const DURATION_MS: f64 = 90.0;
        let start = std::time::Instant::now();
        loop {
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            let t = (elapsed / DURATION_MS).min(1.0);
            let e = 1.0 - (1.0 - t).powi(3); // ease-out cubic
            let w = (start_w as f64 + (target_w - start_w) as f64 * e).round() as i32;
            let h = (start_h as f64 + (target_h - start_h) as f64 * e).round() as i32;
            let x = start_x.clamp(mp_x + margin, mp_x + ms_w - w - margin);
            let y = (bottom - h).clamp(mp_y + margin, mp_y + ms_h - h - margin);
            let _ = popup.set_size(tauri::Size::Physical(tauri::PhysicalSize {
                width: w as u32, height: h as u32,
            }));
            let _ = popup.set_position(tauri::Position::Physical(tauri::PhysicalPosition { x, y }));
            if t >= 1.0 { break; }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
    });
}

#[tauri::command]
pub fn set_popup_size<R: Runtime>(app: tauri::AppHandle<R>, width: f64, height: f64) {
    let Some(popup)   = app.get_webview_window("tray-popup") else { return };
    let Ok(cur_size)  = popup.inner_size()                   else { return };
    let Ok(pos)       = popup.outer_position()               else { return };
    let cx = pos.x + cur_size.width  as i32 / 2;
    let cy = pos.y + cur_size.height as i32 / 2;
    let Some(monitor) = monitor_at(&app, cx, cy) else { return };
    let scale  = monitor.scale_factor();
    let margin = (8.0 * scale) as i32;
    let mp_x   = monitor.position().x;
    let mp_y   = monitor.position().y;
    let ms_w   = monitor.size().width  as i32;
    let ms_h   = monitor.size().height as i32;
    let target_w = (width  * scale).round() as i32;
    let target_h = (height * scale).round() as i32;
    let bottom   = pos.y + cur_size.height as i32;
    animate_popup(popup,
        cur_size.width as i32, cur_size.height as i32,
        target_w, target_h,
        pos.x, bottom, mp_x, mp_y, ms_w, ms_h, margin,
    );
}

#[tauri::command]
pub fn resize_popup<R: Runtime>(app: tauri::AppHandle<R>, height: f64) {
    let Some(popup)   = app.get_webview_window("tray-popup") else { return };
    let Ok(cur_size)  = popup.inner_size()                   else { return };
    let Ok(pos)       = popup.outer_position()               else { return };
    let cx = pos.x + cur_size.width  as i32 / 2;
    let cy = pos.y + cur_size.height as i32 / 2;
    let Some(monitor) = monitor_at(&app, cx, cy) else { return };
    let scale    = monitor.scale_factor();
    let margin   = (8.0 * scale) as i32;
    let mp_x     = monitor.position().x;
    let mp_y     = monitor.position().y;
    let ms_w     = monitor.size().width  as i32;
    let ms_h     = monitor.size().height as i32;
    let target_h = (height * scale).round() as i32;
    let bottom   = pos.y + cur_size.height as i32;
    animate_popup(popup,
        cur_size.width as i32, cur_size.height as i32,
        cur_size.width as i32, target_h,
        pos.x, bottom, mp_x, mp_y, ms_w, ms_h, margin,
    );
}

#[tauri::command]
pub fn player_seek<R: Runtime>(app: tauri::AppHandle<R>, position: f64) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(&format!("window.__ytune__?.seek({})", position));
    }
}

#[tauri::command]
pub fn player_volume<R: Runtime>(app: tauri::AppHandle<R>, volume: f64) {
    if let Some(main) = app.get_webview_window("main") {
        let _ = main.eval(&format!("window.__ytune__?.setVolume({})", volume));
    }
}

#[tauri::command]
pub fn read_clipboard() -> String {
    arboard::Clipboard::new().ok()
        .and_then(|mut c| c.get_text().ok())
        .unwrap_or_default()
}

#[tauri::command]
pub fn autostart_get<R: Runtime>(app: tauri::AppHandle<R>) -> bool {
    use tauri_plugin_autostart::ManagerExt;
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
pub fn autostart_set<R: Runtime>(app: tauri::AppHandle<R>, enabled: bool) {
    use tauri_plugin_autostart::ManagerExt;
    // Mark as explicitly configured so first-launch logic never overrides
    if let Ok(flag) = app.path().app_config_dir().map(|d| d.join("autostart_configured")) {
        let _ = std::fs::create_dir_all(flag.parent().unwrap_or(&flag));
        let _ = std::fs::write(&flag, b"1");
    }
    if enabled { let _ = app.autolaunch().enable(); }
    else        { let _ = app.autolaunch().disable(); }
}

#[tauri::command]
pub fn navigate_ytm<R: Runtime>(app: tauri::AppHandle<R>, url: String) -> Result<(), String> {
    let url = url.trim().to_string();
    if !url.contains("music.youtube.com") {
        return Err("Not a YouTube Music URL".into());
    }
    if let Some(main) = app.get_webview_window("main") {
        let parsed = tauri::Url::parse(&url).map_err(|e| e.to_string())?;
        let _ = app.emit("ytune-navigating", ());
        let _ = main.navigate(parsed);
    }
    Ok(())
}
