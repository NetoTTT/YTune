mod commands;
mod discord;
mod inject;
mod tray;

use std::sync::Mutex;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    Emitter, Listener, Manager, WebviewUrl, WebviewWindowBuilder, WindowEvent,
};
use tauri_plugin_deep_link::DeepLinkExt;

use discord::{DiscordState, DiscordTrackState};
use discord_rich_presence::DiscordIpc;
use inject::INJECT_JS;

fn percent_decode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(hex) = std::str::from_utf8(&b[i+1..i+3]) {
                if let Ok(byte) = u8::from_str_radix(hex, 16) {
                    out.push(byte as char);
                    i += 3;
                    continue;
                }
            }
        } else if b[i] == b'+' {
            out.push(' ');
        } else {
            out.push(b[i] as char);
        }
        i += 1;
    }
    out
}

fn parse_navigate_url(url_str: &str) -> Option<String> {
    if !url_str.starts_with("ytune://open") { return None; }
    let query = url_str.split_once('?').map(|(_, q)| q)?;
    let target = query.split('&')
        .find(|p| p.starts_with("url="))
        .map(|p| percent_decode(p.trim_start_matches("url=")))?;
    if target.contains("music.youtube.com") { Some(target) } else { None }
}

fn apply_navigate_url(app: &tauri::AppHandle, url: String) {
    if let Some(main) = app.get_webview_window("main") {
        if let Ok(parsed) = tauri::Url::parse(&url) {
            let _ = app.emit("ytune-navigating", ());
            let _ = main.navigate(parsed);
        }
    }
}

/// WebView2 MemoryUsageTargetLevel: Low while the YTM window is hidden/minimized (audio keeps
/// playing, JS keeps running; it only trims the working set), Normal when shown again.
#[cfg(windows)]
pub fn set_mem_low<R: tauri::Runtime>(w: &tauri::WebviewWindow<R>, low: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use windows::core::Interface;
    // Resized fires constantly while dragging; only touch WebView2 on an actual change
    static MEM_LOW: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    if MEM_LOW.swap(low, std::sync::atomic::Ordering::Relaxed) == low { return; }
    // While hidden/minimized, stop compositing the music-video surface (GPU textures + overlay).
    // The <video> element stays in the DOM and keeps playing audio; only its container is undisplayed.
    let _ = w.eval(&format!(
        "(()=>{{let s=document.getElementById('ytune-bgcss');if(!s){{s=document.createElement('style');s.id='ytune-bgcss';s.textContent='html.ytune-bg .html5-video-container{{display:none!important}}';(document.head||document.documentElement).appendChild(s);}}document.documentElement.classList.toggle('ytune-bg',{low});}})()"
    ));
    let _ = w.with_webview(move |pv| unsafe {
        if let Ok(core) = pv.controller().CoreWebView2() {
            if let Ok(w19) = core.cast::<ICoreWebView2_19>() {
                let _ = w19.SetMemoryUsageTargetLevel(if low {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW
                } else {
                    COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL
                });
            }
        }
    });
}

#[cfg(not(windows))]
pub fn set_mem_low<R: tauri::Runtime>(_w: &tauri::WebviewWindow<R>, _low: bool) {}

/// WebView2 browser args, shared by every window: WebView2 refuses a second webview whose
/// args differ (same user data dir), and setting them replaces wry's defaults, so keep those.
/// RAM trims (phase 4): Translate/OptimizationHints/MediaRouter/Autofill server = background
/// services ytune never uses; BackForwardCache is useless in the YTM SPA; SpareRenderer stops
/// Chromium pre-spawning an idle renderer (~40 MB). --optimize-for-size makes V8 favor heap size.
/// NOTE: args are per environment, so both windows must keep using this exact const.
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,Translate,OptimizationHints,MediaRouter,AutofillServerCommunication,BackForwardCache,SpareRendererForSitePerProcess --js-flags=--optimize-for-size";
// Riskier levers, deliberately NOT applied (measure first, then append to BROWSER_ARGS):
//  - site isolation off (merges Google iframes into the YTM renderer, ~40-50 MB, weaker isolation):
//    add ",IsolateOrigins,site-per-process" to the list above + " --disable-site-isolation-trials"
//  - " --disable-accelerated-video-decode" (GPU pools -30..100 MB, but video decode goes to CPU)
//  - " --disable-gpu" (GPU process mostly gone, CPU/battery up, YTM scroll in software): last resort

/// Idle reload of YTM (caps its own long-session memory growth): only after this long paused
const IDLE_RELOAD_AFTER: std::time::Duration = std::time::Duration::from_secs(30 * 60);
/// ...and never more often than this, even if it stays paused for hours
const IDLE_RELOAD_MIN_GAP: std::time::Duration = std::time::Duration::from_secs(2 * 60 * 60);
const IDLE_CHECK_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

