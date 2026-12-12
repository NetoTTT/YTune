// Tests only: the real AppWindow on Slint's headless testing backend (no window, no player).
// Needs the Slint debug info build.rs turns on for debug builds (ElementHandle lookups).
use crate::{AppWindow, Item};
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
