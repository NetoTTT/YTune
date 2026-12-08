// Debug builds only: `--preview-icons=<dir>` renders the mini player (pinned and not) and the main
// window  to PNGs, without the player. Then exits.
use crate::{AppWindow, MiniPlayer};
use slint::{ComponentHandle, Timer};
use std::path::PathBuf;
use std::time::Duration;

fn save<C: ComponentHandle>(c: &C, path: PathBuf) {
    match c.window().take_snapshot() {
        Ok(buf) => {
            let img = image::RgbaImage::from_raw(buf.width(), buf.height(), buf.as_bytes().to_vec());
            if let Some(img) = img {
                let _ = img.save(&path);
                println!("saved {}", path.display());
            }
        }
        Err(e) => eprintln!("snapshot: {e}"),
    }
}

pub fn run(dir: PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let main = AppWindow::new().unwrap();
    main.window().set_size(slint::LogicalSize::new(1280.0, 760.0));
    main.show().unwrap();
    let mut minis = vec![];
    for pinned in [false, true] {
        let m = MiniPlayer::new().unwrap();
        m.set_has_track(true);
        m.set_playing(true);
        m.set_track_title("Crônicas Pristinas #1".into());
        m.set_artist("Rafão Music".into());
        m.set_progress(0.35);
        m.set_pinned(pinned);
        m.window().set_size(slint::LogicalSize::new(320.0, 112.0));
        m.show().unwrap();
        minis.push(m);
    }
    let t = Timer::default();
    let d = dir.clone();
    let (main2, minis2) = (main.as_weak(), minis.iter().map(|m| m.as_weak()).collect::<Vec<_>>());
    t.start(slint::TimerMode::SingleShot, Duration::from_millis(800), move || {
        if let Some(w) = main2.upgrade() {
            save(&w, d.join("main.png"));
        }
        for (i, m) in minis2.iter().enumerate() {
            if let Some(m) = m.upgrade() {
                save(&m, d.join(if i == 0 { "mini.png" } else { "mini-pinned.png" }));
            }
        }
        let _ = slint::quit_event_loop();
    });
    let _ = slint::run_event_loop();
}