fn start_idle_reload_thread(app: tauri::AppHandle) {
    // App start counts as "paused" until the first playing state arrives
    if let Ok(mut p) = discord::PAUSED_SINCE.lock() { p.get_or_insert_with(std::time::Instant::now); }
    std::thread::spawn(move || {
        let mut last_reload: Option<std::time::Instant> = None;
        loop {
            std::thread::sleep(IDLE_CHECK_EVERY);
            let paused_for = discord::PAUSED_SINCE.lock().ok()
                .and_then(|g| *g).map(|t| t.elapsed());
            let Some(paused_for) = paused_for else { continue };
            if paused_for < IDLE_RELOAD_AFTER { continue; }
            if last_reload.is_some_and(|t| t.elapsed() < IDLE_RELOAD_MIN_GAP) { continue; }
            let Some(main) = app.get_webview_window("main") else { continue };
            // Only while nobody is looking at it: hidden to tray or minimized, and unfocused
            let visible = main.is_visible().unwrap_or(true);
            let minimized = main.is_minimized().unwrap_or(false);
            let focused = main.is_focused().unwrap_or(true);
            if focused || (visible && !minimized) { continue; }
            if app.get_webview_window("tray-popup").is_some() { continue; }
            println!("[ytune] idle reload (paused {}s)", paused_for.as_secs());
            // JS re-checks video.paused and refuses if audio is playing
            let _ = main.eval("window.__ytune__?.idleReload?.()");
            last_reload = Some(std::time::Instant::now());
        }
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .plugin(tauri_plugin_single_instance::init(|app, args, _cwd| {
            // Always show/focus the main window when a second instance is blocked
            if let Some(w) = app.get_webview_window("main") {
                let _ = w.show();
                let _ = w.set_focus();
                set_mem_low(&w, false);
            }
            // On Windows, deep links arrive as args to the blocked second instance.
            // single_instance forwards them here — deep_link's on_open_url won't fire.
            for arg in &args {
                if let Some(url) = parse_navigate_url(arg) {
                    apply_navigate_url(app, url);
                    break;
                }
            }
        }))
        .manage(DiscordState(Mutex::new(None)))
        .manage(DiscordTrackState(Mutex::new((String::new(), 0, 0, false, String::new(), false))))
        .setup(|app| {
            // Using events (plugin:event|emit) instead of commands because Tauri 2 only allows
            // plugin commands from remote origins — user commands require a plugin + permission file.
            let _ = app.deep_link().register_all();

            // on_open_url fires when the app itself is launched with a deep link (first instance,
            // or some platforms). On Windows with single_instance, see the callback above instead.
            let handle_deeplink = app.handle().clone();
            app.deep_link().on_open_url(move |event| {
                for url in event.urls() {
                    let s = url.to_string();
                    if let Some(nav) = parse_navigate_url(&s) {
                        apply_navigate_url(&handle_deeplink, nav);
                        break;
                    }
                }
            });

            // First-launch autostart: enable automatically unless user has explicitly toggled it
            {
                use tauri_plugin_autostart::ManagerExt;
                let flag_path = app.path().app_config_dir()
                    .map(|d| d.join("autostart_configured"));
                let already_configured = flag_path.as_ref()
                    .map(|p| p.exists())
                    .unwrap_or(true);
                if !already_configured {
                    let _ = app.autolaunch().enable();
                    if let Ok(ref p) = flag_path {
                        let _ = std::fs::create_dir_all(p.parent().unwrap_or(p));
                        let _ = std::fs::write(p, b"1");
                    }
                }
            }

            let handle = app.handle().clone();
            app.listen("ytune-state", move |event| {
                discord::handle_player_state(&handle, event.payload());
            });

            let handle_opener = app.handle().clone();
            app.listen("ytune-open-url", move |event| {
                if let Ok(url) = serde_json::from_str::<String>(event.payload()) {
                    use tauri_plugin_opener::OpenerExt;
                    let _ = handle_opener.opener().open_url(url, None::<&str>);
                }
            });

            let handle_popup = app.handle().clone();
            app.listen("ytune-toggle-popup", move |_| {
                tray::toggle_tray_popup(&handle_popup);
            });

            // Update available: show badge+item in YTM modal and forward install-update to popup
            let handle_upd = app.handle().clone();
            app.listen("ytune-update-available", move |event| {
                let version = serde_json::from_str::<serde_json::Value>(event.payload())
                    .ok()
                    .and_then(|v| v["version"].as_str().map(|s| s.to_string()))
                    .unwrap_or_default();
                if let Some(main) = handle_upd.get_webview_window("main") {
                    let safe = version.replace('\'', "\\'");
                    let _ = main.eval(&format!("window.__ytune__?.showUpdateNotif?.('{safe}')"));
                }
            });
            let handle_install = app.handle().clone();
            app.listen("ytune-install-update", move |_| {
                let _ = handle_install.emit("ytune-install-update", ());
            });

            let handle_state_req = app.handle().clone();
            app.listen("ytune-discord-state-request", move |_| {
                let enabled = tray::discord_enabled_get(&handle_state_req);
                if let Some(main) = handle_state_req.get_webview_window("main") {
                    let _ = main.eval(&format!("window.__ytune__?.setDiscordState?.({})", enabled));
                }
            });

            let handle_discord = app.handle().clone();
            app.listen("ytune-discord-toggle", move |_| {
                let new_val = !tray::discord_enabled_get(&handle_discord);
                tray::discord_enabled_set(&handle_discord, new_val);
                if !new_val {
                    if let Some(d) = handle_discord.try_state::<discord::DiscordState>() {
                        let mut g = d.0.lock().unwrap();
                        if let Some(c) = g.as_mut() { let _ = c.clear_activity(); }
                    }
                }
                if let Some(main) = handle_discord.get_webview_window("main") {
                    let _ = main.eval(&format!("window.__ytune__?.setDiscordState?.({})", new_val));
                }
                let _ = handle_discord.emit("ytune-discord-state", new_val);
            });

            let handle2 = app.handle().clone();
            app.listen("ytune-viz", move |event| {
                if !commands::VIZ_ON.load(std::sync::atomic::Ordering::Relaxed) { return; }
                // Relay the raw JSON text only to the popup (no re-parse; popup JSON.parses strings)
                let _ = handle2.emit_to("tray-popup", "player-viz", event.payload());
            });

            // Popup mounted (first build): resend thumb/queue and re-sync the viz gate
            let handle_ready = app.handle().clone();
            app.listen("ytune-popup-ready", move |_| {
                // Popup is recreated on every open: replay the cached state right away
                let last = discord::LAST_STATE.lock().ok().and_then(|g| g.clone());
                if let Some(state) = last {
                    let _ = handle_ready.emit_to("tray-popup", "player_state_changed", &state);
                }
                commands::request_full_state(&handle_ready);
                commands::sync_viz(&handle_ready);
            });
            // YTM page (re)loaded: its viz flag starts off, push the current gate
            let handle_page = app.handle().clone();
            app.listen("ytune-page-ready", move |_| {
                commands::sync_viz(&handle_page);
            });

            WebviewWindowBuilder::new(
                app,
                "main",
                WebviewUrl::External("https://music.youtube.com".parse().unwrap()),
            )
            .title("ytune")
            .user_agent({
                #[cfg(target_os = "macos")]
                { "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36" }
                #[cfg(target_os = "linux")]
                { "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36" }
                #[cfg(not(any(target_os = "macos", target_os = "linux")))]
                { "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/125.0.0.0 Safari/537.36" }
            })
            .inner_size(1200.0, 800.0)
            .min_inner_size(400.0, 400.0)
            .on_navigation(|url| {
                println!("[ytune] navigating to: {}", url);
                true
            })
            .initialization_script(INJECT_JS)
            .additional_browser_args(BROWSER_ARGS)
            .build()?;

            #[cfg(debug_assertions)]
            {
                let h = app.handle().clone();
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_secs(4));
                    if let Some(w) = h.get_webview_window("main") {
                        let _ = w.show();
                        let _ = w.set_focus();
                        set_mem_low(&w, false);
                    }
                });
            }

            discord::start_discord_thread(app.handle().clone());
            start_idle_reload_thread(app.handle().clone());

            let widget = MenuItem::with_id(app, "widget", "Open widget", true, None::<&str>)?;
            let show   = MenuItem::with_id(app, "show",   "Show ytune",  true, None::<&str>)?;
            let quit   = MenuItem::with_id(app, "quit",   "Quit",        true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&widget, &show, &quit])?;

            let tray_icon = tauri::image::Image::from_bytes(
                include_bytes!("../icons/tray-icon.png")
            ).unwrap_or_else(|_| app.default_window_icon().unwrap().clone());

            TrayIconBuilder::new()
                .icon(tray_icon)
                .tooltip("ytune")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, event| match event.id.as_ref() {
                    "widget" => tray::toggle_tray_popup(app),
                    "show" => {
                        if let Some(w) = app.get_webview_window("main") {
                            let _ = w.show();
                            let _ = w.set_focus();
                            set_mem_low(&w, false);
                        }
                    }
                    "quit" => std::process::exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        tray::toggle_tray_popup(tray.app_handle());
                    }
                })
                .build(app)?;

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                if window.label() == "main" {
                    let _ = window.hide();
                    api.prevent_close();
                    if let Some(w) = window.app_handle().get_webview_window("main") {
                        set_mem_low(&w, true);
                    }
                }
            }
            // Minimize/restore also arrive as Resized: trim the YTM working set while minimized
            if let WindowEvent::Resized(_) = event {
                if window.label() == "main" {
                    if let Some(w) = window.app_handle().get_webview_window("main") {
                        set_mem_low(&w, w.is_minimized().unwrap_or(false));
                    }
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::show_main_window,
            commands::hide_tray_popup,
            commands::resize_popup,
            commands::player_control,
            commands::player_seek,
            commands::player_volume,
            commands::discord_get,
            commands::discord_set,
            commands::discord_song_link_get,
            commands::discord_song_link_set,
            commands::discord_bar_style_get,
            commands::discord_bar_style_set,
            commands::set_popup_size,
            commands::navigate_ytm,
            commands::read_clipboard,
            commands::autostart_get,
            commands::autostart_set,
            commands::set_viz_enabled,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
