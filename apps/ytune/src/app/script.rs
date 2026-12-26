// Test driver (--script): steps run one after another on the UI thread.
use super::*;

// ---------------- test script ----------------

/// "wait:5;search:q;filter:1;act:1,0,0;waitplay:60;seek:0.98;next;prev;toggle;vol:0.5;expand:1;
///  theme:3;hide;show;scroll:6;queue:3;mark:name;quit". `mark:NAME` is a screenshot cue for run.ps1.
pub(super) fn run_script(app: Rc<App>, steps: Rc<Vec<String>>, i: usize) {
    let Some(step) = steps.get(i).cloned() else { return };
    let (cmd, a) = step.split_once(':').unwrap_or((step.as_str(), ""));
    let a = a.to_string();
    log("script", json!({ "step": step }));
    let next = {
        let (app, steps) = (app.clone(), steps.clone());
        move |delay: f64| Timer::single_shot(Duration::from_secs_f64(delay), move || run_script(app, steps, i + 1))
    };
    let num = |k: usize| a.split(',').nth(k).and_then(|x| x.trim().parse::<f64>().ok()).unwrap_or(0.0);
    match cmd {
        "wait" => return next(num(0).max(0.0)),
        "mark" | "markl" | "markm" => return next(5.0),
        "home" => {
            app.ui.set_page(0);
            app.load_home();
        }
        "page" => {
            app.ui.set_expanded(false);
            app.ui.set_page(num(0) as i32);
        }
        "click" => {
            // Synthetic left click at logical (x, y): goes through Slint's real hit-testing.
            use slint::platform::{PointerEventButton, WindowEvent};
            // Negative coordinates count from the right / bottom edge of the window.
            let w = app.ui.window();
            let size = w.size().to_logical(w.scale_factor());
            let (x, y) = (num(0) as f32, num(1) as f32);
            let position = slint::LogicalPosition::new(if x < 0.0 { size.width + x } else { x }, if y < 0.0 { size.height + y } else { y });
            w.dispatch_event(WindowEvent::PointerMoved { position });
            w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
            w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
            log("click", json!({ "x": position.x, "y": position.y, "expanded": app.ui.get_expanded(), "page": app.ui.get_page() }));
        }
        "search" => {
            app.ui.set_query(a.clone().into());
            app.do_search(a);
        }
        "filter" => app.set_filter(num(0) as i32),
        "open" => {
            // open:BROWSE_ID,kind
            let mut it = a.split(',');
            let id = it.next().unwrap_or("").to_string();
            let kind = it.next().unwrap_or("list").to_string();
            app.open_page(json!({ "browseId": id, "kind": kind, "title": "" }), true);
        }
        "back" => app.back(),
        "dumpbrowse" => {
            let api = app.api.clone();
            let id = a.clone();
            std::thread::spawn(move || {
                let r = api.call("browse", json!({ "browseId": id }));
                let _ = std::fs::write(std::env::temp_dir().join("ytl-browse.json"), r.map(|v| v.to_string()).unwrap_or_else(|e| e));
            });
        }
        "dumpnext" => {
            // raw "next" answer for a video id, to a file (test driver)
            let api = app.api.clone();
            let id = a.clone();
            std::thread::spawn(move || {
                let r = api.call("next", json!({ "videoId": id, "playlistId": format!("RDAMVM{id}"), "isAudioOnly": true }));
                let _ = std::fs::write(std::env::temp_dir().join("ytl-next.json"), r.map(|v| v.to_string()).unwrap_or_else(|e| e));
            });
        }
        "playid" => app.start_radio(json!({ "kind": "song", "videoId": a, "title": a })),
        "dplay" => app.detail_play(num(0) as i32),
        "more" => app.more(num(0) as i32, num(1) as usize),
        "playitem" => app.play_item(num(0) as i32, num(1) as usize, num(2) as usize),
        "libtab" => app.set_lib_tab(num(0) as i32),
        "nptab" => app.set_np_tab(num(0) as i32),
        "artist" => app.open_artist(),
        "detaily" => app.ui.set_detail_y(num(0) as f32),
        "searchy" => app.ui.set_search_y(num(0) as f32),
        "liby" => app.ui.set_lib_y(num(0) as f32),
        "libmock" => {
            // Fictional library content (no login in tests): checks the grid / rows layout only.
            app.st.borrow_mut().logged = true;
            app.ui.set_logged(true);
            app.ui.set_page(LIBRARY);
            let grid = num(0) != 0.0;
            let items: Vec<Value> = (1..=11).map(|i| if grid {
                json!({ "kind": "playlist", "title": format!("Playlist de Teste {i}"), "subtitle": "Usuário Fictício • 12 músicas", "browseId": format!("VLmock{i}") })
            } else {
                json!({ "kind": "song", "title": format!("Faixa Inventada {i}"), "artist": "Banda Fictícia", "album": "Álbum Imaginário", "videoId": format!("mockvid{i:04}"), "duration": "3:21" })
            }).collect();
            let shelves = vec![json!({ "title": if grid { "" } else { "Hoje" }, "type": if grid { "grid" } else { "rows" }, "items": items })];
            app.st.borrow_mut().lib_all = shelves.clone();
            app.ui.set_lib_msg("".into());
            app.fill(LIBRARY, shelves);
        }
        "libreal" => {
            app.st.borrow_mut().logged = false;
            app.ui.set_logged(false);
            app.ui.set_page(LIBRARY);
            app.load_library();
        }
        "act" => app.activate(num(0) as i32, num(1) as usize, num(2) as usize),
        "queue" => app.play_index(num(0) as usize),
        "next" => app.step(1),
        "prev" => app.prev(),
        "toggle" => app.toggle(),
        "seek" => app.seek(num(0) as f32),
        "vol" => app.set_volume(num(0) as f32),
        "expand" => {
            app.ui.set_expanded(num(0) != 0.0);
            app.lyrics_clock();
        }
        "sety" => app.ui.set_settings_y(num(0) as f32),
        "dumpsearch" => {
            let d = app.search.data.borrow();
            log("dumpsearch", json!(d.iter().map(|sh| json!({ "title": sh["title"], "items": sh["items"].as_array().map(|a| a.iter().take(12)
                .map(|x| format!("{} | {} | {}", x["kind"].as_str().unwrap_or(""), x["title"].as_str().unwrap_or(""),
                    if x["kind"] == "song" { row_sub(x) } else { x["subtitle"].as_str().unwrap_or("").to_string() })).collect::<Vec<_>>()) })).collect::<Vec<_>>()));
        }
        "dumppage" => {
            let d = app.detail.data.borrow();
            log("dumppage", json!({ "meta": { "kind": app.detail_meta.borrow()["kind"], "tracks": app.detail_meta.borrow()["tracks"] },
                "shelves": d.iter().map(|sh| json!({ "title": sh["title"], "type": sh["type"], "n": sh["items"].as_array().map(|a| a.len()),
                "first": sh["items"][0]["title"], "sub": if sh["items"][0]["kind"] == "song" { json!(row_sub(&sh["items"][0])) } else { sh["items"][0]["subtitle"].clone() } })).collect::<Vec<_>>() }));
        }
        "state" => log("state", json!({ "expanded": app.ui.get_expanded(), "page": app.ui.get_page(), "playing": app.st.borrow().playing,
            "vol": app.st.borrow().volume, "t": app.st.borrow().t, "w": app.ui.window().size().width, "h": app.ui.window().size().height })),
        "theme" => app.set_theme(num(0) as usize),
        "login" => app.login(),
        "loginclose" => app.close_login(),
        "logout" => app.logout(),
        "like" => app.like(),
        "dislike" => app.dislike(),
        "discord" => app.set_discord(num(0) != 0.0),
        "scrobble" => app.set_scrobble(num(0) != 0.0),
        "dbar" => app.set_discord_bar(num(0) as i32),
        "autostart" => app.set_autostart(num(0) != 0.0),
        "hotkey" => app.hotkey(a.trim()),
        // hkedit:row  hkkey:K,ctrl,alt,shift (K: a letter, "space", "right", "left", "esc", "f5")
        "hkedit" => app.hk_edit(num(0) as i32),
        "hkreset" => app.hk_reset(),
        "copylink" => app.copy_link(-2, 0, 0),
        "hkkey" => {
            let k = a.split(',').next().unwrap_or("").trim();
            let t = match k {
                "space" => " ".to_string(),
                "right" => "\u{F703}".into(),
                "left" => "\u{F702}".into(),
                "pgup" => "\u{F72C}".into(),
                "pgdn" => "\u{F72D}".into(),
                "esc" => "\u{1b}".into(),
                f if f.starts_with('f') && f.len() > 1 => char::from_u32(0xF703 + f[1..].parse::<u32>().unwrap_or(1)).map(String::from).unwrap_or_default(),
                x => x.to_string(),
            };
            app.hk_key(&t, num(1) != 0.0, num(2) != 0.0, num(3) != 0.0);
        }
        "prefer" => app.set_prefer_video(num(0) != 0.0),
        "gpu" => app.set_gpu_off(num(0) != 0.0),
        "lang" => app.set_lang(num(0) as i32),
        "prepmock" => {
            // Fictional tracks: an ATV/OMV pair given as primary+counterpart, a duplicate by title+artist
            // in the other version, an exact duplicate id and a banned id.
            let t = |id: &str, title: &str, artist: &str, mvt: &str| json!({ "kind": "song", "videoId": id, "title": title, "artist": artist, "mvt": mvt });
            let mut a = t("mockATV0001", "Canção Teste", "Banda Fictícia", "ATV");
            a["alt"] = t("mockOMV0001", "Canção Teste (Clipe Oficial)", "Banda Fictícia", "OMV");
            let q = vec![a, t("mockATV0002", "Outra Faixa", "Grupo Inventado", "ATV"),
                t("mockOMV0002", "Outra Faixa (Official Video)", "Grupo Inventado", "OMV"),
                t("mockATV0002", "Outra Faixa", "Grupo Inventado", "ATV"),
                t("mockBAN0001", "Faixa Banida", "Ninguém", "ATV"),
                t("mockOMV0003", "Só Clipe", "Artista X", "OMV")];
            app.st.borrow_mut().banned.insert("mockBAN0001".into());
            let out = app.prep_queue(q, &[]);
            app.st.borrow_mut().banned.remove("mockBAN0001");
            log("prepmock", json!({ "prefer_video": app.st.borrow().prefer_video, "ids": out.iter().map(|x| x["videoId"].clone()).collect::<Vec<_>>() }));
        }
        "dump" => log("dump", json!({ "settings": *app.settings.borrow(), "rating": app.st.borrow().rating, "logged": app.st.borrow().logged,
            "queue": app.st.borrow().queue.iter().take(25).map(|x| json!({"t": x["title"], "a": song_sub(x), "mvt": x["mvt"], "alt": x["alt"]["mvt"]})).collect::<Vec<_>>(),
            "autostart_reg": autostart_on() })),
        "qmove" => app.queue_move(num(0) as usize, num(1) as usize),
        "qrm" => app.queue_remove(num(0) as usize),
        "shuffle" => {
            if (num(0) != 0.0) != app.st.borrow().shuffle {
                app.toggle_shuffle();
            }
        }
        "repeat" => {
            let want = num(0).clamp(0.0, 2.0) as u8;
            while app.st.borrow().repeat != want {
                app.cycle_repeat();
            }
        }
        "qdump" => log("qdump", json!({ "idx": app.st.borrow().idx, "shuffle": app.st.borrow().shuffle, "repeat": app.st.borrow().repeat, // diag-ok: truncated public titles, script-only
            "q": app.st.borrow().queue.iter().map(|x| x["title"].as_str().unwrap_or("").chars().take(24).collect::<String>()).collect::<Vec<_>>() })),
        "mini" => {
            // mini:1 = open pinned (stays open without focus, for screenshots), mini:0 = close.
            if num(0) != 0.0 {
                app.mini_pinned.set(true);
                if app.mini.borrow().is_none() {
                    app.toggle_mini(None);
                }
            } else {
                app.mini_pinned.set(false);
                app.close_mini("script");
            }
        }
        "miniact" => app.mini_act(&a),
        "minisize" => {
            // minisize:W,H (logical) - test driver / screenshots
            if let Some(m) = app.mini.borrow().as_ref() {
                m.win.window().set_size(slint::LogicalSize::new(num(0) as f32, num(1) as f32));
                // fully on screen (a part off the screen is not painted, so screenshots get black edges)
                m.win.window().set_position(slint::PhysicalPosition::new(120, 80));
            }
        }
        "fxmini" => app.set_fx(1, num(0) as i32),
        "qlast" => {
            let n = app.st.borrow().queue.len();
            if n > 0 {
                app.play_index(n - 1);
            }
        }
        "miniclick" => {
            // Synthetic click at logical (x, y) in the mini player (real Slint hit-testing).
            use slint::platform::{PointerEventButton, WindowEvent};
            let m = app.mini.borrow();
            if let Some(m) = m.as_ref() {
                let position = slint::LogicalPosition::new(num(0) as f32, num(1) as f32);
                let w = m.win.window();
                w.dispatch_event(WindowEvent::PointerMoved { position });
                w.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
                w.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
                log("miniclick", json!({ "x": position.x, "y": position.y }));
            }
        }
        "fakead" => {
            // Test-only stale-ad simulations inside the hidden page (fictional, never touches a real ad):
            // 1 = leftover "ad-showing" class while the track plays, 2 = a visible leftover ad overlay only,
            // 3 = ad class with the video clock frozen (playbackRate 0), 0 = undo all.
            let js = match num(0) as i32 {
                1 => "(()=>{const m=document.getElementById('movie_player');m&&m.classList.add('ad-showing');})()",
                2 => "(()=>{let d=document.getElementById('__fake_ov');if(!d){d=document.createElement('div');d.id='__fake_ov';d.className='ytp-ad-player-overlay';d.style.cssText='position:fixed;left:0;top:0;width:50px;height:50px;background:red;z-index:9';document.body.appendChild(d);}})()",
                3 => "(()=>{const m=document.getElementById('movie_player');m&&m.classList.add('ad-showing');const v=document.querySelector('video');if(v)v.playbackRate=0;})()",
                _ => "(()=>{const m=document.getElementById('movie_player');m&&m.classList.remove('ad-showing');const d=document.getElementById('__fake_ov');d&&d.remove();const v=document.querySelector('video');if(v)v.playbackRate=1;})()",
            };
            if let Some(p) = app.player.borrow().as_ref() {
                p.eval(js);
            }
        }
        "minimock" => {
            // Fictional ad on the mini player only (visual check, no real ad).
            FAKE_MINI_AD.store(num(0) != 0.0, std::sync::atomic::Ordering::Relaxed);
            app.mini_sync();
        }
        "move" => {
            // Synthetic pointer move (hover) at logical (x, y) in the main window.
            use slint::platform::WindowEvent;
            let w = app.ui.window();
            let size = w.size().to_logical(w.scale_factor());
            let (x, y) = (num(0) as f32, num(1) as f32);
            let position = slint::LogicalPosition::new(if x < 0.0 { size.width + x } else { x }, if y < 0.0 { size.height + y } else { y });
            w.dispatch_event(WindowEvent::PointerMoved { position });
        }
        "updcheck" => app.update_check(),
        "updinstall" => app.update_install(),
        "fadems" => FADE_MS.store(num(0).max(1.0) as u32, std::sync::atomic::Ordering::Relaxed),
        "fakeskip" => {
            let on = num(0) != 0.0;
            FAKE_SKIP.store(on, std::sync::atomic::Ordering::Relaxed);
            app.ui.set_ad(on);
            app.ui.set_can_skip(on);
            app.toast_sync();
        }
        "hide" => {
            let _ = app.ui.hide();
            log("window", json!({ "visible": false }));
        }
        "show" => app.show_window(),
        "tray" => app.tray_cmd(match a.as_str() {
            "mini" => TrayCmd::Mini(None),
            "toggle" => TrayCmd::Toggle,
            "next" => TrayCmd::Next,
            "prev" => TrayCmd::Prev,
            "together" => TrayCmd::Together,
            "quit" => TrayCmd::Quit,
            _ => TrayCmd::Show,
        }),
        "waitplay" => {
            // Waits until the wanted track is really playing (not an ad), up to N seconds.
            let deadline = Instant::now() + Duration::from_secs_f64(num(0).max(1.0));
            let t = Rc::new(Timer::default());
            let t2 = t.clone();
            let (app2, steps2) = (app.clone(), steps.clone());
            t.start(TimerMode::Repeated, Duration::from_millis(500), move || {
                let ok = {
                    let st = app2.st.borrow();
                    st.playing && !st.ad && st.t > 1.0
                };
                if ok || Instant::now() > deadline {
                    log("waitplay", json!({ "ok": ok }));
                    t2.stop();
                    let (a, s) = (app2.clone(), steps2.clone());
                    Timer::single_shot(Duration::from_millis(10), move || run_script(a, s, i + 1));
                }
            });
            std::mem::forget(t);
            return;
        }
        "waitskip" => {
            // Waits until YouTube offers "skip" on an ad (only to screenshot the button; never clicks it).
            let deadline = Instant::now() + Duration::from_secs_f64(num(0).max(1.0));
            let t = Rc::new(Timer::default());
            let t2 = t.clone();
            let (app2, steps2) = (app.clone(), steps.clone());
            t.start(TimerMode::Repeated, Duration::from_millis(300), move || {
                let ok = app2.ui.get_can_skip();
                if ok || Instant::now() > deadline {
                    log("waitskip", json!({ "ok": ok }));
                    t2.stop();
                    let (a, s) = (app2.clone(), steps2.clone());
                    Timer::single_shot(Duration::from_millis(10), move || run_script(a, s, i + 1));
                }
            });
            std::mem::forget(t);
            return;
        }
        "scroll" => {
            let (app2, steps2) = (app.clone(), steps.clone());
            return scroll_test(&app, num(0).max(1.0), Box::new(move || run_script(app2, steps2, i + 1)));
        }
        "quit" => return quit(),
        _ => log("script-unknown", json!({ "step": step })),
    }
    next(0.0)
}

