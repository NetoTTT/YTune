// Tests only: the real AppWindow on Slint's headless testing backend (no window, no player).
// Needs the Slint debug info build.rs turns on for debug builds (ElementHandle lookups).
use crate::{AppWindow, Item, SaveRow};
use i_slint_backend_testing::ElementHandle;
use slint::platform::WindowEvent;
use slint::{ComponentHandle, LogicalPosition, LogicalSize, ModelRc, VecModel};

/// Window position of the (visible) element with this accessible label; None when it is scrolled out.
fn pos(app: &AppWindow, label: &str) -> Option<LogicalPosition> {
    ElementHandle::find_by_accessible_label(app, label).next().map(|h| h.absolute_position())
}

// The "A seguir" panel (QueueList) must scroll with the mouse wheel: its content is a Rectangle, so
// the scrollable height has to be given explicitly (it was stuck at the view's height).
#[test]
fn queue_panel_scrolls_with_the_wheel() {
    i_slint_backend_testing::init_no_event_loop();
    // animations (the panel sliding up, a wheel flick) go straight to their target
    i_slint_backend_testing::set_motion_preference(i_slint_backend_testing::MotionPreference::Reduced);
    let app = AppWindow::new().unwrap();
    app.window().set_size(LogicalSize::new(1280., 800.));
    let items: Vec<Item> = (0..40)
        .map(|i| Item { title: format!("Song {i}").into(), subtitle: "Artist".into(), duration: "3:00".into(), ..Default::default() })
        .collect();
    app.set_queue(ModelRc::new(VecModel::from(items)));
    app.set_expanded(true);
    app.show().unwrap();
    let before = pos(&app, "Song 6").expect("row 6 visible before scrolling");
    assert!(pos(&app, "Song 39").is_none(), "the last row should start out of view");
    let at = LogicalPosition::new(before.x + 5., before.y + 5.);
    app.window().dispatch_event(WindowEvent::PointerMoved { position: at });
    app.window().dispatch_event(WindowEvent::PointerScrolled { position: at, delta_x: 0., delta_y: -150. });
    slint::platform::update_timers_and_animations();
    let after = pos(&app, "Song 6").expect("row 6 still visible after a short scroll");
    assert!(after.y < before.y - 100., "the queue did not scroll: row 6 at y {} before, {} after", before.y, after.y);
    // and all the way down: the last row comes into view
    for _ in 0..20 {
        app.window().dispatch_event(WindowEvent::PointerScrolled { position: at, delta_x: 0., delta_y: -300. });
        slint::platform::update_timers_and_animations();
    }
    assert!(pos(&app, "Song 39").is_some(), "the last row never came into view");
}

// "IA" (made with AI): on the rows YouTube labels so, and next to the playing title.
#[test]
fn ai_badge_on_rows_and_now_playing() {
    i_slint_backend_testing::init_no_event_loop();
    i_slint_backend_testing::set_motion_preference(i_slint_backend_testing::MotionPreference::Reduced);
    let app = AppWindow::new().unwrap();
    app.window().set_size(LogicalSize::new(1280., 800.));
    let row = |i: usize, ai: bool| Item { title: format!("Song {i}").into(), subtitle: "Artist".into(), duration: "3:00".into(), kind: "song".into(), ai, ..Default::default() };
    // the label is translated (CI machines run in English)
    let count = |app: &AppWindow| ["Feita com IA", "Made with AI"].iter().map(|l| ElementHandle::find_by_accessible_label(app, l).count()).sum::<usize>();
    app.set_queue(ModelRc::new(VecModel::from(vec![row(0, false), row(1, false)])));
    app.set_expanded(true);
    app.set_has_track(true);
    app.set_now_title("Song 0".into());
    app.show().unwrap();
    slint::platform::update_timers_and_animations();
    assert_eq!(count(&app), 0, "no badge without the label");
    app.set_queue(ModelRc::new(VecModel::from(vec![row(0, false), row(1, true)])));
    slint::platform::update_timers_and_animations();
    assert_eq!(count(&app), 1, "the AI row");
    app.set_now_ai(true);
    slint::platform::update_timers_and_animations();
    assert_eq!(count(&app), 1, "the playing title only with the alpha scan on");
    app.set_ai_scan(true);
    slint::platform::update_timers_and_animations();
    assert!(count(&app) >= 2, "and the playing title");
}

// "Salvar": the songs (left column) and the playlists (right column) side by side, both scrolling.
#[test]
fn save_modal_shows_songs_and_playlists_side_by_side() {
    i_slint_backend_testing::init_no_event_loop();
    i_slint_backend_testing::set_motion_preference(i_slint_backend_testing::MotionPreference::Reduced);
    let app = AppWindow::new().unwrap();
    app.window().set_size(LogicalSize::new(1280., 800.));
    let row = |t: String, s: &str| SaveRow { title: t.into(), sub: s.into(), ..Default::default() };
    let songs: Vec<SaveRow> = (0..30).map(|i| row(format!("Saved song {i}"), "Band")).collect();
    let lists: Vec<SaveRow> = (0..3).map(|i| row(format!("List {i}"), "4 itens")).collect();
    app.set_save_songs(ModelRc::new(VecModel::from(songs)));
    app.set_save_playlists(ModelRc::new(VecModel::from(lists)));
    app.set_save_count(30);
    app.set_save_signed_in(true);
    app.set_save_open(true);
    app.show().unwrap();
    slint::platform::update_timers_and_animations();
    let song = pos(&app, "Saved song 0").expect("first song row");
    let list = pos(&app, "List 0").expect("first playlist row");
    assert!(list.x > song.x + 200., "playlists should sit right of the songs: song x {}, list x {}", song.x, list.x);
    assert!(pos(&app, "Saved song 29").is_none(), "the song list scrolls (last row out of view)");
    // signed out: the sign-in prompt instead of the playlists, the songs still listed
    app.set_save_signed_in(false);
    slint::platform::update_timers_and_animations();
    assert!(pos(&app, "List 0").is_none());
    assert!(pos(&app, "Saved song 0").is_some());
}

// Biblioteca > Locais: with no folder the card; once the service's list arrives, the scope chips
// (signed out too).
#[test]
fn local_tab_shows_the_folders_it_gets() {
    i_slint_backend_testing::init_no_event_loop();
    i_slint_backend_testing::set_motion_preference(i_slint_backend_testing::MotionPreference::Reduced);
    let app = AppWindow::new().unwrap();
    app.window().set_size(LogicalSize::new(1280., 800.));
    app.set_page(3);
    app.set_lib_tab(5);
    app.show().unwrap();
    slint::platform::update_timers_and_animations();
    let any = |app: &AppWindow, l: &[&str]| l.iter().any(|l| pos(app, l).is_some());
    assert!(any(&app, &["Suas músicas do computador", "Your music from this computer"]), "the empty card");
    assert!(!any(&app, &["Todas as pastas", "All folders"]));
    app.set_local_folders(ModelRc::new(VecModel::from(vec![slint::SharedString::from("Música"), "Rock".into()])));
    app.set_local_empty(false);
    slint::platform::update_timers_and_animations();
    assert!(any(&app, &["Todas as pastas", "All folders"]) && pos(&app, "Música").is_some() && pos(&app, "Rock").is_some(), "the chips");
    assert!(!any(&app, &["Suas músicas do computador", "Your music from this computer"]));
}