/// Scroll benchmark: moves the current page's viewport every 16 ms and records tick gaps. Rendering
/// runs on the same thread, so the gaps approximate frame times.
fn scroll_test(app: &Rc<App>, secs: f64, done: Box<dyn FnOnce()>) {
    let t = Rc::new(Timer::default());
    let t2 = t.clone();
    let app = app.clone();
    let start = Instant::now();
    let last = Cell::new(Instant::now());
    let gaps: RefCell<Vec<f64>> = RefCell::new(Vec::new());
    let dir = Cell::new(-1.0f32);
    let done = RefCell::new(Some(done));
    t.start(TimerMode::Repeated, Duration::from_millis(16), move || {
        let now = Instant::now();
        gaps.borrow_mut().push((now - last.get()).as_secs_f64() * 1000.0);
        last.set(now);
        let home = app.ui.get_page() == 0;
        let y = if home { app.ui.get_home_y() } else { app.ui.get_search_y() };
        let mut y = y + dir.get() * 12.0;
        if y < -2600.0 {
            dir.set(1.0);
        }
        if y > 0.0 {
            y = 0.0;
            dir.set(-1.0);
        }
        if home { app.ui.set_home_y(y) } else { app.ui.set_search_y(y) }
        if start.elapsed().as_secs_f64() >= secs {
            t2.stop();
            let mut g = gaps.borrow().clone();
            g.remove(0);
            g.sort_by(|a, b| a.partial_cmp(b).unwrap());
            let n = g.len().max(1);
            let mean = g.iter().sum::<f64>() / n as f64;
            let pct = |q: f64| g.get(((n as f64 - 1.0) * q) as usize).copied().unwrap_or(0.0);
            log("scroll", json!({ "frames": n, "mean_ms": mean, "p50": pct(0.5), "p95": pct(0.95), "p99": pct(0.99),
                "max": g.last(), "over33": g.iter().filter(|x| **x > 33.4).count(), "fps": 1000.0 / mean }));
            if let Some(d) = done.borrow_mut().take() {
                d();
            }
        }
    });
    std::mem::forget(t);
}
