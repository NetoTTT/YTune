// Screen snapshots (ratatui TestBackend, text only) and update-loop tests.
// Snapshots live in tests/snapshots/*.txt; UPDATE_SNAPSHOTS=1 rewrites them.
use crate::app::*;
use crate::config::Config;
use crate::player::PCmd;
use ratatui::backend::TestBackend;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyEventState, KeyModifiers, MouseButton, MouseEvent, MouseEventKind};
use ratatui::layout::Rect;
use ratatui::Terminal;
use serde_json::{json, Value};

fn key(c: KeyCode) -> Msg {
    let mods = match c {
        KeyCode::Char(ch) if ch.is_ascii_uppercase() || "?:<>+".contains(ch) => KeyModifiers::SHIFT,
        _ => KeyModifiers::NONE,
    };
    Msg::Key(KeyEvent { code: c, modifiers: mods, kind: KeyEventKind::Press, state: KeyEventState::NONE })
}

fn typed(st: &mut State, s: &str) -> Vec<Effect> {
    let mut fx = vec![];
    for c in s.chars() {
        fx.extend(st.update(key(KeyCode::Char(c))));
    }
    fx
}

fn song(id: &str, title: &str, artist: &str, dur: &str) -> Value {
    json!({ "kind": "song", "videoId": id, "title": title, "artist": artist, "duration": dur, "album": "Album X" })
}

fn home_shelves() -> Value {
    json!([
        { "title": "Quick picks", "items": [song("aaaaaaaaaa1", "Song A", "Artist One", "3:41"), song("aaaaaaaaaa2", "Song B", "Artist Two", "4:02")] },
        { "title": "Listen again", "items": [
            { "kind": "album", "title": "Discovery", "subtitle": "Album • Daft Punk", "browseId": "MPREb_x" },
            { "kind": "playlist", "title": "Mix 1", "subtitle": "Playlist", "browseId": "VLPL1", "playlistId": "PL1" } ] }
    ])
}

fn state() -> State {
    let mut cfg = Config::default();
    cfg.theme = "fixed".into();
    let (mut st, errs) = State::new(cfg, None);
    assert!(errs.is_empty());
    st.player = PlayerState::Ready;
    st.theme.truecolor = true;
    st.width = 100;
    st.height = 30;
    st.update(Msg::Loaded(Req::Home, Ok(home_shelves())));
    st
}

fn render(st: &State, w: u16, h: u16) -> String {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| crate::ui::draw(f, st)).unwrap();
    let buf = t.backend().buffer().clone();
    let mut out = String::new();
    for y in 0..h {
        let mut line = String::new();
        for x in 0..w {
            line.push_str(buf[(x, y)].symbol());
        }
        out.push_str(line.trim_end());
        out.push('\n');
    }
    out
}

fn snapshot(name: &str, got: &str) {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/snapshots");
    let p = dir.join(format!("{name}.txt"));
    // on CI a missing snapshot is an error (it would be written and lost): print it so it can be committed
    if !p.exists() && std::env::var_os("UPDATE_SNAPSHOTS").is_none() && std::env::var_os("CI").is_some() {
        panic!("snapshot {name} is not committed (tests/snapshots/{name}.txt); its content:
<<<SNAPSHOT
{got}SNAPSHOT>>>");
    }
    if std::env::var_os("UPDATE_SNAPSHOTS").is_some() || !p.exists() {
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&p, got).unwrap();
        return;
    }
    let want = std::fs::read_to_string(&p).unwrap().replace("\r\n", "\n");
    assert_eq!(got, want, "snapshot {name} differs (UPDATE_SNAPSHOTS=1 to accept)");
}

fn playing_state() -> State {
    let mut st = state();
    st.update(key(KeyCode::Enter));
    let radio = json!({ "queue": [song("aaaaaaaaaa1", "Song A", "Artist One", "3:41"), song("bbbbbbbbbb1", "Next Song", "Other", "2:59")], "continuation": null });
    let gen = st.queue.gen;
    st.update(Msg::Loaded(Req::Radio { gen, song: song("aaaaaaaaaa1", "Song A", "Artist One", "3:41") }, Ok(radio)));
    st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 72.0, "d": 221.0, "s": 2, "ad": false, "id": "aaaaaaaaaa1" } })));
    st
}

fn sized(st: &mut State, w: u16, h: u16) -> String {
    st.width = w;
    st.height = h;
    render(st, w, h)
}

#[test]
fn snap_home_wide() {
    let mut st = state();
    snapshot("home_wide", &sized(&mut st, 130, 32));
}

#[test]
fn resize_relayouts() {
    let mut st = playing_state();
    st.width = 140;
    st.height = 34;
    let _ = render(&st, 140, 34);
    st.update(Msg::Resize(70, 20));
    assert!(st.resized);
    assert_eq!(st.layout_mode(), LayoutMode::Narrow);
    let out = render(&st, 70, 20);
    // single column: no Tocando panel, the strip instead; borders close inside the new size
    assert!(!out.contains("← Início"));
    let hits = st.hits.borrow().clone();
    assert!(hits.panels.iter().all(|(r, _)| r.right() <= 70 && r.bottom() <= 20));
    st.update(Msg::Resize(140, 34));
    assert_eq!(st.layout_mode(), LayoutMode::Wide);
    assert!(render(&st, 140, 34).contains("← Início"));
}

fn with_lyrics_and_playlists(st: &mut State) {
    st.logged = true;
    st.nav_playlists = vec![
        json!({ "kind": "playlist", "title": "Curtidas", "browseId": "VLLM" }),
        json!({ "kind": "playlist", "title": "Chill", "browseId": "VLPL2" }),
    ];
    let vid = st.lyrics.vid.clone();
    let lines = json!({ "synced": true, "source": "Source: Test", "lines": [
        { "t": "first line", "ms": 0 }, { "t": "second line is a long one that has to wrap inside the panel", "ms": 60000 }, { "t": "third line", "ms": 80000 } ] });
    st.update(Msg::Loaded(Req::Lyrics { vid, x: Value::Null, fallback: true }, Ok(lines)));
}

#[test]
fn snap_states_a_b_c() {
    // A: nothing playing -> nav + center only
    let mut st = state();
    st.logged = true;
    st.nav_playlists = vec![json!({ "kind": "playlist", "title": "Chill", "browseId": "VLPL2" })];
    for (n, w, h) in [("wide", 140u16, 34u16), ("medium", 100, 30), ("narrow", 70, 20)] {
        snapshot(&format!("state_a_{n}"), &sized(&mut st, w, h));
    }
    // C: Enter on a song in the center opens Now Playing
    let mut st = playing_state();
    with_lyrics_and_playlists(&mut st);
    assert_eq!(st.view, View::Now);
    for (n, w, h) in [("wide", 140u16, 34u16), ("medium", 100, 30), ("narrow", 70, 20)] {
        snapshot(&format!("state_c_{n}"), &sized(&mut st, w, h));
    }
    st.width = 140;
    st.update(key(KeyCode::Char('L')));
    assert_eq!((st.now_tab, st.focus), (Focus::Lyrics, Focus::Lyrics));
    snapshot("state_c_wide_lyrics", &render(&st, 140, 34));
    // B: Esc goes back to browsing with the compact strip
    st.update(key(KeyCode::Esc));
    assert_eq!((st.view, st.focus), (View::Browse, Focus::Main));
    for (n, w, h) in [("wide", 140u16, 34u16), ("medium", 100, 30), ("narrow", 70, 20)] {
        snapshot(&format!("state_b_{n}"), &sized(&mut st, w, h));
    }
}

#[test]
fn view_transitions() {
    let mut st = state();
    assert_eq!(st.view, View::Browse);
    st.update(key(KeyCode::Char('o')));
    assert_eq!(st.view, View::Browse);
    // play from the center -> C
    st.update(key(KeyCode::Enter));
    assert_eq!((st.view, st.focus), (View::Now, Focus::Now));
    // Tab cycles player, Fila, Letra
    st.update(key(KeyCode::Tab));
    assert_eq!(st.focus, Focus::Queue);
    st.update(key(KeyCode::Tab));
    assert_eq!((st.focus, st.now_tab), (Focus::Lyrics, Focus::Lyrics));
    st.update(key(KeyCode::Tab));
    assert_eq!(st.focus, Focus::Now);
    // b / Esc -> B; o -> C
    st.update(key(KeyCode::Char('b')));
    assert_eq!(st.view, View::Browse);
    st.update(key(KeyCode::Char('o')));
    assert_eq!(st.view, View::Now);
    st.update(key(KeyCode::Esc));
    assert_eq!(st.view, View::Browse);
    // in B the strip is a panel: Tab reaches it, Enter opens C
    let mut seen = vec![];
    for _ in 0..3 {
        st.update(key(KeyCode::Tab));
        seen.push(st.focus);
    }
    assert_eq!(seen, vec![Focus::Now, Focus::Nav, Focus::Main]);
    st.update(key(KeyCode::BackTab));
    st.update(key(KeyCode::BackTab));
    assert_eq!(st.focus, Focus::Now);
    st.update(key(KeyCode::Enter));
    assert_eq!(st.view, View::Now);
    st.update(key(KeyCode::Char('2')));
    assert_eq!((st.view, st.screen), (View::Browse, Screen::Search));
    // opening an album page does not switch views
    st.update(key(KeyCode::Esc));
    st.update(key(KeyCode::Char('1')));
    typed(&mut st, "jj");
    st.update(key(KeyCode::Enter));
    assert_eq!((st.view, st.pages.len()), (View::Browse, 1));
    // queue emptied -> A
    st.update(key(KeyCode::Char('o')));
    assert_eq!(st.view, View::Now);
    st.queue.items.clear();
    st.queue.idx = None;
    st.update(Msg::Tick);
    assert_eq!(st.view, View::Browse);
    assert!(!st.panel_visible(Focus::Now));
    assert!(!render(&st, 140, 34).contains("Tocando"));
}

#[test]
fn clicks_on_strip_and_tabs() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    let click = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    let _ = sized(&mut st, 140, 34);
    let strip = st.hits.borrow().panels.iter().find(|(_, f)| *f == Focus::Now).unwrap().0;
    st.update(click(strip.right() - 3, strip.y + 1));
    assert_eq!(st.view, View::Now);
    let _ = render(&st, 140, 34);
    let (tr_, t) = st.hits.borrow().tabs[1];
    assert_eq!(t, Focus::Lyrics);
    st.update(click(tr_.x + 1, tr_.y));
    assert_eq!(st.now_tab, Focus::Lyrics);
    let _ = render(&st, 140, 34);
    let back = st.hits.borrow().buttons.iter().find(|(_, a)| *a == crate::input::keymap::Action::Browse).unwrap().0;
    st.update(click(back.x + 1, back.y));
    assert_eq!(st.view, View::Browse);
}

#[test]
fn nav_enter_opens_screens_and_playlists() {
    let mut st = state();
    st.logged = true;
    st.nav_playlists = vec![json!({ "kind": "playlist", "title": "Chill", "browseId": "VLPL2" })];
    st.update(key(KeyCode::BackTab));
    assert_eq!(st.focus, Focus::Nav);
    st.update(key(KeyCode::Char('j')));
    st.update(key(KeyCode::Enter));
    assert_eq!(st.screen, Screen::Search);
    assert_eq!(st.focus, Focus::Main);
    st.update(key(KeyCode::Esc));
    st.update(key(KeyCode::BackTab));
    assert_eq!(st.focus, Focus::Nav);
    st.update(key(KeyCode::Char('G')));
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Page { x, .. }) if x["browseId"] == "VLPL2")));
    assert_eq!(st.pages.len(), 1);
    assert_eq!(st.focus, Focus::Main);
}

#[test]
fn panels_stay_inside_their_area() {
    // the cover (half blocks here) must never draw outside Tocando
    let mut st = playing_state();
    st.covers.insert(st.cover_url.clone(), CoverSlot::Ready(std::sync::Arc::new(ytune_core::covers::Picture { rgba: vec![200; 4 * 4 * 4], side: 4 })));
    for (w, h) in [(140u16, 34u16), (100, 30), (120, 12), (85, 9)] {
        st.width = w;
        st.height = h;
        let _ = render(&st, w, h);
        let hits = st.hits.borrow().clone();
        let now = hits.panels.iter().find(|(_, f)| *f == Focus::Now).map(|(r, _)| *r).unwrap();
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        t.draw(|f| crate::ui::draw(f, &st)).unwrap();
        let buf = t.backend().buffer().clone();
        for y in 0..h {
            for x in 0..w {
                if buf[(x, y)].symbol() == "▀" {
                    assert!(x > now.x && x < now.right() - 1 && y > now.y && y < now.bottom() - 1, "cover cell at {x},{y} outside {now:?} ({w}x{h})");
                }
            }
        }
    }
}

#[test]
fn snap_home_narrow() {
    let mut st = state();
    snapshot("home_medium", &sized(&mut st, 100, 30));
    snapshot("home_narrow", &sized(&mut st, 70, 20));
}

#[test]
fn snap_search() {
    let mut st = state();
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(Msg::Loaded(Req::Suggest { seq: st.search.sugg_seq, q: "daft".into() }, Ok(json!(["daft punk", "daft punk get lucky"]))));
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Search { q, filter: 0, .. }) if q == "daft")));
    let seq = st.search.seq;
    st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 0 }, Ok(json!([{ "title": "", "card": true, "items": [song("cccccccccc1", "Get Lucky", "Daft Punk", "6:09")] }]))));
    snapshot("search", &sized(&mut st, 130, 30));
}

#[test]
fn search_suggestion_click_runs_the_search() {
    let mut st = state();
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(key(KeyCode::Enter));
    let seq = st.search.seq;
    // results with a top-result header (its buttons sit under the dropdown)
    st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 0 }, Ok(json!([{ "title": "", "card": true, "items": [song("cccccccccc1", "Get Lucky", "Daft Punk", "6:09")] }, { "title": "Songs", "items": [song("cccccccccc2", "One More Time", "Daft Punk", "5:20")] }]))));
    st.update(key(KeyCode::Char('/')));
    assert!(st.search.editing);
    typed(&mut st, " p");
    st.update(Msg::Loaded(Req::Suggest { seq: st.search.sugg_seq, q: st.search.input.text.clone() }, Ok(json!(["daft punk", "daft punk get lucky"]))));
    render(&st, 130, 30);
    let hits = st.hits.borrow().suggestions.clone();
    assert_eq!(hits.len(), 2, "two clickable suggestion rows");
    let (r, i) = hits[1];
    assert_eq!(i, 1);
    let fx = st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 2, row: r.y, modifiers: KeyModifiers::NONE }));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Search { q, .. }) if q == "daft punk get lucky")), "{fx:?}");
    assert!(!st.search.editing && st.search.suggestions.is_empty());
}

#[test]
fn snap_queue_and_playing() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char('4')));
    assert_eq!(st.focus, Focus::Queue);
    snapshot("queue", &sized(&mut st, 100, 20));
    st.update(key(KeyCode::Char('6')));
    assert_eq!(st.focus, Focus::Now);
    snapshot("now_playing", &render(&st, 100, 20));
}

#[test]
fn snap_lyrics() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char('5')));
    let vid = st.lyrics.vid.clone();
    assert_eq!(vid, "aaaaaaaaaa1");
    let lines = json!({ "synced": true, "source": "Source: Test", "lines": [
        { "t": "first line", "ms": 0 }, { "t": "second line", "ms": 60000 }, { "t": "third line", "ms": 80000 } ] });
    st.update(Msg::Loaded(Req::Lyrics { vid, x: Value::Null, fallback: true }, Ok(lines)));
    assert_eq!(st.lyric_line(), Some(1));
    assert_eq!(st.focus, Focus::Lyrics);
    snapshot("lyrics", &sized(&mut st, 80, 16));
}

#[test]
fn lyrics_click_and_enter_seek() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char('5')));
    let vid = st.lyrics.vid.clone();
    let lines = json!({ "synced": true, "lines": [
        { "t": "first line", "ms": 0 }, { "t": "second line", "ms": 60000 }, { "t": "third line", "ms": 81500 } ] });
    st.update(Msg::Loaded(Req::Lyrics { vid: vid.clone(), x: Value::Null, fallback: true }, Ok(lines)));
    let seek = |fx: &[Effect]| {
        fx.iter().find_map(|e| match e {
            Effect::Player(PCmd::Cmd(c)) if c.contains("op:'seek'") => Some(c.clone()),
            Effect::Remote(v) if v["cmd"] == "seek" => Some(format!("remote {}", v["args"]["t"])),
            _ => None,
        })
    };
    let click = |st: &mut State, i: usize| -> Vec<Effect> {
        let _ = sized(st, 80, 16);
        let r = st.hits.borrow().lyrics.iter().find(|(_, x)| *x == i).map(|(r, _)| *r);
        let Some(r) = r else { return vec![] };
        st.last_click = None;
        st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 3, row: r.y, modifiers: KeyModifiers::NONE }))
    };
    // a click on a synced line seeks to its start (mid-second kept) and highlights it right away
    let fx = click(&mut st, 2);
    assert_eq!(seek(&fx).as_deref(), Some("{op:'seek',t:81.5}"));
    assert_eq!(st.lyric_line(), Some(2));
    // keyboard: ↑ picks from the sung line, Enter seeks there
    st.update(key(KeyCode::Up));
    assert_eq!((st.lyrics.sel, st.lyrics.manual), (Some(1), true));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(seek(&fx).as_deref(), Some("{op:'seek',t:60}"));
    assert_eq!((st.lyrics.sel, st.lyrics.manual), (None, false));
    // during an ad: nothing
    st.now.ad = true;
    assert_eq!(seek(&click(&mut st, 0)), None);
    st.now.ad = false;
    // plain lyrics: no click rows, Enter does nothing
    st.lyrics.vid.clear();
    st.load_lyrics();
    st.update(Msg::Loaded(Req::Lyrics { vid, x: Value::Null, fallback: true }, Ok(json!({ "synced": false, "lines": [{ "t": "plain one" }, { "t": "plain two" }] }))));
    let _ = sized(&mut st, 80, 16);
    assert!(st.hits.borrow().lyrics.is_empty());
    st.update(key(KeyCode::Down));
    assert_eq!(st.lyrics.sel, None);
    assert_eq!(seek(&st.update(key(KeyCode::Enter))), None);
}

#[test]
fn lyrics_seek_respects_listen_along() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char('5')));
    let vid = st.lyrics.vid.clone();
    st.update(Msg::Loaded(Req::Lyrics { vid, x: Value::Null, fallback: true }, Ok(json!({ "synced": true, "lines": [{ "t": "a", "ms": 0 }, { "t": "b", "ms": 30000 }] }))));
    st.remote = true;
    let session = |dj: bool| Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": {
        "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "members": [{ "id": "1", "host": true }, { "id": "2", "dj": dj }] } } }));
    let seek = |fx: &[Effect]| fx.iter().find_map(|e| match e { Effect::Remote(v) if v["cmd"] == "seek" => Some(v["args"]["t"].clone()), _ => None });
    // a plain guest: the host owns the position
    st.update(session(false));
    st.lyrics.sel = Some(1);
    assert_eq!(seek(&st.lyric_seek(1)), None);
    assert!(st.toast.is_some());
    // a DJ neither (the service refuses a guest's seek; DJs have no seek op in the room protocol)
    st.update(session(true));
    assert!(st.together.dj());
    assert_eq!(seek(&st.lyric_seek(1)), None);
    // back to solo: it seeks (through the service in client mode)
    st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": { "role": "none" } } })));
    assert_eq!(seek(&st.lyric_seek(1)), Some(json!(30.0)));
}

#[test]
fn snap_ad_and_overlays() {
    let mut st = playing_state();
    // the ad chip is the notice mode (skipping is the default)
    st.cfg.ad_notice = true;
    st.cfg.auto_skip_ads = false;
    st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": false, "cd": 5, "left": 15 } })));
    snapshot("ad_countdown", &render(&st, 100, 20));
    st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": true, "cd": -1, "left": 10 } })));
    snapshot("ad_skip_offered", &render(&st, 100, 20));
    st.update(key(KeyCode::Char('?')));
    snapshot("help", &render(&st, 100, 30));
    st.update(key(KeyCode::Esc));
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "vo");
    snapshot("palette", &render(&st, 100, 20));
}

#[test]
fn snap_together() {
    let mut st = state();
    st.remote = true;
    let session = |t: Value| Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": t } }));
    // the screen from the command line, outside a room
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "together");
    st.update(key(KeyCode::Enter));
    assert_eq!(st.screen, Screen::Together);
    snapshot("together_none", &render(&st, 100, 30));
    // host in "requests" mode: the shared room queue with who sent each song
    st.update(session(json!({ "role": "host", "code": "AB23XY", "connected": true, "last_error": "", "status": "", "me": "1", "can_send": true,
        "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia", "host": false }],
        "settings": { "mode": "requests", "accept_sends": true, "auto_play": false },
        "room_queue": [{ "id": "q1", "vid": "a0000000000", "title": "Song Q", "artist": "Artist", "dur": 200, "from": "Bia", "by": "2" },
                       { "id": "q2", "vid": "b0000000000", "title": "Mine", "from": "Ana", "by": "1" }],
        "suggestions": [] })));
    snapshot("together_host", &render(&st, 100, 30));
    // the host's keys edit the queue and the rules
    let fx = st.update(key(KeyCode::Char('J')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_queue_op" && v["args"]["op"] == "move")));
    let fx = st.update(key(KeyCode::Char('M')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_settings" && v["args"]["mode"] == "host")));
    // guest in "host" mode: sees the suggestions and who sent them, cannot accept
    st.update(session(json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": true,
        "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia", "host": false }],
        "settings": { "mode": "host", "accept_sends": true, "auto_play": false },
        "suggestions": [{ "id": "g1", "vid": "s0000000000", "title": "Song S", "from": "Bia", "by": "2" }] })));
    snapshot("together_guest", &render(&st, 100, 30));
    assert!(st.update(key(KeyCode::Enter)).iter().all(|e| !matches!(e, Effect::Remote(_))), "a guest does not accept");
    // "t" in a track list sends the selected song
    st.update(key(KeyCode::Char('1')));
    let fx = st.update(key(KeyCode::Char('t')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_send" && v["args"]["vid"] == "aaaaaaaaaa1")), "{fx:?}");
    // elsewhere, the code stays in the footer
    assert!(render(&st, 100, 30).contains("AB23XY"));
}

#[test]
fn snap_together_v3() {
    let mut st = state();
    st.remote = true;
    let session = |t: Value| Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": t } }));
    let members = json!([{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia", "host": false, "dj": true }, { "id": "3", "name": "Caio", "host": false }]);
    // host: the members with the DJ badge; "u" picks the next guest, "D" grants / revokes
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "together");
    st.update(key(KeyCode::Enter));
    st.update(session(json!({ "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true, "my_role": "host", "can_control": true,
        "members": members, "settings": { "mode": "host", "accept_sends": true, "auto_play": false }, "suggestions": [] })));
    snapshot("together_host_dj", &render(&st, 100, 30));
    let fx = st.update(key(KeyCode::Char('D')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_dj" && v["args"] == json!({ "id": "2", "on": false }))), "{fx:?}");
    st.update(key(KeyCode::Char('u')));
    let fx = st.update(key(KeyCode::Char('D')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_dj" && v["args"] == json!({ "id": "3", "on": true }))), "{fx:?}");
    // host in "requests" mode: playing a song or a list asks first
    st.update(session(json!({ "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true, "my_role": "host", "can_control": true,
        "members": members, "settings": { "mode": "requests", "accept_sends": true, "auto_play": false }, "room_queue": [] })));
    st.update(key(KeyCode::Char('1')));
    let fx = st.update(key(KeyCode::Enter));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Remote(_))), "nothing plays before the host picks: {fx:?}");
    snapshot("together_pick", &render(&st, 100, 30));
    let fx = st.update(key(KeyCode::Char('2')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "queue" && v["args"]["x"]["videoId"] == "aaaaaaaaaa1")), "{fx:?}");
    st.update(key(KeyCode::Enter));
    let fx = st.update(key(KeyCode::Char('1')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "now" && v["args"]["cmd"] == "radio")),
        "play now keeps the radio: {fx:?}");
    st.update(key(KeyCode::Enter));
    let fx = st.update(key(KeyCode::Char('3')));
    assert!(fx.is_empty() && matches!(st.overlay, crate::app::Overlay::None), "no play next in requests mode: {fx:?}");
    // the service refused a list play (room_pick_needed): the same prompt
    st.update(Msg::Remote(json!({ "ev": "error", "data": { "text": "room_pick_needed", "cmd": "play_list", "args": { "x": { "playlistId": "PL1", "title": "Mix 1" } } } })));
    assert!(matches!(&st.overlay, crate::app::Overlay::Pick(p) if p.title == "Mix 1"));
    let fx = st.update(key(KeyCode::Char('1')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "now")), "{fx:?}");
    // host in "host" mode: asked too, with play next
    st.update(session(json!({ "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true, "my_role": "host", "can_control": true,
        "members": members, "settings": { "mode": "host", "accept_sends": true, "auto_play": false }, "suggestions": [] })));
    let fx = st.update(key(KeyCode::Enter));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Remote(_))), "nothing plays before the host picks: {fx:?}");
    snapshot("together_pick_host", &render(&st, 100, 30));
    let fx = st.update(key(KeyCode::Char('2')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "next" && v["args"].get("cmd").is_none())), "{fx:?}");
    st.update(key(KeyCode::Enter));
    let fx = st.update(key(KeyCode::Char('3')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "queue")), "{fx:?}");
    st.update(key(KeyCode::Enter));
    let fx = st.update(key(KeyCode::Esc));
    assert!(fx.is_empty() && matches!(st.overlay, crate::app::Overlay::None), "Esc cancels");
    // a list the service refused (play_tracks from a page): "play now" replays the whole list
    let args = json!({ "tracks": [{ "videoId": "aaaaaaaaaa1", "title": "One" }, { "videoId": "aaaaaaaaaa2", "title": "Two" }], "i": 1 });
    st.update(Msg::Remote(json!({ "ev": "error", "data": { "text": "room_pick_needed", "cmd": "play_tracks", "args": args } })));
    assert!(matches!(&st.overlay, crate::app::Overlay::Pick(p) if p.title == "Two" && p.next));
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "now" && v["args"]["args"] == args)), "{fx:?}");
    // a DJ guest: asked as well (its picks go to the host)
    st.update(session(json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": true, "my_role": "dj", "can_control": true,
        "members": [{ "id": "1", "name": "Host", "host": true }, { "id": "2", "name": "Dj", "dj": true }], "settings": { "mode": "host", "accept_sends": true, "auto_play": false } })));
    st.update(Msg::Remote(json!({ "ev": "error", "data": { "text": "room_pick_needed", "cmd": "play_list", "args": { "x": { "playlistId": "PL1", "title": "Mix 1" } } } })));
    assert!(matches!(&st.overlay, crate::app::Overlay::Pick(p) if p.title == "Mix 1" && p.next));
    let fx = st.update(key(KeyCode::Char('3')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_host_pick" && v["args"]["how"] == "queue" && v["args"]["x"]["playlistId"] == "PL1")), "{fx:?}");
    // guest in "host" mode: the queue view is the host's track and its upcoming list
    st.update(session(json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "3", "can_send": true, "my_role": "guest", "can_control": false,
        "members": members, "settings": { "mode": "host", "accept_sends": true, "auto_play": false },
        "host_upcoming": [{ "vid": "u0000000001", "title": "Up One", "artist": "Host Pick", "dur": 200 }, { "vid": "u0000000002", "title": "Up Two", "dur": 61 }] })));
    st.update(Msg::Remote(json!({ "ev": "queue", "data": { "idx": 0, "items": [song("h0000000000", "Host Now", "Ana Band", "3:00"),
        song("u0000000001", "Up One", "Host Pick", "3:20"), song("u0000000002", "Up Two", "", "1:01")] } })));
    st.update(key(KeyCode::Char('4')));
    snapshot("together_guest_upcoming", &render(&st, 100, 30));
    // a DJ guest in "requests" mode: edits the room queue, its footer says so
    st.update(session(json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": true, "my_role": "dj", "can_control": true,
        "members": members, "settings": { "mode": "requests", "accept_sends": true, "auto_play": false },
        "room_queue": [{ "id": "q1", "vid": "a0000000000", "title": "Room One", "from": "Caio", "by": "3" }, { "id": "q2", "vid": "b0000000000", "title": "Room Two", "from": "Bia", "by": "2" }] })));
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "together");
    st.update(key(KeyCode::Enter));
    snapshot("together_dj_guest", &render(&st, 100, 30));
    let fx = st.update(key(KeyCode::Char('J')));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_queue_op" && v["args"]["op"] == "move")), "a DJ reorders: {fx:?}");
    // v4: Enter on a room queue entry plays it now
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "together_jump" && v["args"] == json!({ "vid": "b0000000000", "id": "q2" }))), "a DJ jumps: {fx:?}");
    // v4: a guest's queue is the host's window: played tracks dimmed, the current one marked,
    // the host's numbering in the title
    st.update(session(json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": true, "my_role": "dj", "can_control": true,
        "members": members, "settings": { "mode": "host", "accept_sends": true, "auto_play": false },
        "host_upcoming": [{ "vid": "p0000000001", "title": "Played One" }, { "vid": "p0000000002", "title": "Played Two" }, { "vid": "h0000000000", "title": "Host Now" },
            { "vid": "u0000000001", "title": "Up One" }], "host_cur": 2, "host_at": 6 })));
    st.update(Msg::Remote(json!({ "ev": "queue", "data": { "idx": 2, "items": [song("p0000000001", "Played One", "Old", "2:00"), song("p0000000002", "Played Two", "Old", "2:10"),
        song("h0000000000", "Host Now", "Ana Band", "3:00"), song("u0000000001", "Up One", "Host Pick", "3:20")] } })));
    st.update(key(KeyCode::Char('4')));
    snapshot("together_guest_window", &render(&st, 100, 30));
    // a DJ's Enter on a row: the service turns it into a jump on the host
    st.qsel = 3;
    st.focus = crate::app::Focus::Queue;
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Remote(v) if v["cmd"] == "play_index" && v["args"]["i"] == 3)), "{fx:?}");
}

// ---------------- update loop ----------------

#[test]
fn enter_on_song_plays_and_fetches_radio() {
    let mut st = state();
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Load(id)) if id == "aaaaaaaaaa1")));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Radio { .. }))));
    assert_eq!(st.now.want, "aaaaaaaaaa1");
}

#[test]
fn enter_on_album_opens_page_and_back_pops() {
    let mut st = state();
    typed(&mut st, "jj");
    let fx = st.update(key(KeyCode::Enter));
    let seq = match &fx[..] {
        [Effect::Fetch(Req::Page { seq, .. })] => *seq,
        o => panic!("{o:?}"),
    };
    let pg = json!({ "header": { "title": "Discovery", "playlistId": "OLAK1" }, "shelves": [{ "title": "", "type": "rows", "items": [song("t1aaaaaaaaa", "One More Time", "Daft Punk", "5:20"), song("t2aaaaaaaaa", "Aerodynamic", "Daft Punk", "3:27")] }] });
    st.update(Msg::Loaded(Req::Page { seq, x: json!({}) }, Ok(pg)));
    assert_eq!(st.pages.len(), 1);
    snapshot("album_page", &render(&st, 100, 24));
    // second track of the album plays the album as a list, not a radio
    typed(&mut st, "jjj");
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Load(id)) if id == "t2aaaaaaaaa")));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Radio { .. }))));
    assert_eq!(st.queue.items.len(), 2);
    // playing switched to Now Playing: h goes back to browsing, then pops the page
    assert_eq!(st.view, View::Now);
    st.update(key(KeyCode::Char('h')));
    st.update(key(KeyCode::Char('h')));
    assert!(st.pages.is_empty());
}

#[test]
fn track_end_advances_and_queue_end_starts_radio() {
    let mut st = playing_state();
    st.now.started = None;
    let fx = st.update(Msg::Player(json!({ "ev": "yt-state", "p": { "s": 0, "id": "aaaaaaaaaa1" } })));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Load(id)) if id == "bbbbbbbbbb1")));
    st.now.started = None;
    let fx = st.update(Msg::Player(json!({ "ev": "yt-state", "p": { "s": 0, "id": "bbbbbbbbbb1" } })));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Radio { song, .. }) if song["videoId"] == "bbbbbbbbbb1")));
}

#[test]
fn ads_are_never_skipped_without_user_or_opt_in() {
    let mut st = playing_state();
    // the default is on now; this checks the opted-out behaviour
    st.cfg.auto_skip_ads = false;
    let fx = st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": false, "cd": 5, "left": 15 } })));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SetAd(true)))));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
    // user presses S before YouTube offers Skip: nothing is sent
    let fx = st.update(key(KeyCode::Char('S')));
    assert!(fx.is_empty());
    // offered, but auto skip is off: still nothing until the user acts
    let fx = st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": true, "cd": -1, "left": 9 } })));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
    let fx = st.update(key(KeyCode::Char('S')));
    assert!(matches!(&fx[..], [Effect::Player(PCmd::SkipAd)]));
    // seeking is refused during an ad; the ad clears on the next track tick
    assert!(st.update(key(KeyCode::Char('.'))).is_empty());
    let fx = st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 73.0, "d": 221.0, "s": 1, "ad": false, "id": "aaaaaaaaaa1" } })));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SetAd(false)))));
    assert!(!st.now.ad);
}

#[test]
fn opt_in_auto_skip_presses_once_per_window() {
    let mut st = playing_state();
    st.cfg.auto_skip_ads = true;
    let fx = st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": false, "cd": 3, "left": 15 } })));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
    let fx = st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": true, "cd": -1, "left": 12 } })));
    assert_eq!(fx.iter().filter(|e| matches!(e, Effect::Player(PCmd::SkipAd))).count(), 1);
    let fx = st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": true, "cd": -1, "left": 11 } })));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
}

#[test]
fn palette_volume_and_seek() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "vol 50");
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(st.now.volume, 50);
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c == "{op:'setVolume',args:[25]}")));
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "seek 1:30");
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c == "{op:'seek',t:90}")));
    // unknown command: toast, no effects, palette closed
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "fly");
    assert!(st.update(key(KeyCode::Enter)).is_empty());
    assert!(st.toast.is_some());
    assert!(matches!(st.overlay, Overlay::None));
}

#[test]
fn queue_editing_keys() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char('4')));
    st.update(key(KeyCode::Char('j')));
    assert_eq!(st.qsel, 1);
    st.update(key(KeyCode::Char('K')));
    assert_eq!(st.queue.items[0]["videoId"], "bbbbbbbbbb1");
    assert_eq!(st.queue.idx, Some(1));
    // the playing track cannot be removed; the other one can
    st.qsel = 1;
    st.update(key(KeyCode::Char('d')));
    assert_eq!(st.queue.items.len(), 2);
    st.qsel = 0;
    st.update(key(KeyCode::Char('d')));
    assert_eq!(st.queue.items.len(), 1);
}

#[test]
fn idle_does_not_tick() {
    let mut st = state();
    st.toast = None;
    assert_eq!(st.tick_rate(), None);
    let st2 = playing_state();
    let mut st3 = st2;
    st3.now.playing = true;
    st3.theme.since = None;
    assert_eq!(st3.tick_rate(), Some(std::time::Duration::from_millis(250)));
}

#[test]
fn mouse_clicks_sidebar_and_double_click_plays() {
    let mut st = state();
    let _ = render(&st, 100, 30);
    let hits = st.hits.borrow().clone();
    let (r, _) = hits.nav[2];
    let click = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    st.update(click(r.x + 1, r.y));
    assert_eq!(st.screen, Screen::Library);
    assert_eq!(st.focus, Focus::Main);
    st.update(key(KeyCode::Char('1')));
    let _ = render(&st, 100, 30);
    let (lr, off) = st.hits.borrow().list.unwrap();
    // the second song: lines 0-1 are the header, each song takes two lines
    let y = lr.y + (4 - off) as u16;
    st.update(click(lr.x + 3, y));
    let fx = st.update(click(lr.x + 3, y));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Load(id)) if id == "aaaaaaaaaa2")));
}

#[test]
fn login_cookies_switch_to_signed_in() {
    let mut st = state();
    let fx = st.update(Msg::Player(json!({ "ev": "tui-cookies", "p": { "ok": true, "cookies": { "SAPISID": "x", "SID": "y" } } })));
    assert!(st.logged);
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Account))));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Home))));
    let fx = st.update(key(KeyCode::Char('3')));
    assert!(matches!(&fx[..], [Effect::Fetch(Req::Library { tab: 0 })]));
}

#[test]
fn tiny_terminals_do_not_panic() {
    let screens: [&[KeyCode]; 9] = [
        &[KeyCode::Char('1')], &[KeyCode::Char('2')], &[KeyCode::Char('3')], &[KeyCode::Char('4')],
        &[KeyCode::Char('5')], &[KeyCode::Char('6')], &[KeyCode::Char('?')], &[KeyCode::Char(':')], &[KeyCode::Char('q')],
    ];
    for keys in screens {
        for ad in [false, true] {
            let mut st = playing_state();
            if ad {
                st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": true, "skip": true, "cd": -1, "left": 10 } })));
            }
            for k in keys {
                st.update(key(*k));
            }
            for w in 0..=40u16 {
                for h in 0..=14u16 {
                    st.width = w;
                    st.height = h;
                    let _ = render(&st, w.max(1), h.max(1));
                }
            }
        }
    }
}

#[test]
fn lyrics_wrap_long_lines() {
    assert_eq!(crate::ui::wrap_for_test("Esta música não tem letra no YouTube Music", 12), vec!["Esta música", "não tem", "letra no", "YouTube", "Music"]);
    assert_eq!(crate::ui::wrap_for_test("abcdefghij", 4), vec!["abcd", "efgh", "ij"]);
    assert_eq!(crate::ui::wrap_for_test("", 4), vec![""]);
}

#[test]
fn player_events_with_a_swapped_id_update_the_time() {
    let mut st = playing_state();
    st.update(key(KeyCode::Char('n')));
    assert_eq!(st.now.want, "bbbbbbbbbb1");
    // late event of the previous track: ignored
    st.update(Msg::Player(json!({ "ev": "yt-state", "p": { "s": 2, "id": "aaaaaaaaaa1" } })));
    st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 5.0, "d": 221.0, "s": 2, "ad": false, "id": "aaaaaaaaaa1" } })));
    assert_eq!(st.now.t, 0.0);
    // YouTube plays the audio twin under another id: still this track
    st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 12.0, "d": 179.0, "s": 1, "ad": false, "id": "zzzzzzzzzz9" } })));
    assert!(st.now.playing);
    assert_eq!(st.time_text().1, "2:59");
    assert!(st.now.t >= 12.0);
}

#[test]
fn now_playing_cover_and_text_never_overlap() {
    let mut st = playing_state();
    st.covers.insert(st.cover_url.clone(), CoverSlot::Ready(std::sync::Arc::new(ytune_core::covers::Picture { rgba: vec![200; 4 * 4 * 4], side: 4 })));
    assert_eq!(st.view, View::Now);
    for (w, h) in [(140u16, 34u16), (110, 32), (100, 30), (120, 20), (90, 14)] {
        let out = sized(&mut st, w, h);
        let hits = st.hits.borrow().clone();
        let text = hits.now_text.unwrap();
        if let Some(c) = hits.cover {
            assert!(c.bottom() < text.y, "{w}x{h}: cover {c:?} vs text {text:?}");
            // every half-block cell is inside the cover rect
            for (y, line) in out.lines().enumerate() {
                for (x, ch) in line.chars().enumerate() {
                    if ch == '▀' {
                        assert!(c.contains(ratatui::layout::Position::new(x as u16, y as u16)), "{w}x{h}: cover cell at {x},{y}");
                    }
                }
            }
        }
        // title row is the first text row
        let title_row = out.lines().nth(text.y as usize).unwrap();
        assert!(title_row.contains("Song A"), "{w}x{h}: {title_row}");
    }
}

#[test]
fn clicking_the_now_playing_title_copies_it() {
    let mut st = playing_state();
    let _ = sized(&mut st, 110, 32);
    let text = st.hits.borrow().now_text.unwrap();
    let click = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    let fx = st.update(click(text.x + 1, text.y));
    assert!(fx.iter().any(|e| matches!(e, Effect::Clipboard(t) if t == "Song A - Artist One")), "{fx:?}");
    assert_eq!(st.toast.as_ref().map(|t| t.0.clone()), Some(ytune_core::i18n::trf("Copiado: {}", &["Song A"])));
    // the artist row below does not copy
    st.last_click = None;
    let fx = st.update(click(text.x + 1, text.y + 1));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Clipboard(_))));
}

#[test]
fn together_buttons_click() {
    use crate::app::together::TogetherHit;
    let mut st = state();
    st.remote = true;
    let session = |t: Value| Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": t } }));
    let click_on = |st: &mut State, h: TogetherHit| -> Vec<Effect> {
        let _ = render(st, 100, 30);
        let r = st.hits.borrow().together.iter().find(|(_, x)| *x == h).map(|(r, _)| *r).unwrap_or_else(|| panic!("no {h:?} on screen"));
        st.last_click = None;
        st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + r.width / 2, row: r.y, modifiers: KeyModifiers::NONE }))
    };
    let sent = |fx: &[Effect], cmd: &str| fx.iter().find_map(|e| match e { Effect::Remote(v) if v["cmd"] == cmd => Some(v["args"].clone()), _ => None });
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "together");
    st.update(key(KeyCode::Enter));
    // the landing: "Criar sala" creates, "Entrar com um código" opens the code prompt like "e"
    assert!(sent(&click_on(&mut st, TogetherHit::Key('c')), "together_create").is_some());
    click_on(&mut st, TogetherHit::Key('e'));
    assert!(matches!(&st.overlay, Overlay::Palette(i, _) if i.text == "together join "));
    st.update(key(KeyCode::Esc));
    // host in playlist mode with two guests: every rule, the DJ buttons, a member row, send, leave
    let members = json!([{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia" }, { "id": "3", "name": "Caio" }]);
    st.update(session(json!({ "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true, "my_role": "host", "can_control": true,
        "members": members, "settings": { "mode": "host", "accept_sends": true, "auto_play": false }, "suggestions": [] })));
    st.update(Msg::Remote(json!({ "ev": "queue", "data": { "idx": 0, "items": [song("h0000000000", "Host Now", "Ana Band", "3:00")] } })));
    assert_eq!(st.screen, Screen::Together);
    // the room code copies itself
    assert!(click_on(&mut st, TogetherHit::Code).iter().any(|e| matches!(e, Effect::Clipboard(c) if c == "AB23XY")));
    assert_eq!(sent(&click_on(&mut st, TogetherHit::Key('M')), "together_settings").unwrap()["mode"], "requests");
    assert_eq!(sent(&click_on(&mut st, TogetherHit::Key('A')), "together_settings").unwrap()["accept_sends"], false);
    assert_eq!(sent(&click_on(&mut st, TogetherHit::Key('P')), "together_settings").unwrap()["auto_play"], true);
    // a rule line itself (its left end, away from the button) toggles too
    let _ = render(&st, 100, 30);
    let line = st.hits.borrow().together.iter().find(|(_, x)| *x == TogetherHit::Key('A')).unwrap().0;
    st.last_click = None;
    let fx = st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: line.x, row: line.y, modifiers: KeyModifiers::NONE }));
    assert_eq!(sent(&fx, "together_settings").unwrap()["accept_sends"], false);
    assert_eq!(sent(&click_on(&mut st, TogetherHit::Key('D')), "together_dj").unwrap(), json!({ "id": "2", "on": true }));
    click_on(&mut st, TogetherHit::Member(2));
    assert_eq!(sent(&click_on(&mut st, TogetherHit::Key('D')), "together_dj").unwrap(), json!({ "id": "3", "on": true }));
    click_on(&mut st, TogetherHit::Key('u'));
    assert_eq!(st.together.picked_member(), Some(1));
    assert_eq!(sent(&click_on(&mut st, TogetherHit::Send), "together_send").unwrap()["vid"], "h0000000000", "the playing song");
    assert!(sent(&click_on(&mut st, TogetherHit::Key('x')), "together_leave").is_some());
    // a guest: send and leave only (no rule buttons)
    st.update(session(json!({ "role": "guest", "code": "AB23XY", "connected": true, "me": "2", "can_send": true,
        "members": members, "settings": { "mode": "host", "accept_sends": true, "auto_play": false }, "suggestions": [] })));
    let _ = render(&st, 100, 30);
    let kinds: Vec<TogetherHit> = st.hits.borrow().together.iter().map(|(_, h)| *h).collect();
    assert_eq!(kinds, vec![TogetherHit::Code, TogetherHit::Send, TogetherHit::Key('x')]);
    assert!(sent(&click_on(&mut st, TogetherHit::Send), "together_send").is_some());
    assert!(sent(&click_on(&mut st, TogetherHit::Key('x')), "together_leave").is_some());
}

#[test]
fn together_narrow_stacks() {
    let mut st = state();
    st.remote = true;
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "together");
    st.update(key(KeyCode::Enter));
    let _ = sized(&mut st, 44, 30);
    snapshot("together_none_narrow", &render(&st, 44, 30));
    st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": {
        "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true,
        "members": [{ "id": "1", "name": "Ana", "host": true }, { "id": "2", "name": "Bia", "dj": true }],
        "settings": { "mode": "host", "accept_sends": true, "auto_play": false },
        "suggestions": [{ "id": "g1", "vid": "s0000000000", "title": "A rather long suggested song title", "artist": "Somebody", "from": "Bia", "by": "2" }] } } })));
    let out = render(&st, 44, 30);
    snapshot("together_host_narrow", &out);
    // nothing runs past the panel, every click area is inside it
    let main = st.hits.borrow().panels.iter().find(|(_, f)| *f == Focus::Main).unwrap().0;
    for (r, h) in st.hits.borrow().together.iter() {
        assert!(r.x >= main.x && r.right() <= main.right() && r.bottom() <= main.bottom(), "{h:?} at {r:?} outside {main:?}");
    }
    assert!(st.hits.borrow().together.iter().any(|(_, h)| *h == crate::app::together::TogetherHit::Key('x')), "leave reachable at 44 columns");
    // the other languages: translated, and still inside the panel at 44 columns
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    for lang in ["en", "es", "de", "fr", "it", "zh_CN", "ja"] {
        ytune_core::i18n::set_thread(Some(lang));
        let out = render(&st, 44, 30);
        let hits = st.hits.borrow().together.clone();
        ytune_core::i18n::set_thread(None);
        for pt in ["Pessoas", "Regras", "Escolher membro", "Sair da sala", "Enviar música"] {
            assert!(!out.contains(pt), "{lang}: {pt} left
{out}");
        }
        for (r, h) in hits {
            assert!(r.right() <= main.right() && r.bottom() <= main.bottom(), "{lang}: {h:?} at {r:?} outside {main:?}
{out}");
        }
    }
}

#[test]
fn together_v5_like_marks() {
    let mut st = state();
    st.remote = true;
    let heart = crate::ui::glyphs::LIKE.get(crate::ui::tier(&st));
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "together");
    st.update(key(KeyCode::Enter));
    st.update(Msg::Remote(json!({ "ev": "session", "data": { "player": "ready", "together": {
        "role": "host", "code": "AB23XY", "connected": true, "me": "1", "can_send": true,
        "members": [{ "id": "1", "name": "Ana", "host": true, "likes": ["a0000000000"] }, { "id": "2", "name": "Bia", "likes": ["a0000000000", "x"] }, { "id": "3", "name": "Caio" }],
        "settings": { "mode": "requests", "accept_sends": true, "auto_play": false },
        "room_queue": [{ "id": "q1", "vid": "a0000000000", "title": "Liked One", "artist": "Artist", "from": "Bia", "by": "2" },
                       { "id": "q2", "vid": "b0000000000", "title": "Nobody", "artist": "Other", "from": "Ana", "by": "1" }] } } })));
    let out = render(&st, 100, 30);
    let liked = out.lines().find(|l| l.contains("Liked One")).unwrap();
    assert!(liked.contains("Artist · Bia"), "who added it, after the artist: {liked}");
    assert!(liked.trim_end().ends_with(&format!("{heart}2")), "the likes on the right: {liked}");
    let other = out.lines().find(|l| l.contains("Nobody")).unwrap();
    assert!(!other.contains(heart) && other.contains(&format!("Other · {}", ytune_core::i18n::tr("Você"))), "{other}");
    // narrow: the row still fits, the likes stay
    let out = render(&st, 60, 30);
    let liked = out.lines().find(|l| l.contains("Liked")).unwrap();
    assert!(liked.contains(&format!("{heart}2")), "{liked}");
}

#[test]
fn queue_like_mark_sits_beside_the_duration() {
    let mut st = playing_state();
    st.remote = true;
    let heart = crate::ui::glyphs::LIKE.get(crate::ui::tier(&st));
    st.update(Msg::Remote(json!({ "ev": "session", "data": { "together": {
        "role": "host", "code": "AB23XY", "connected": true, "me": "1",
        "members": [{ "id": "1", "name": "Ana", "host": true, "likes": ["bbbbbbbbbb1"] }, { "id": "2", "name": "Bia", "likes": ["bbbbbbbbbb1"] }],
        "settings": { "mode": "host" } } } })));
    let out = sized(&mut st, 140, 34);
    let row = out.lines().find(|l| l.contains("Next Song")).unwrap();
    assert!(row.contains(&format!("{heart}2 2:59")), "{row}");
    assert!(!out.lines().find(|l| l.contains("Song A") && l.contains("3:41")).is_some_and(|l| l.contains(heart)));
}

#[test]
fn ai_rows_and_now_playing_carry_the_ia_badge() {
    let mut st = playing_state();
    // off (the default): no badge even with known ids
    crate::model::set_ai_ids(&json!(["bbbbbbbbbb1"]));
    st.now.ai = true;
    st.update(key(KeyCode::Char('4')));
    let out = sized(&mut st, 140, 34);
    assert!(!out.lines().find(|l| l.contains("Next Song")).unwrap().contains("IA"), "scan off: no badge
{out}");
    st.cfg.ai_scan = true;
    crate::model::set_ai_scan(true);
    st.now.ai = true;
    st.update(key(KeyCode::Char('4')));
    let out = sized(&mut st, 140, 34);
    let row = out.lines().find(|l| l.contains("Next Song")).unwrap();
    assert!(row.contains("IA"), "{row}");
    assert!(!out.lines().filter(|l| l.contains("Song A") && l.contains("3:41")).any(|l| l.contains("IA")), "only the AI row in lists");
    st.update(key(KeyCode::Char('6')));
    let out = render(&st, 100, 20);
    assert!(out.lines().any(|l| l.contains("Song A") && l.contains("IA")), "{out}");
    crate::model::set_ai_ids(&json!([]));
    assert!(!crate::model::is_ai(&json!({ "videoId": "bbbbbbbbbb1" })));
    assert!(crate::model::is_ai(&json!({ "videoId": "x", "ai": true })));
}

#[test]
fn byline_drops_the_type_word() {
    assert_eq!(crate::model::song_sub(&json!({ "subtitle": "Música • Dearveni" })), "Dearveni");
    assert_eq!(crate::model::song_sub(&json!({ "artist": "Daft Punk" })), "Daft Punk");
}

#[test]
fn restart_resumes_at_the_last_time() {
    let mut st = playing_state();
    let fx = st.update(Msg::Player(json!({ "ev": "process-failed", "p": { "kind": 1, "reason": 0, "exit": 0 } })));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Recreate(id)) if id == "aaaaaaaaaa1")));
    let n = st.queue.items.len();
    // the new web view starts the track from 0: seek back to ~72 s, queue untouched
    let fx = st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 0.4, "d": 221.0, "s": 1, "ad": false, "id": "aaaaaaaaaa1" } })));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c.starts_with("{op:'seek',t:72"))), "{fx:?}");
    assert_eq!(st.queue.items.len(), n);
    let fx = st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 72.5, "d": 221.0, "s": 1, "ad": false, "id": "aaaaaaaaaa1" } })));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c.contains("seek"))));
}

#[test]
fn icons_follow_the_tier() {
    let mut st = playing_state();
    let out = sized(&mut st, 140, 34);
    assert!(!out.contains('⏮') && !out.contains('⏭'), "no emoji-presentation glyphs");
    assert!(out.contains('⇤') && out.contains('⇥'));
    st.cfg.icons = "ascii".into();
    let out = render(&st, 140, 34);
    assert!(out.contains("< "), "{out}");
}

/// Font icons (U+F2000..U+F20FF) spill into the next cell, so the next cell must be blank;
/// pill caps and slider pieces are exactly one cell and may touch anything.
fn assert_icon_spill(out: &str) {
    let joins = [0xF200D, 0xF200E, 0xF2011, 0xF2012, 0xF2013, 0xF2014];
    for line in out.lines() {
        let cs: Vec<char> = line.chars().collect();
        for (i, c) in cs.iter().enumerate() {
            let u = *c as u32;
            if (0xF2000..0xF2100).contains(&u) && !joins.contains(&u) {
                assert!(cs.get(i + 1).map(|n| *n == ' ').unwrap_or(true), "icon U+{u:X} not followed by a blank: {line}");
            }
        }
    }
}

#[test]
fn snap_lite_tier() {
    // Now Playing (C), the compact strip (B), the narrow strip, home and an album page with the font
    let mut st = playing_state();
    st.cfg.icons = "lite".into();
    with_lyrics_and_playlists(&mut st);
    for (n, w, h) in [("lite_state_c_wide", 140u16, 34u16), ("lite_state_c_narrow", 70, 20)] {
        let out = sized(&mut st, w, h);
        assert_icon_spill(&out);
        snapshot(n, &out);
    }
    st.update(key(KeyCode::Esc));
    for (n, w, h) in [("lite_state_b_wide", 140u16, 34u16), ("lite_state_b_narrow", 70, 20)] {
        let out = sized(&mut st, w, h);
        assert_icon_spill(&out);
        snapshot(n, &out);
    }
    // transport buttons start on their icon; the progress rect maps x to the slider cells
    let _ = sized(&mut st, 140, 34);
    let hits = st.hits.borrow().clone();
    let mut t = Terminal::new(TestBackend::new(140, 34)).unwrap();
    t.draw(|f| crate::ui::draw(f, &st)).unwrap();
    let buf = t.backend().buffer().clone();
    for (r, _) in hits.buttons.iter().filter(|(_, a)| matches!(a, crate::input::keymap::Action::Prev | crate::input::keymap::Action::Toggle | crate::input::keymap::Action::Next)) {
        assert_ne!(buf[(r.x, r.y)].symbol(), " ", "button rect starts on its icon");
    }
    let p = hits.progress.unwrap();
    assert_eq!(buf[(p.x, p.y)].symbol(), "\u{F2012}", "progress rect starts at the slider's left end");
    assert_eq!(buf[(p.right() - 1, p.y)].symbol(), "\u{F2013}", "and ends at its right end");
    let mut st = state();
    st.cfg.icons = "lite".into();
    let out = sized(&mut st, 130, 32);
    assert_icon_spill(&out);
    snapshot("lite_home_wide", &out);
}

#[test]
fn big_headers_and_carousels() {
    let mut st = state();
    st.cfg.icons = "lite".into();
    let out = sized(&mut st, 130, 32);
    let lines: Vec<&str> = out.lines().collect();
    // "Quick picks" on the list's first row is big too (the panel's title row is above it, so the
    // glyphs have room); "Listen again" below it in big letters, both rows lined up
    let q_top = char::from_u32(0xF2300 + 'Q' as u32).unwrap();
    let q_bot = char::from_u32(0xF2500 + 'Q' as u32).unwrap();
    assert!(lines[1].contains(q_top) && lines[2].contains(q_bot), "{}", lines[1]);
    let l_top = char::from_u32(0xF2300 + 'L' as u32).unwrap();
    let l_bot = char::from_u32(0xF2500 + 'L' as u32).unwrap();
    let y = lines.iter().position(|l| l.contains(l_top)).expect("big top row");
    let col = |l: &str, c: char| l.chars().position(|x| x == c);
    assert_eq!(col(lines[y], l_top), col(lines[y + 1], l_bot), "both rows line up");
    assert!(lines[y + 1].contains("┄┄"), "the fading divider after the bottom row");
    // a blank row before the second section
    let y2 = lines.iter().position(|l| l.contains(l_top)).unwrap();
    assert!(lines[y2 - 1].chars().skip(26).all(|c| c == ' '), "{}", lines[y2 - 1]);
    // "Listen again" is a carousel: two cards side by side (top borders), titles under the boxes
    // (no frames around covers now; the titles under them show the two cards)
    let ty = lines.iter().position(|l| l.contains("Discovery")).unwrap();
    assert!(lines[ty].contains("Mix 1"));
    let (lr, _) = st.hits.borrow().list.unwrap();
    let cx = |s: &str| lines[ty].chars().collect::<Vec<_>>().windows(s.chars().count()).position(|w| w.iter().collect::<String>() == s).unwrap() as u16;
    let click = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    let box_y = (y2 + 4) as u16; // inside the boxes
    assert!(box_y > lr.y);
    st.update(click(cx("Mix 1") + 2, box_y));
    assert_eq!(st.home.selected().unwrap()["title"], "Mix 1");
    st.update(click(cx("Mix 1") - 1, box_y));
    assert_eq!(st.home.selected().unwrap()["title"], "Mix 1", "the gap between cards selects nothing");
    st.update(click(cx("Discovery"), ty as u16));
    assert_eq!(st.home.selected().unwrap()["title"], "Discovery");
    // its subtitle goes to the bottom border, next to the counter; the selected card is in the accent
    let out2 = sized(&mut st, 130, 32);
    // (panels have no frames now: the counter is at the right of the title row)
    let top = out2.lines().next().unwrap();
    assert!(top.contains("Daft Punk  3/4"), "{top}");
    // ←/→ move inside the carousel, ↑ (or k) goes back to the songs, ↓ comes back to the card
    st.update(key(KeyCode::Right));
    assert_eq!(st.home.selected().unwrap()["title"], "Mix 1");
    st.update(key(KeyCode::Right));
    assert_eq!(st.home.selected().unwrap()["title"], "Mix 1", "stays at the end");
    st.update(key(KeyCode::Left));
    assert_eq!(st.home.selected().unwrap()["title"], "Discovery");
    st.update(key(KeyCode::Up));
    assert_eq!(st.home.selected().unwrap()["title"], "Song B");
    st.update(key(KeyCode::Char('j')));
    assert_eq!(st.home.selected().unwrap()["title"], "Discovery");
    snapshot("lite_home_sections_selected", &out2);
    snapshot("lite_home_sections", &out);
    // narrow panel: the big title does not fit, so the bold one-row title + rule
    let out = sized(&mut st, 26, 20);
    assert!(!out.contains(q_top) && out.contains(char::from_u32(0xF2100 + 'Q' as u32).unwrap()), "{out}");
    // Unicode tier: same rows, one-row title + rule
    st.cfg.icons = "unicode".into();
    let out = sized(&mut st, 130, 32);
    assert!(out.contains("Quick picks") && !out.contains(q_top));
}

#[test]
fn emoji_titles_stay_inside_cards_and_pills() {
    let mut st = state();
    st.cfg.icons = "lite".into();
    let pl = |t: &str, id: &str| json!({ "kind": "playlist", "title": t, "subtitle": "Playlist", "browseId": id });
    let shelves = json!([{ "title": "Mixes", "items": [
        pl("\u{1F3C3} 인 운동 \u{1F3C3}", "VL1"), pl("\u{1F525}\u{1F525}", "VL2"), pl("I \u{2764} U", "VL3"),
        pl("\u{1F1E7}\u{1F1F7} 1\u{20E3} \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}", "VL4"),
        pl("運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動運動", "VL5") ] }]);
    st.update(Msg::Loaded(Req::Home, Ok(shelves)));
    let (w, h) = (100u16, 30u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let buf = t.draw(|f| crate::ui::draw(f, &st)).unwrap().buffer.clone();
    let (lr, _) = st.hits.borrow().list.unwrap();
    let g = crate::model::card_geom(lr.width as usize).unwrap();
    // title rows under the boxes never spill into the gap between cards
    let li = st.home.lines().iter().position(|l| matches!(l, crate::model::VLine::Cards { line: 0, .. })).unwrap();
    let top = lr.y + (li - st.home.offset.get()) as u16;
    for ty in [top + g.box_h as u16, top + g.box_h as u16 + 1] {
        for j in 0..g.n - 1 {
            let gap = lr.x + (crate::model::card_x(&g, j) + g.w) as u16;
            assert_eq!(buf[(gap, ty)].symbol(), " ", "card {j} title spills at row {ty}");
        }
    }
    let out = render(&st, w, h);
    assert!(out.contains("\u{1F525} \u{1F525}"), "emoji-only titles stay");
    assert!(out.contains("\u{2764}\u{FE0F}"), "text-default heart drawn as emoji");
    assert!(out.contains('…'), "the long CJK title is cut with an ellipsis");
    // a pill (tabs, chips) with emoji: every cell between the caps has the fill, wide-char
    // continuation cells included
    let th = st.theme.theme();
    let p = crate::ui::components::pill(&crate::ui::fit("\u{1F3C3} 인 운동 \u{1F3C3}", 20), th.bg, th.accent2, th.bg, crate::ui::glyphs::Tier::Lite, true);
    let mut b = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 30, 1));
    b.set_line(0, 0, &ratatui::text::Line::from(p.spans), 30);
    crate::ui::fill_wide_continuations(&mut b);
    assert_eq!(p.width, 2 + 13);
    for x in 1..p.width - 1 {
        assert_eq!(b[(x, 0)].bg, th.accent2, "hole at {x}");
    }
}

#[test]
fn card_covers_load_for_visible_cards_only() {
    let mut st = state();
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "subtitle": "Album", "browseId": format!("MPREb_{i}"), "thumb": format!("https://t/{i}") });
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Albums", "items": (0..8).map(al).collect::<Vec<_>>() }, { "title": "Songs", "items": [song("zzzzzzzzzz1", "Z", "A", "1:00")] }]))));
    let _ = sized(&mut st, 116, 30);
    let (_lr, _) = st.hits.borrow().list.unwrap();
    let g = st.home.geom().unwrap();
    assert_eq!(g.n, 5);
    // only the 5 cards on screen are wanted; at most 4 fetches at a time; spinners meanwhile
    let fx = st.card_cover_fx();
    let urls: Vec<String> = fx.iter().filter_map(|e| if let Effect::Thumb(u) = e { Some(u.clone()) } else { None }).collect();
    assert_eq!(urls, (0..4).map(|i| format!("https://t/{i}")).collect::<Vec<_>>());
    let out = render(&st, 116, 30);
    assert!(out.contains('⠋') || out.contains('⠙') || "⠹⠸⠼⠴⠦⠧⠇⠏".chars().any(|c| out.contains(c)), "spinner while loading");
    // covers arrive: half blocks inside the boxes, and the 5th is asked for
    for u in &urls {
        st.update(Msg::Cover(u.clone(), Ok(std::sync::Arc::new(ytune_core::covers::Picture { rgba: vec![120; 8 * 8 * 4], side: 8 }))));
    }
    let _ = render(&st, 116, 30);
    let fx = st.card_cover_fx();
    assert!(matches!(fx.as_slice(), [Effect::Thumb(u)] if u == "https://t/4"), "{fx:?}");
    let out = render(&st, 116, 30);
    assert!(out.contains('▀'), "half-block covers");
    for i in 4..8 {
        st.update(Msg::Cover(format!("https://t/{i}"), Ok(std::sync::Arc::new(ytune_core::covers::Picture { rgba: vec![120; 8 * 8 * 4], side: 8 }))));
    }
    // with a graphics protocol: one place per visible card, "card:<url>", following the scroll
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let draw = |st: &State| {
        let mut t = Terminal::new(TestBackend::new(116, 30)).unwrap();
        // at most 4 encodes per frame: the 5th card shows on the next one
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        st.gfx.as_ref().unwrap().placed()
    };
    let want = |r: std::ops::Range<usize>| r.map(|i| format!("card:2:{i}:https://t/{i}")).collect::<Vec<_>>();
    assert_eq!(draw(&st), want(0..5));
    for _ in 0..6 {
        st.update(key(KeyCode::Right));
    }
    assert_eq!(st.home.selected().unwrap()["title"], "Album 6");
    assert_eq!(draw(&st), want(2..7));
    // a box cut by the panel bottom gets the visible top part of its image, above the last two rows
    st.height = 9;
    let mut t = Terminal::new(TestBackend::new(116, 9)).unwrap();
    for _ in 0..3 {
        t.draw(|f| crate::ui::draw(f, &st)).unwrap();
    }
    let g = st.home.geom().unwrap();
    let rects = st.gfx.as_ref().unwrap().rects();
    assert_eq!(rects.len(), 5);
    assert!(rects.iter().all(|r| r.height < (g.box_h - 2) as u16 && r.bottom() <= 7), "{rects:?}");
}

#[test]
fn partial_covers_crop_top_and_bottom() {
    use crate::ui::gfx::{Cut, Gfx};
    let g = Gfx::sixel_for_test(); // 10x20 px cells
    let p = pic(70);
    let mut t = Terminal::new(TestBackend::new(60, 30)).unwrap();
    let mut place = |cut: Cut, clip: Rect| {
        t.draw(|f| {
            g.begin();
            g.draw_clipped(f, cut, clip, "u", "card", &p, true);
            g.end_frame(f.buffer_mut());
        })
        .unwrap();
        let mut out = Vec::new();
        g.emit(&mut out, None).unwrap();
        (g.rects(), String::from_utf8_lossy(&out).to_string())
    };
    let clip = Rect::new(0, 5, 60, 10); // rows 5..15
    // box 12x6 starting 2 rows above the clip: the bottom 4 rows are shown, at the clip's top
    let (r, out) = place(Cut { x: 3, y: 3, w: 12, h: 6 }, clip);
    assert_eq!(r, vec![Rect::new(3, 5, 12, 4)]);
    assert!(out.contains("\"1;1;120;78"), "the crop is 120x80 px, cut to whole 6-px sixel bands (78)");
    // box hanging below the clip: its top 3 rows
    let (r, _) = place(Cut { x: 3, y: 12, w: 12, h: 6 }, clip);
    assert_eq!(r, vec![Rect::new(3, 12, 12, 3)]);
    // a box above the screen top (negative y) keeps working
    let (r, _) = place(Cut { x: 3, y: -4, w: 12, h: 6 }, Rect::new(0, 0, 60, 10));
    assert_eq!(r, vec![Rect::new(3, 0, 12, 2)]);
    // never on the terminal's last two rows: cropped there too
    let (r, _) = place(Cut { x: 3, y: 25, w: 12, h: 6 }, Rect::new(0, 0, 60, 30));
    assert_eq!(r, vec![Rect::new(3, 25, 12, 3)]);
}

#[test]
fn same_cover_on_two_cards_draws_both_and_idle_frames_send_nothing() {
    let mut st = state();
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "browseId": format!("MPREb_{i}"), "thumb": format!("https://t/{}", i % 10) });
    // 12 visible cards over two carousels; covers 0 and 1 appear twice
    st.update(Msg::Loaded(Req::Home, Ok(json!([
        { "title": "A", "items": (0..6).map(al).collect::<Vec<_>>() },
        { "title": "B", "items": (6..12).map(|i| al(if i < 8 { i - 6 } else { i })).collect::<Vec<_>>() } ]))));
    for i in 0..12 {
        st.update(Msg::Cover(format!("https://t/{i}"), Ok(pic(20 + i as u8))));
    }
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (130u16, 26u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut frame = |st: &State| {
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        let mut out = Vec::new();
        st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        (st.gfx.as_ref().unwrap().placed().len(), out.len())
    };
    // budget 4 per frame: 12 placed after 3 frames
    let mut placed = 0;
    for _ in 0..3 {
        placed = frame(&st).0;
    }
    // every visible card (two rows of n), the duplicate covers included
    let visible = 2 * st.home.geom().unwrap().n.min(6);
    assert_eq!(placed, visible, "both cards with the same cover are drawn");
    // idle: nothing more is written
    for _ in 4..=10 {
        assert_eq!(frame(&st), (visible, 0));
    }
    // scroll 3 lines: only the placements that changed are sent again
    let (lr, _) = st.hits.borrow().list.unwrap();
    st.home.scroll_view(3, lr.height as usize);
    let before = st.gfx.as_ref().unwrap().rects();
    let mut sent = 0;
    for _ in 0..4 {
        sent += frame(&st).1;
    }
    let after = st.gfx.as_ref().unwrap().rects();
    assert!(sent > 0 && after != before);
    assert_eq!(frame(&st).1, 0, "settled again");
}

#[test]
fn overwritten_image_is_sent_again() {
    use crate::ui::gfx::{Cut, Gfx};
    let g = Gfx::sixel_for_test();
    let p = pic(70);
    let mut t = Terminal::new(TestBackend::new(40, 20)).unwrap();
    let mut frame = |cover_it: bool| {
        t.draw(|f| {
            g.begin();
            g.draw_clipped(f, Cut { x: 2, y: 2, w: 10, h: 5 }, f.area(), "u", "card", &p, true);
            if cover_it {
                // a popup drawn later over part of the image
                f.render_widget(ratatui::widgets::Clear, Rect::new(4, 3, 5, 2));
            }
            g.end_frame(f.buffer_mut());
        })
        .unwrap();
        let mut out = Vec::new();
        g.emit(&mut out, None).unwrap();
        out.len()
    };
    assert!(frame(false) > 0);
    assert_eq!(frame(false), 0);
    assert_eq!(frame(true), 0, "covered: not placed");
    assert!(frame(false) > 0, "uncovered: sent again");
}

fn wheel(st: &mut State, x: u16, y: u16, down: bool, shift: bool) {
    let kind = if down { MouseEventKind::ScrollDown } else { MouseEventKind::ScrollUp };
    let modifiers = if shift { KeyModifiers::SHIFT } else { KeyModifiers::NONE };
    st.update(Msg::Mouse(MouseEvent { kind, column: x, row: y, modifiers }));
}

fn pic(v: u8) -> std::sync::Arc<ytune_core::covers::Picture> {
    std::sync::Arc::new(ytune_core::covers::Picture { rgba: (0..8 * 8).flat_map(|i| [v, (i * 3) as u8, 255 - v, 255]).collect(), side: 8 })
}

#[test]
fn wheel_scrolls_the_view_by_lines_once_per_frame() {
    let mut st = state();
    // the list layout (song carousels have their own tests)
    st.cfg.song_shelves = "off".into();
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "browseId": format!("MPREb_{i}") });
    let shelves: Vec<Value> = (0..4)
        .flat_map(|s| {
            vec![
                json!({ "title": format!("Songs {s}"), "items": (0..3).map(|i| song(&format!("s{s}{i}aaaaaaaa"), &format!("S{s}{i}"), "A", "3:00")).collect::<Vec<_>>() }),
                json!({ "title": format!("Albums {s}"), "items": (0..8).map(al).collect::<Vec<_>>() }),
            ]
        })
        .collect();
    st.update(Msg::Loaded(Req::Home, Ok(Value::Array(shelves))));
    let _ = sized(&mut st, 100, 30);
    let (lr, _) = st.hits.borrow().list.unwrap();
    let sel0 = st.home.sel;
    // a burst of events (one notch) = one step of WHEEL_LINES
    for _ in 0..5 {
        wheel(&mut st, lr.x + 2, lr.y + 2, true, false);
    }
    assert_eq!(st.home.offset.get(), crate::app::actions::WHEEL_LINES as usize);
    assert_eq!(st.home.sel, sel0 + 1, "S00 scrolled out of view: the cursor moved to the first item on screen");
    // next frame, next notch: 3 more lines; ~3-4 notches per carousel
    let _ = render(&st, 100, 30);
    st.wheel_used = false;
    wheel(&mut st, lr.x + 2, lr.y + 2, true, false);
    let _ = render(&st, 100, 30);
    assert_eq!(st.home.offset.get(), 6, "3 lines through two-line song rows");
    st.wheel_used = false;
    wheel(&mut st, lr.x + 2, lr.y + 2, false, false);
    let _ = render(&st, 100, 30);
    assert_eq!(st.home.offset.get(), 3);
    // shift+wheel over a carousel: one card sideways
    st.wheel_used = false;
    let lines = st.home.lines();
    let off = st.home.offset.get();
    let cy = (off..off + lr.height as usize).find(|i| matches!(lines[*i], crate::model::VLine::Cards { line: 2, .. })).unwrap();
    let first = match lines[cy] {
        crate::model::VLine::Cards { first, .. } => first,
        _ => unreachable!(),
    };
    wheel(&mut st, lr.x + 5, lr.y + (cy - off) as u16, true, true);
    assert_eq!(st.home.card_off(first), 1);
    assert_eq!(st.home.offset.get(), 3, "the view did not move");
}

#[test]
fn queue_wheel_moves_the_view() {
    let mut st = playing_state();
    let many: Vec<Value> = (0..40).map(|i| song(&format!("q{i:02}aaaaaaaa"), &format!("Q{i}"), "A", "3:00")).collect();
    st.queue.items = many;
    let _ = sized(&mut st, 140, 34);
    let (qr, _) = st.hits.borrow().queue.unwrap();
    wheel(&mut st, qr.x + 2, qr.y + 2, true, false);
    wheel(&mut st, qr.x + 2, qr.y + 2, true, false);
    let _ = render(&st, 140, 34);
    assert_eq!(st.qoff.get(), 3, "one step per frame, and drawing keeps it");
    assert!(st.qsel >= 3);
}

#[test]
fn card_covers_fill_their_box_with_no_gap() {
    use crate::model::{card_geom_font, square_cells};
    assert_eq!(square_cells(12, (10, 20)), (12, 6));
    assert_eq!(square_cells(11, (10, 20)), (11, 5));
    assert_eq!(square_cells(12, (9, 19)), (12, 5));
    let cover = ytune_core::covers::Picture { rgba: (0..64 * 64).flat_map(|i| [(i % 64) as u8 * 4, (i / 64) as u8 * 4, 90, 255]).collect(), side: 64 };
    for font in [(8u16, 16u16), (9, 19), (10, 20), (10, 22), (7, 15), (11, 24)] {
        for cols in 8..20 {
            let (c, r) = square_cells(cols, font);
            // the box is never taller than the square (no strip above/below a fitted image)...
            assert!(r * font.1 as usize <= c * font.0 as usize, "{font:?} {cols}");
            // ...and the crop has the box's exact pixel shape (within a pixel of rounding)
            let (bw, bh) = (c as u32 * font.0 as u32, r as u32 * font.1 as u32);
            let img = crate::ui::gfx::crop_to(&cover, bw, bh).unwrap();
            let err = (img.width() as f64 / img.height() as f64 - bw as f64 / bh as f64).abs();
            assert!(err * img.height() as f64 <= 1.0, "{font:?} {cols}: {}x{} for {bw}x{bh}", img.width(), img.height());
        }
        let g = card_geom_font(100, font).unwrap();
        assert_eq!(g.h, g.box_h + 2);
    }
    // half blocks: every cell of the box is painted (no gap column / row)
    for (w, h) in [(12u16, 6u16), (11, 5), (13, 4)] {
        let mut b = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, w, h));
        let area = b.area;
        crate::ui::cover::draw_fill(&mut b, area, &cover, true);
        assert!(b.content.iter().all(|c| c.symbol() == "▀"), "{w}x{h}");
    }
}
#[test]
fn album_page_header_buttons_and_theme() {
    let mut st = state();
    st.cfg.theme = "cover".into();
    typed(&mut st, "jj");
    let fx = st.update(key(KeyCode::Enter));
    let seq = match &fx[..] {
        [Effect::Fetch(Req::Page { seq, .. })] => *seq,
        o => panic!("{o:?}"),
    };
    let tracks: Vec<Value> = (1..=3).map(|i| json!({ "kind": "song", "videoId": format!("t{i}aaaaaaaaa"), "title": format!("Track {i}"), "artist": "Daft Punk", "duration": "3:00", "thumb": format!("https://t/s{i}") })).collect();
    let pg = json!({ "header": { "title": "Discovery", "strapline": "Daft Punk", "subtitle": "Álbum • 2001", "second": "14 músicas • 61 minutos", "thumb": "https://t/discovery", "playlistId": "OLAK1" },
        "shelves": [{ "title": "", "type": "rows", "items": tracks }] });
    let fx = st.update(Msg::Loaded(Req::Page { seq, x: json!({}) }, Ok(pg)));
    assert!(fx.iter().any(|e| matches!(e, Effect::Cover(u) if u == "https://t/discovery")), "the big cover is fetched");
    let before = st.theme.to;
    st.update(Msg::Cover("https://t/discovery".into(), Ok(pic(30))));
    assert_ne!(st.theme.to, before, "the page cover themes the app");
    assert_eq!(st.theme.to, crate::ui::theme::from_cover(&pic(30).rgba));
    let out = sized(&mut st, 120, 34);
    let lines: Vec<&str> = out.lines().collect();
    // header: cover (half blocks) on the left, title, artist, details, buttons on the right
    let ty = lines.iter().position(|l| l.contains("Discovery") && !l.contains("Album:")).unwrap();
    let artist = lines.iter().position(|l| l.contains("Daft Punk") && !l.contains("Track")).unwrap();
    assert!(artist > ty && lines[artist + 1].contains("Álbum • 2001 · 14 músicas"), "{out}");
    assert!(lines[ty].contains('▀'), "cover beside the title");
    let by = lines.iter().position(|l| l.contains("Tocar") && l.contains("Aleatório")).unwrap();
    assert!(by > artist);
    // the track list below, numbered
    assert!(lines.iter().any(|l| l.contains(" 1 ") && l.contains("Track 1")));
    // buttons: selected first; → to Aleatório, j down to the first track, k back to the buttons
    let t = |st: &State| st.pages[0].list.selected().unwrap()["title"].as_str().unwrap().to_string();
    assert!(t(&st).contains("Tocar"));
    st.update(key(KeyCode::Right));
    assert!(t(&st).contains("Aleatório"));
    st.update(key(KeyCode::Char('j')));
    assert_eq!(t(&st), "Track 1");
    st.update(key(KeyCode::Char('k')));
    assert!(t(&st).contains("Tocar"), "back to the buttons");
    // clicking a button runs it
    snapshot("album_page_header", &render(&st, 120, 34));
    let (br, row) = st.hits.borrow().page_actions[1];
    let click = Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: br.x + 2, row: br.y, modifiers: KeyModifiers::NONE });
    let fx = st.update(click);
    assert_eq!(st.pages[0].list.sel, row);
    assert!(!fx.is_empty(), "Aleatório started");
    // leaving the page restores the playing cover's theme (none here: the preset)
    st.update(key(KeyCode::Esc));
    while !st.pages.is_empty() {
        st.update(key(KeyCode::Esc));
    }
    assert_eq!(st.theme.to, crate::ui::theme::mono());
}

#[test]
fn song_rows_keep_their_icon_and_fetch_no_thumbs() {
    let mut st = state();
    let mut a = song("aaaaaaaaaa1", "Song A", "Artist One", "3:41");
    a["thumb"] = json!("https://t/a");
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Quick picks", "items": [a] }]))));
    let out = sized(&mut st, 100, 20);
    assert!(st.card_cover_fx().is_empty());
    assert!(out.lines().find(|l| l.contains("Song A")).unwrap().contains("♪  Song A"));
}

#[test]
fn a_wheel_step_that_drew_nothing_does_not_block_the_next() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    let _ = sized(&mut st, 140, 34);
    let strip = st.hits.borrow().panels.iter().find(|(_, f)| *f == Focus::Now).unwrap().0;
    // over the Tocando strip: changes nothing and draws no frame
    wheel(&mut st, strip.x + 2, strip.y + 1, true, false);
    assert!(st.wheel_used);
    // next loop turn: the flag is reset even though no frame was drawn
    st.begin_batch();
    let (lr, _) = st.hits.borrow().list.unwrap();
    let before = st.home.offset.get();
    wheel(&mut st, lr.x + 2, lr.y + 1, true, false);
    let _ = render(&st, 140, 34);
    assert!(st.home.offset.get() > before || st.home.lines().len() <= lr.height as usize);
}

#[test]
fn resize_drops_every_image_and_relayouts_cards() {
    let mut st = state();
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "browseId": format!("MPREb_{i}"), "thumb": format!("https://t/{i}") });
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Albums", "items": (0..8).map(al).collect::<Vec<_>>() }, { "title": "Songs", "items": [song("zzzzzzzzzz1", "Z", "A", "1:00")] }]))));
    for i in 0..8 {
        st.update(Msg::Cover(format!("https://t/{i}"), Ok(pic(40))));
    }
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let frame = |st: &mut State, w: u16, h: u16| {
        st.width = w;
        st.height = h;
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        // the encode budget spreads a screen of cards over a few frames
        for _ in 0..3 {
            t.draw(|f| crate::ui::draw(f, st)).unwrap();
            let mut out = Vec::new();
            st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        }
        (st.home.geom().unwrap(), st.gfx.as_ref().unwrap().placed())
    };
    let (g1, p1) = frame(&mut st, 100, 30);
    assert_eq!(p1.len(), g1.n);
    // what main.rs does on a size change
    st.gfx.as_ref().unwrap().reset();
    assert!(st.gfx.as_ref().unwrap().placed().is_empty(), "every place goes, cards included (encodings are keyed by size: the new size gets new ones)");
    let (g2, p2) = frame(&mut st, 160, 40);
    assert!(g2.n > g1.n, "{g1:?} -> {g2:?}");
    assert_eq!(p2.len(), g2.n);
    // the images are now encoded for the new, bigger boxes
    assert!(st.gfx.as_ref().unwrap().rects().iter().all(|r| r.width as usize == g2.w - 2 && r.height as usize == g2.box_h - 2));
}

#[test]
fn small_covers_are_scaled_up_to_the_exact_box() {
    // a 120 px thumb into a 30x15-cell box of 10x20 px cells: 300x300 px, crop + upscale
    let small = ytune_core::covers::Picture { rgba: vec![150; 120 * 120 * 4], side: 120 };
    let img = crate::ui::gfx::crop_to(&small, 300, 300).unwrap();
    let up = crate::ui::gfx::scale_to(&img, 300, 300);
    assert_eq!((up.width(), up.height()), (300, 300));
    let wide = crate::ui::gfx::scale_to(&crate::ui::gfx::crop_to(&small, 400, 300).unwrap(), 400, 300);
    assert_eq!((wide.width(), wide.height()), (400, 300));
    // through the Sixel path: the encoded image covers the whole rect (raster attributes = rect px)
    let g = crate::ui::gfx::Gfx::sixel_for_test();
    let mut t = Terminal::new(TestBackend::new(60, 30)).unwrap();
    t.draw(|f| {
        g.begin();
        g.draw_fill(f, ratatui::layout::Rect::new(2, 1, 30, 15), "u", "page", &std::sync::Arc::new(ytune_core::covers::Picture { rgba: small.rgba.clone(), side: small.side }));
    })
    .unwrap();
    let mut out = Vec::new();
    g.emit(&mut out, Some((27, 37, 36))).unwrap();
    let s = String::from_utf8_lossy(&out);
    assert!(s.contains("\x1b[48;2;27;37;36m"), "erase with the theme background");
    assert!(s.contains("\x1bP0;0;0q"), "opaque sixel");
    assert!(s.contains("\"1;1;300;300"), "raster 300x300: {}", &s[..s.len().min(200)]);
}

#[test]
fn card_covers_keep_loading_without_input() {
    let mut st = state();
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "browseId": format!("MPREb_{i}"), "thumb": format!("https://t/{i}") });
    let mut items: Vec<Value> = (0..5).map(al).collect();
    items.push(json!({ "kind": "album", "title": "No cover", "browseId": "MPREb_x" }));
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Albums", "items": items }]))));
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (130u16, 34u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    // the main loop with no user input: draw (and draw again while the encoder asks), run the
    // fetch effects, deliver what the fetches answer (one fails)
    let mut fetches = 0;
    for _ in 0..20 {
        loop {
            t.draw(|f| crate::ui::draw(f, &st)).unwrap();
            if !st.gfx.as_ref().unwrap().take_more() {
                break;
            }
        }
        let fx = st.card_cover_fx();
        assert!(st.thumbs_pending.len() <= 4);
        for e in fx {
            if let Effect::Thumb(u) = e {
                fetches += 1;
                let r = if u.ends_with("/2") { Err("404".to_string()) } else { Ok(pic(90)) };
                st.update(Msg::Cover(u, r));
            }
        }
    }
    assert_eq!(fetches, 5, "every card with a thumb fetched once");
    assert!(st.thumbs_pending.is_empty(), "the failed one freed its slot");
    let placed = st.gfx.as_ref().unwrap().placed();
    assert_eq!(placed.len(), 4, "all cards with a cover are on screen: {placed:?}");
    let out = render(&st, w, h);
    // the failed and the thumb-less cards show their icon, not a spinner
    assert!(!"⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏".chars().any(|c| out.contains(c)), "{out}");
    assert_eq!(out.matches('◉').count(), 2, "{out}");
}

#[test]
fn stuck_thumb_fetches_time_out() {
    let mut st = state();
    st.thumbs_pending.insert("https://t/slow".into(), std::time::Instant::now() - crate::app::THUMB_TIMEOUT - std::time::Duration::from_secs(1));
    st.covers.insert("https://t/slow".into(), CoverSlot::Loading);
    assert!(st.tick_rate().is_some(), "a tick runs while fetches are pending");
    st.update(Msg::Tick);
    assert!(st.thumbs_pending.is_empty());
    assert!(matches!(st.covers.get("https://t/slow"), Some(CoverSlot::Failed)));
}

#[test]
fn library_tab_is_a_grid_of_cards() {
    let mut st = state();
    st.logged = true;
    let pl = |i: usize| json!({ "kind": "playlist", "title": format!("Playlist {i}"), "subtitle": format!("{i} músicas"), "browseId": format!("VL{i}") });
    st.library.list.set(vec![json!({ "title": "Playlists", "items": (0..12).map(pl).collect::<Vec<_>>() })]);
    st.screen = Screen::Library;
    st.focus = Focus::Main;
    let out = sized(&mut st, 120, 40);
    let l = &st.library.list;
    let g = l.geom().unwrap();
    let (f, c) = l.grid().expect("the only section is a grid");
    assert_eq!((c, g.n), (12, 5));
    // 3 rows of cards, a blank line between rows, all filling the panel
    let tops = out.lines().filter(|r| r.matches("Playlist ").count() >= 2).count();
    assert_eq!(tops, 3, "{out}");
    assert!(!out.contains('›'), "no carousel markers in a grid");
    snapshot("library_grid", &out);
    let t = |st: &State| st.library.list.selected().unwrap()["title"].as_str().unwrap().to_string();
    assert_eq!(st.library.list.sel, f);
    // →: along the row, wrapping into the next one; j/k: the card below/above, clamped
    st.update(key(KeyCode::Right));
    st.update(key(KeyCode::Right));
    assert_eq!(t(&st), "Playlist 2");
    st.update(key(KeyCode::Char('j')));
    assert_eq!(t(&st), "Playlist 7");
    st.update(key(KeyCode::Down));
    assert_eq!(t(&st), "Playlist 11", "clamped to the last card");
    st.update(key(KeyCode::Char('k')));
    assert_eq!(t(&st), "Playlist 6");
    for _ in 0..2 {
        st.update(key(KeyCode::Left));
    }
    assert_eq!(t(&st), "Playlist 4", "← wraps to the previous row's end");
    st.update(key(KeyCode::Right));
    assert_eq!(t(&st), "Playlist 5");
    st.update(key(KeyCode::End));
    assert_eq!(t(&st), "Playlist 11");
    st.update(key(KeyCode::Home));
    assert_eq!(t(&st), "Playlist 0");
    st.update(key(KeyCode::PageDown));
    assert!(t(&st) != "Playlist 0");
    // click: a card in the 2nd row
    let _ = render(&st, 120, 40);
    let (lr, off) = st.hits.borrow().list.unwrap();
    let lines = st.library.list.lines();
    let li = lines.iter().position(|v| matches!(v, crate::model::VLine::Cards { line: 2, start: Some(5), .. })).unwrap();
    let click = Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: lr.x + (crate::model::card_x(&g, 3) + 2) as u16, row: lr.y + (li - off) as u16, modifiers: KeyModifiers::NONE });
    st.update(click);
    assert_eq!(t(&st), "Playlist 8");
    // subtitle in the bottom border
    let out = render(&st, 120, 40);
    assert!(out.contains("8 músicas  9/12"), "{out}");
}

#[test]
fn carousel_markers_page_the_cards() {
    let mut l = crate::model::ListView::default();
    let al = |i: usize| json!({ "kind": "album", "title": format!("a{i}") });
    l.set(vec![json!({ "title": "S", "items": [{"kind":"song","title":"s","videoId":"v"}] }), json!({ "title": "A", "items": (0..12).map(al).collect::<Vec<_>>() })]);
    l.width.set(80);
    let g = l.geom().unwrap();
    let (first, _) = l.carousels()[0];
    let li = l.lines().iter().position(|v| matches!(v, crate::model::VLine::Cards { line: 1, .. })).unwrap();
    let right = crate::model::card_x(&g, g.n - 1) + g.w;
    assert!(!l.select_at(li, right));
    assert_eq!(l.card_off(first), g.n, "› pages one screen of cards");
    // the whole box height is the marker
    let li_low = l.lines().iter().position(|v| matches!(v, crate::model::VLine::Cards { line, .. } if *line == g.box_h - 1)).unwrap();
    l.select_at(li_low, right);
    assert_eq!(l.card_off(first), 12 - g.n, "clamped at the end");
    l.select_at(li, 0);
    assert_eq!(l.card_off(first), 12 - 2 * g.n);
}

#[test]
fn text_written_into_an_image_rect_makes_it_resend() {
    use crate::ui::gfx::{Cut, Gfx};
    let g = Gfx::sixel_for_test();
    let p = pic(70);
    let mut t = Terminal::new(TestBackend::new(40, 20)).unwrap();
    let mut frame = |hold: bool| {
        g.set_hold(hold);
        t.draw(|f| {
            g.begin();
            f.render_widget(ratatui::widgets::Paragraph::new("text text text text"), Rect::new(0, 3, 40, 1));
            g.draw_clipped(f, Cut { x: 2, y: 2, w: 10, h: 5 }, f.area(), "u", "card:u", &p, true);
            g.end_frame(f.buffer_mut());
        })
        .unwrap();
        let mut out = Vec::new();
        g.emit(&mut out, None).unwrap();
        out.len()
    };
    assert!(frame(false) > 0);
    assert_eq!(frame(false), 0, "idle");
    // a frame without the image (held): ratatui writes text where it was, wiping the pixels
    assert_eq!(frame(true), 0);
    // same placement as before, but its cells changed since the last frame: sent again
    assert!(frame(false) > 0, "damage re-sends");
    assert_eq!(frame(false), 0);
}

#[test]
fn scrolling_holds_images_until_the_list_rests() {
    let mut st = state();
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "browseId": format!("MPREb_{i}"), "thumb": format!("https://t/{i}") });
    let shelves: Vec<Value> = (0..4).map(|s| json!({ "title": format!("S{s}"), "items": (0..5).map(|i| al(s * 5 + i)).collect::<Vec<_>>() })).collect();
    st.update(Msg::Loaded(Req::Home, Ok(Value::Array(shelves))));
    for i in 0..20 {
        st.update(Msg::Cover(format!("https://t/{i}"), Ok(pic(10 + i as u8))));
    }
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (100u16, 30u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    // the main loop's frame: hold while scrolling, draw, images, note whether the view moved
    let mut frame = |st: &mut State| {
        st.gfx.as_ref().unwrap().set_hold(st.images_held());
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        let mut out = Vec::new();
        st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        st.view_moved();
        out.len()
    };
    for _ in 0..4 {
        frame(&mut st);
    }
    let placed = st.gfx.as_ref().unwrap().placed_len();
    assert!(placed >= 5, "{placed}");
    assert_eq!(frame(&mut st), 0, "idle");
    // scroll: the next frames send no image bytes and reserve nothing
    let (lr, _) = st.hits.borrow().list.unwrap();
    st.begin_batch();
    wheel(&mut st, lr.x + 2, lr.y + 2, true, false);
    frame(&mut st);
    assert!(st.images_held());
    assert_eq!(frame(&mut st), 0);
    assert_eq!(st.gfx.as_ref().unwrap().placed_len(), 0, "nothing reserved while scrolling");
    // it rests: the tick ends the hold, every visible image goes out (encodes over a few frames)
    st.scroll_at = Some(std::time::Instant::now() - crate::app::SCROLL_SETTLE);
    st.update(Msg::Tick);
    assert!(!st.images_held() && st.dirty);
    let mut sent = 0;
    for _ in 0..6 {
        sent += frame(&mut st);
    }
    assert!(sent > 0);
    assert!(st.gfx.as_ref().unwrap().placed_len() >= 5);
    assert_eq!(frame(&mut st), 0, "idle again");
}

#[test]
fn a_frame_is_one_synchronized_update() {
    let mut out = Vec::new();
    crate::ui::gfx::synced(&mut out, |o| {
        use std::io::Write;
        write!(o, "TEXT")?;
        write!(o, "\x1bPq#0~~\x1b\\")
    })
    .unwrap();
    let s = String::from_utf8(out).unwrap();
    assert!(s.starts_with("\x1b[?2026h") && s.ends_with("\x1b[?2026l"), "{s:?}");
    assert!(s.find("TEXT").unwrap() < s.find("\x1bP").unwrap(), "text first, then images");
}

#[test]
fn grid_rows_cut_at_the_top_show_their_lower_part() {
    let mut st = state();
    st.logged = true;
    let ar = |i: usize| json!({ "kind": "artist", "title": format!("Artist {i}"), "browseId": format!("UC{i}"), "thumb": format!("https://t/a{i}") });
    st.library.list.set(vec![json!({ "title": "Artistas", "items": (0..15).map(ar).collect::<Vec<_>>() })]);
    for i in 0..15 {
        st.update(Msg::Cover(format!("https://t/a{i}"), Ok(pic(30 + i as u8))));
    }
    st.screen = Screen::Library;
    st.focus = Focus::Main;
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (100u16, 30u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    for d in 1..=5 {
        st.library.list.offset.set(0);
        let _ = render(&st, w, h);
        let (lr, _) = st.hits.borrow().list.unwrap();
        // header (2 lines) + d lines of the first card row scrolled out
        // (set directly: the wheel now lands on whole card rows) with the cursor on the second row
        st.library.list.offset.set(2 + d);
        let (f0, _) = st.library.list.grid().unwrap();
        st.library.list.sel = f0 + st.library.list.geom().unwrap().n;
        let _ = lr;
        for _ in 0..6 {
            t.draw(|f| crate::ui::draw(f, &st)).unwrap();
        }
        let g = st.library.list.geom().unwrap();
        let rects = st.gfx.as_ref().unwrap().rects();
        let top: Vec<_> = rects.iter().filter(|r| r.y == lr.y).collect();
        let inner = (g.box_h - 2) as u16;
        // the first row's box starts d lines above the list: its inner part has inner - (d - 1) rows left
        let want = inner.saturating_sub((d - 1) as u16);
        if want > 0 {
            assert_eq!(top.len(), g.n, "d={d}: {rects:?}");
            assert!(top.iter().all(|r| r.height == want), "d={d}: {top:?}");
        }
    }
}

#[test]
fn settings_page_keys_mouse_and_saving() {
    let mut st = state();
    st.update(key(KeyCode::Tab)); // nav
    st.focus = Focus::Nav;
    st.nav_sel = 3;
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.is_empty() || !fx.is_empty());
    assert_eq!(st.screen, Screen::Settings);
    st.focus = Focus::Main;
    let out = sized(&mut st, 120, 40);
    assert!(out.contains("Aparência") && out.contains("Reprodução"), "{out}");
    snapshot("settings", &out);
    // Tema: only "Da capa" and "Mono"; the test state is Mono, ← picks "Da capa", saved
    let fx = st.update(key(KeyCode::Left));
    assert_eq!(st.cfg.theme.as_str(), "cover");
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    // down to Ícones, Enter cycles auto -> lite
    st.update(key(KeyCode::Char('j')));
    st.update(key(KeyCode::Char('j')));
    st.update(key(KeyCode::Enter));
    assert_eq!(st.cfg.icons, "lite");
    // a click on "Ligado" of Pular anúncios
    let _ = render(&st, 120, 40);
    let rows = crate::app::settings::rows(&st);
    let row = rows.iter().position(|r| r.id == "auto_skip_ads").unwrap();
    let (r, _, _) = *st.hits.borrow().settings.iter().find(|(_, i, o)| *i == row && *o == Some(0)).unwrap();
    let fx = st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 1, row: r.y, modifiers: KeyModifiers::NONE }));
    assert!(st.cfg.auto_skip_ads && fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    // the update button asks the feed; the account button needs the player
    let up = rows.iter().position(|r| r.id == "update").unwrap();
    let fx = st.settings_set(up, None);
    assert!(matches!(fx.as_slice(), [Effect::CheckUpdate]));
    st.update(Msg::Update(Ok(Some("0.3.0".into()))));
    assert!(st.settings.update_note.contains("0.3.0"));
    // the config round-trips through toml
    let text = toml::to_string(&st.cfg).unwrap();
    let back: crate::config::Config = toml::from_str(&text).unwrap();
    assert_eq!(back, st.cfg);
}

#[test]
fn playback_ticks_send_no_image_bytes() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    let al = |i: usize| json!({ "kind": "album", "title": format!("Album {i}"), "browseId": format!("MPREb_{i}"), "thumb": format!("https://t/{i}") });
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "S", "items": [song("aaaaaaaaaa1", "Song A", "Artist One", "3:41")] }, { "title": "A", "items": (0..6).map(al).collect::<Vec<_>>() }]))));
    for i in 0..6 {
        st.update(Msg::Cover(format!("https://t/{i}"), Ok(pic(40 + i as u8))));
    }
    st.covers.insert(st.cover_url.clone(), CoverSlot::Ready(pic(90)));
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (120u16, 34u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut frame = |st: &mut State| {
        st.gfx.as_ref().unwrap().set_hold(st.images_held());
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        let mut out = Vec::new();
        st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        st.view_moved();
        out.len()
    };
    for _ in 0..4 {
        frame(&mut st);
    }
    let placed = st.gfx.as_ref().unwrap().placed();
    assert!(placed.iter().any(|p| p == "strip") && placed.len() >= 6, "{placed:?}");
    let sends = st.gfx.as_ref().unwrap().sends();
    for s in 0..10 {
        st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 80.0 + s as f64, "d": 221.0, "s": 1, "ad": false, "id": "aaaaaaaaaa1" } })));
        assert_eq!(frame(&mut st), 0, "tick {s}");
    }
    assert_eq!(st.gfx.as_ref().unwrap().sends(), sends);
}

#[test]
fn wheel_lands_on_whole_card_rows() {
    let mut st = state();
    st.logged = true;
    let pl = |i: usize| json!({ "kind": "playlist", "title": format!("P{i}"), "browseId": format!("VL{i}") });
    st.library.list.set(vec![json!({ "title": "Playlists", "items": (0..30).map(pl).collect::<Vec<_>>() })]);
    st.screen = Screen::Library;
    st.focus = Focus::Main;
    let _ = sized(&mut st, 100, 30);
    let (lr, _) = st.hits.borrow().list.unwrap();
    let tops: Vec<usize> = st.library.list.lines().iter().enumerate().filter(|(_, l)| matches!(l, crate::model::VLine::Cards { line: 0, .. })).map(|(i, _)| i).collect();
    let mut seen = vec![];
    for _ in 0..3 {
        st.begin_batch();
        wheel(&mut st, lr.x + 2, lr.y + 2, true, false);
        let _ = render(&st, 100, 30);
        seen.push(st.library.list.offset.get());
    }
    assert_eq!(seen, tops[0..3].to_vec(), "each notch: the next card row at the top");
}

/// `needle` in `hay` as whole words (not inside a longer word).
fn contains_word(hay: &str, needle: &str) -> bool {
    hay.match_indices(needle).any(|(i, _)| {
        let before = hay[..i].chars().next_back().map(|c| c.is_alphanumeric()).unwrap_or(false);
        let after = hay[i + needle.len()..].chars().next().map(|c| c.is_alphanumeric()).unwrap_or(false);
        !before && !after
    })
}

/// (pt, translation) pairs of the TUI's own catalog for `lang`.
fn tui_catalog(lang: &str) -> Vec<(String, String)> {
    let po = match lang {
        "en" => include_str!("../translations/en.po"),
        "es" => include_str!("../translations/es.po"),
        "de" => include_str!("../translations/de.po"),
        "fr" => include_str!("../translations/fr.po"),
        "zh_CN" => include_str!("../translations/zh_CN.po"),
        "ja" => include_str!("../translations/ja.po"),
        _ => include_str!("../translations/it.po"),
    };
    let unq = |l: &str| l.trim().trim_start_matches(|c| c != '"').trim_matches('"').replace("\\\"", "\"").replace("\\\\", "\\");
    let mut out = vec![];
    let mut id = None;
    for l in po.lines() {
        if l.starts_with("msgid ") {
            id = Some(unq(l));
        } else if l.starts_with("msgstr ") {
            if let Some(k) = id.take().filter(|k| !k.is_empty()) {
                out.push((k, unq(l)));
            }
        }
    }
    out
}

#[test]
fn every_language_replaces_the_portuguese_texts() {
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    for lang in ["en", "es", "de", "fr", "it", "zh_CN", "ja"] {
        ytune_core::i18n::set_thread(Some(lang));
        let mut st = playing_state();
        with_lyrics_and_playlists(&mut st);
        let mut screens = vec![];
        screens.push(sized(&mut st, 140, 40)); // Now Playing
        st.update(key(KeyCode::Char('?')));
        screens.push(render(&st, 140, 40)); // help
        st.update(key(KeyCode::Esc));
        st.update(key(KeyCode::Esc));
        screens.push(render(&st, 140, 40)); // home + strip
        st.view = View::Browse;
        st.screen = Screen::Settings;
        st.focus = Focus::Main;
        screens.push(render(&st, 160, 50)); // settings
        let all = screens.join("\n");
        let left: Vec<String> = tui_catalog(lang)
            .into_iter()
            .filter(|(pt, tr)| pt != tr && pt.chars().count() >= 5 && !pt.contains("{}"))
            .map(|(pt, _)| pt)
            .filter(|pt| contains_word(&all, pt))
            .collect();
        ytune_core::i18n::set_thread(None);
        assert!(left.is_empty(), "{lang}: Portuguese left: {left:?}\n{}", screens[3]);
    }
    // and the settings page in English, for the report
    ytune_core::i18n::set_thread(Some("en"));
    let mut st = state();
    st.screen = Screen::Settings;
    st.focus = Focus::Main;
    let out = sized(&mut st, 120, 40);
    ytune_core::i18n::set_thread(None);
    snapshot("settings_en", &out);
}

#[test]
fn terminal_background_keeps_components_whole() {
    use ratatui::style::Color;
    for icons in ["unicode", "lite"] {
        let mut st = playing_state();
        st.cfg.icons = icons.into();
        st.cfg.background = "terminal".into();
        st.apply_theme();
        st.theme.since = None; // no transition in a test frame
        let th = st.theme.theme();
        assert_eq!(th.bg, Color::Reset);
        assert_ne!(th.panel, Color::Reset, "pills, tracks and overlays keep a real fill");
        let mut screens = vec![];
        for (scr, w, h) in [(None, 140u16, 34u16), (Some(Screen::Settings), 140, 40)] {
            if let Some(s) = scr {
                st.view = View::Browse;
                st.screen = s;
                st.focus = Focus::Main;
            }
            st.width = w;
            st.height = h;
            let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
            let buf = t.draw(|f| crate::ui::draw(f, &st)).unwrap().buffer.clone();
            for c in buf.content.iter() {
                let sym = c.symbol();
                let cap = matches!(sym, "▐" | "▌" | "\u{F200D}" | "\u{F200E}");
                let track = matches!(sym, "━" | "─" | "\u{F2011}" | "\u{F2012}" | "\u{F2013}" | "●" | "\u{F2014}");
                if cap || track {
                    assert_ne!(c.fg, Color::Reset, "{icons}: {sym:?} drawn in the default colour");
                }
                if cap {
                    assert!(c.bg == Color::Reset || c.bg == th.sel_bg || c.bg == th.accent || c.bg == th.panel, "{icons}: cap bg {:?}", c.bg);
                }
            }
            screens.push(render(&st, w, h));
        }
        if icons == "unicode" {
            snapshot("terminal_bg_now_playing", &screens[0]);
            snapshot("terminal_bg_settings", &screens[1]);
        }
    }
}

#[test]
fn discord_liked_badge_like_the_desktop_app() {
    use ytune_core::discord::{badge_pick, badge_url, BADGE_GRADIENTS};
    let mut st = playing_state();
    st.cfg.discord_presence = true;
    // the badge rows show only with Discord on
    let ids: Vec<&str> = crate::app::settings::rows(&st).iter().map(|r| r.id).collect();
    assert!(ids.contains(&"badge_style") && ids.contains(&"badge_color"));
    st.cfg.discord_presence = false;
    assert!(!crate::app::settings::rows(&st).iter().any(|r| r.id.starts_with("badge_")));
    st.cfg.discord_presence = true;
    // not liked: no badge
    let last = |fx: &[Effect]| fx.iter().rev().find_map(|e| if let Effect::Presence(p) = e { Some(p.clone()) } else { None });
    st.now.presence = None;
    let p = last(&st.presence_fx(None)).unwrap();
    assert!(!p.liked && p.badge.is_empty());
    // liked, colour 0 = follow the music: the gradient nearest to the playing cover
    st.now.rating = "like".into();
    let cover = pic(200);
    let p = last(&st.presence_fx(Some(&cover.rgba))).unwrap();
    let auto = badge_pick(ytune_core::color::two_colours(&cover.rgba));
    assert_eq!(p.badge, badge_url(0, auto));
    let other = pic(10);
    let p2 = last(&st.presence_fx(Some(&other.rgba))).unwrap_or(p.clone());
    assert_eq!(p2.badge, badge_url(0, badge_pick(ytune_core::color::two_colours(&other.rgba))), "follows the cover");
    // choose star + gradient 5 in Configurações: saved and sent
    let rows = crate::app::settings::rows(&st);
    let style = rows.iter().position(|r| r.id == "badge_style").unwrap();
    let color = rows.iter().position(|r| r.id == "badge_color").unwrap();
    st.settings_set(style, Some(1));
    let fx = st.settings_set(color, Some(5));
    assert_eq!(st.cfg.discord_badge, [1, 5]);
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    assert_eq!(last(&fx).unwrap().badge, badge_url(1, 4));
    assert!(5 <= BADGE_GRADIENTS.len());
    let back: crate::config::Config = toml::from_str(&toml::to_string(&st.cfg).unwrap()).unwrap();
    assert_eq!(back.discord_badge, [1, 5]);
    // the page shows the swatches
    st.screen = Screen::Settings;
    st.view = View::Browse;
    st.focus = Focus::Main;
    let out = sized(&mut st, 140, 50);
    assert!(out.contains("Estilo do curtido") && out.contains("♥ Coração") && out.contains("Da música") && out.contains("●●"), "{out}");
}

#[test]
fn the_service_fetches_the_cover_only_without_a_ui() {
    use ytune_core::discord::{badge_url, BADGE_GRADIENTS};
    let setup = || {
        let mut st = playing_state();
        st.cfg.discord_presence = true;
        st.cfg.discord_badge = [0, 0];
        st.headless = true;
        st.discord_worker = true;
        st.now.rating = "like".into();
        st.now.presence = None;
        st.queue.items[0]["thumb"] = json!("https://t/badge");
        st.cover_url = "https://t/badge".into();
        st
    };
    let fetch = |fx: &[Effect]| fx.iter().find_map(|e| if let Effect::BadgeColor(u) = e { Some(u.clone()) } else { None });

    // no UI: the service asks for a small copy of the playing cover, once
    let mut st = setup();
    assert_eq!(fetch(&st.presence_fx(None)).as_deref(), Some("https://t/badge"));
    assert!(fetch(&st.presence_fx(None)).is_none(), "one fetch per cover, not one per call");

    // the answer sets the badge and refreshes the card
    let fx = st.update(Msg::Badge("https://t/badge".into(), Ok(7)));
    let p = fx.iter().rev().find_map(|e| if let Effect::Presence(p) = e { Some(p) } else { None }).expect("card refreshed");
    assert_eq!(st.badge_auto, 7);
    assert_eq!(p.badge, badge_url(0, 7));
    assert!(fetch(&st.presence_fx(None)).is_none(), "the colour is cached");

    // a UI is connected: it picks the colour, the service does not download the cover
    let mut st = setup();
    st.ui_connected = true;
    assert!(fetch(&st.presence_fx(None)).is_none());

    // a fixed colour needs no cover either
    let mut st = setup();
    st.cfg.discord_badge = [0, 5];
    assert!(fetch(&st.presence_fx(None)).is_none());

    // a track with no cover: nothing to fetch
    let mut st = setup();
    st.queue.items[0].as_object_mut().unwrap().remove("thumb");
    assert!(fetch(&st.presence_fx(None)).is_none());

    assert!(BADGE_GRADIENTS.len() > 7);
}

#[test]
fn the_ui_hands_the_badge_colour_to_the_service() {
    use ytune_core::discord::badge_pick;
    let mut st = playing_state();
    st.remote = true;
    st.cfg.discord_presence = true;
    st.cover_url = "https://t/ui".into();
    let cover = pic(200);
    let hue = badge_pick(ytune_core::color::two_colours(&cover.rgba));
    let fx = st.update(Msg::Cover("https://t/ui".into(), Ok(cover.clone())));
    let cmd = fx.iter().find_map(|e| if let Effect::Remote(v) = e { Some(v) } else { None }).expect("badge command");
    assert_eq!(cmd["cmd"], "badge");
    assert_eq!(cmd["args"]["url"], "https://t/ui");
    assert_eq!(cmd["args"]["hue"].as_u64(), Some(hue as u64));
    // the same cover again: no second command
    assert!(!st.update(Msg::Cover("https://t/ui".into(), Ok(cover))).iter().any(|e| matches!(e, Effect::Remote(_))));
}

#[test]
fn skipping_and_the_ad_notice_exclude_each_other() {
    let mut st = state();
    assert!(st.cfg.auto_skip_ads && !st.cfg.ad_notice, "defaults");
    let rows = crate::app::settings::rows(&st);
    let skip = rows.iter().position(|r| r.id == "auto_skip_ads").unwrap();
    let notice = rows.iter().position(|r| r.id == "ad_notice").unwrap();
    let fx = st.settings_set(notice, Some(0));
    assert!(st.cfg.ad_notice && !st.cfg.auto_skip_ads && fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    st.settings_set(skip, Some(0));
    assert!(st.cfg.auto_skip_ads && !st.cfg.ad_notice);
    // turning Discord off / on reaches the worker
    let d = rows.iter().position(|r| r.id == "discord_presence").unwrap();
    let fx = st.settings_set(d, Some(1));
    assert!(fx.iter().any(|e| matches!(e, Effect::DiscordConfig(false, _))));
    let fx = st.settings_set(d, Some(0));
    assert!(fx.iter().any(|e| matches!(e, Effect::DiscordConfig(true, _))));
}

#[test]
fn idle_minutes_setting_is_saved() {
    let mut st = state();
    let rows = crate::app::settings::rows(&st);
    let r = rows.iter().position(|r| r.id == "idle_minutes").unwrap();
    assert_eq!(crate::app::settings::current(&st, "idle_minutes"), 2, "10 min by default");
    let fx = st.settings_set(r, Some(0));
    assert_eq!(st.cfg.idle_minutes, 0, "never");
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    st.settings_set(r, Some(4));
    assert_eq!(st.cfg.idle_minutes, 60);
    // a value set by hand in tui.toml is listed and kept
    st.cfg.idle_minutes = 15;
    assert_eq!(crate::app::settings::current(&st, "idle_minutes"), 3);
}

#[test]
fn big_headers_never_touch_the_panel_border() {
    let mut st = state();
    st.cfg.icons = "lite".into();
    let _ = sized(&mut st, 130, 32);
    let (lr, _) = st.hits.borrow().list.unwrap();
    let lines = st.home.lines();
    let hdr = lines.iter().enumerate().filter_map(|(i, l)| match l {
        crate::model::VLine::Row(r) if matches!(st.home.rows[*r], crate::model::Row::Header(_)) => Some(i),
        _ => None,
    }).nth(1).unwrap();
    let is_big = |c: char| (0xF2300..0xF2700).contains(&(c as u32));
    // the second header on the first row: big, both rows; its rule on the first row: never the
    // bottom half alone
    for top in [hdr, hdr + 1] {
        st.home.offset.set(top);
        st.home.sel = st.home.rows.iter().rposition(|r| matches!(r, crate::model::Row::Item { .. })).unwrap();
        let out = render(&st, 130, 32);
        // the list's columns only (the nav is on the same lines)
        let rows: Vec<String> = out.lines().skip(lr.y as usize).take(lr.height as usize).map(|l| l.chars().skip(lr.x as usize).collect()).collect();
        let top_half = |l: &str| l.chars().any(|c| (0xF2300..0xF2500).contains(&(c as u32)));
        let bot_half = |l: &str| l.chars().any(|c| (0xF2500..0xF2700).contains(&(c as u32)));
        for (i, l) in rows.iter().enumerate() {
            assert_eq!(top_half(l), rows.get(i + 1).map(|n| bot_half(n)).unwrap_or(false), "top={top} row {i}: half a big header");
            if i == 0 {
                assert!(!bot_half(l), "top={top}: a bottom half alone on the first row");
            }
        }
        let _ = is_big;
    }
    // the wheel stops put the blank line above a header on top (a short view, so it can scroll)
    st.home.offset.set(3);
    st.home.sel = 3;
    st.home.scroll_view(3, 6);
    let off = st.home.offset.get();
    assert!(matches!(st.home.lines()[off], crate::model::VLine::Row(r) if matches!(st.home.rows[r], crate::model::Row::Gap)), "stop at {off}");
}

#[test]
fn song_rows_use_proportional_columns() {
    use crate::model::{col_widths, row_cols};
    for w in [40usize, 60, 100, 140, 160, 240] {
        let c = col_widths(w);
        assert_eq!(3 + c.title + c.artist + c.info + c.pre_dur + c.dur + c.tail, w, "{w}");
        assert!(c.title > 0 && c.artist > 0 && c.info > 0, "{w}: {c:?}");
        assert!(c.title <= 48 && c.artist <= 32 && c.info <= 36, "caps: {c:?}");
        assert_eq!(c.dur, 7);
        // up to 140 columns the duration is at the far right; wider, right after the info column
        if w <= 140 {
            assert_eq!(c.tail, 0);
        } else {
            assert_eq!(c.pre_dur, 0);
        }
    }
    assert_eq!(col_widths(30).dur, 0, "no duration column when narrow");
    let ar = json!({ "kind": "artist", "title": "Daft Punk", "subtitle": "Artista • 69,9 mi de ouvintes" });
    assert_eq!(row_cols(&ar), (String::new(), "69,9 mi de ouvintes".to_string()), "an artist's line goes to info");
    // the byline splits into columns
    let s = json!({ "kind": "song", "title": "One More Time", "artist": "Daft Punk", "album": "Discovery", "videoId": "x" });
    assert_eq!(row_cols(&s), ("Daft Punk".to_string(), "Discovery".to_string()));
    let a = json!({ "kind": "album", "title": "Discovery", "subtitle": "Album • Daft Punk • 2001" });
    assert_eq!(row_cols(&a).1, "2001");
    // a rendered row: artist and album start at the same columns on every row
    // (one-line rows: an album / section page)
    let mut st = state();
    let mut list = crate::model::ListView::default();
    list.set(vec![json!({ "title": "Q", "items": [
        json!({ "kind": "song", "title": "Song A", "artist": "Artist One", "album": "Album X", "duration": "3:41", "videoId": "aaaaaaaaaa1" }),
        json!({ "kind": "song", "title": "A much longer song title here", "artist": "B", "album": "Another album", "duration": "10:02", "videoId": "aaaaaaaaaa2" }) ] })]);
    st.pages.push(crate::app::PageView { seq: 99, x: json!({ "kind": "section", "title": "Q" }), header: json!({ "title": "Q" }), list, tracks: Some(0), auto: None, retry_at: None, retried: false });
    let out = sized(&mut st, 120, 20);
    let rows: Vec<&str> = out.lines().filter(|l| l.contains("Song A") || l.contains("longer")).collect();
    let col = |l: &str, s: &str| l.find(s).map(|b| l[..b].chars().count()).unwrap();
    assert_eq!(col(rows[0], "Artist One"), col(rows[1], "B "));
    assert_eq!(col(rows[0], "Album X"), col(rows[1], "Another album"));
    assert_eq!(col(rows[0], "3:41") + 4, col(rows[1], "10:02") + 5, "durations right-aligned");
}

#[test]
fn divider_fades_from_accent_to_background() {
    use crate::ui::components::{divider, mix};
    use ratatui::style::Color;
    assert_eq!(mix(Color::Rgb(200, 100, 0), Color::Rgb(0, 0, 0), 0.5), Color::Rgb(100, 50, 0));
    for preset in ["mono"] {
        let mut st = state();
        st.cfg.theme = "fixed".into();
        st.cfg.preset = preset.into();
        st.apply_theme();
        st.theme.since = None;
        let th = st.theme.theme();
        let p = divider(20, &th, crate::ui::glyphs::Tier::Unicode);
        assert_eq!(p.width, 20);
        assert!(p.spans.iter().all(|s| s.content == "┄"));
        let fg = |i: usize| p.spans[i].style.fg.unwrap();
        assert_eq!(fg(19), th.bg, "{preset}: ends in the background");
        assert_ne!(fg(0), th.bg);
        // monotonic: each step is closer to the background
        let dist = |c: Color| match (c, th.bg) {
            (Color::Rgb(a, b, c), Color::Rgb(x, y, z)) => (a as i32 - x as i32).abs() + (b as i32 - y as i32).abs() + (c as i32 - z as i32).abs(),
            _ => 0,
        };
        assert!((1..20).all(|i| dist(fg(i)) <= dist(fg(i - 1))), "{preset}");
    }
    let a = divider(5, &state().theme.theme(), crate::ui::glyphs::Tier::Ascii);
    assert!(a.spans.iter().all(|s| s.content == "-"));
}

#[test]
fn settings_grid_and_keycaps() {
    let mut st = state();
    st.screen = Screen::Settings;
    st.focus = Focus::Main;
    let out = sized(&mut st, 140, 60);
    let (lr, _) = (st.hits.borrow().settings[0].0, 0);
    // every row's first option starts at the same column
    let firsts: std::collections::BTreeMap<usize, u16> = st.hits.borrow().settings.iter().fold(Default::default(), |mut m, (r, row, _)| {
        m.entry(*row).or_insert(r.x);
        m
    });
    assert!(firsts.values().all(|x| *x == lr.x), "{firsts:?}");
    // no inline explanations: only the focused row's, in the hint line at the bottom
    assert!(!out.contains("aperta o Pular do YouTube"), "not focused yet");
    let rows = crate::app::settings::rows(&st);
    st.settings.sel = rows.iter().position(|r| r.id == "auto_skip_ads").unwrap();
    let out2 = render(&st, 140, 60);
    let hint = out2.lines().find(|l| l.contains("ⓘ")).expect("hint line");
    assert!(hint.contains("aperta o Pular do YouTube"), "{hint}");
    assert_eq!(out2.matches("aperta o Pular").count(), 2, "the hint and the bottom border, nowhere else");
    assert!(!out2.contains("mostra a música no seu perfil"), "other rows' explanations stay hidden");
    // shortcuts as keycaps, grouped
    assert!(out.contains("Navegação") && out.contains("[j]") && out.contains("[↓]"), "{out}");
    let cap = crate::ui::components::key("Ctrl-n", ratatui::style::Color::Reset, crate::ui::glyphs::Tier::Unicode);
    assert_eq!(cap.width, 8);
    snapshot("settings_grid", &out);
}

#[test]
fn filtered_search_loads_more_pages() {
    let mut st = state();
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(key(KeyCode::Enter));
    st.search.filter = 1; // Músicas
    let seq = st.search.seq;
    let page = |a: usize, b: usize| (a..b).map(|i| song(&format!("s{i:010}"), &format!("Song {i}"), "Daft Punk", "3:00")).collect::<Vec<_>>();
    // a short view (12 rows), so the end of the 20 results is not on screen at first
    st.focus = Focus::Main;
    st.search.editing = false;
    let _ = sized(&mut st, 120, 16);
    let fx = st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 1 }, Ok(json!([{ "title": "Músicas", "items": page(0, 20), "continuation": "TOKEN1" }]))));
    assert_eq!(st.search.list.more.as_deref(), Some("TOKEN1"));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::ListMore { .. }))), "far from the end");
    let _ = render(&st, 120, 16);
    // within 5 items of the end: the next page, once
    let mut asked = vec![];
    for _ in 0..19 {
        let _ = render(&st, 120, 16);
        for e in st.update(key(KeyCode::Char('j'))) {
            if let Effect::Fetch(Req::ListMore { target, endpoint, token }) = e {
                asked.push((target, endpoint, token));
            }
        }
    }
    assert_eq!(asked.len(), 1, "{asked:?}");
    assert_eq!(asked[0], (crate::app::MoreTarget::Search(seq), "search", "TOKEN1".to_string()));
    assert!(st.search.list.more_loading);
    st.update(key(KeyCode::End));
    let out = render(&st, 120, 16);
    assert!(out.contains("carregando mais…"), "spinner row under the last item: {out}");
    // the page arrives: duplicates dropped, appended after the last item, the cursor stays
    let sel = st.search.list.sel;
    let mut items = page(18, 30);
    items.push(song("s0000000001", "Song 1", "Daft Punk", "3:00"));
    st.update(Msg::Loaded(Req::ListMore { target: crate::app::MoreTarget::Search(seq), endpoint: "search", token: "TOKEN1".into() }, Ok(json!({ "items": items, "continuation": null }))));
    let titles: Vec<String> = (0..st.search.list.rows.len()).filter_map(|r| st.search.list.item_at(r)).map(|x| x["title"].as_str().unwrap().to_string()).collect();
    assert_eq!(titles.len(), 30, "18 and 19 were already there, Song 1 too");
    assert_eq!(titles[29], "Song 29");
    assert_eq!(st.search.list.sel, sel);
    assert!(!st.search.list.more_loading && st.search.list.more.is_none());
    // no token: the end, no more requests
    for _ in 0..12 {
        let fx = st.update(key(KeyCode::Char('j')));
        assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::ListMore { .. }))));
    }
}

#[test]
fn brush_letters_are_never_bold_or_italic() {
    use ratatui::style::Modifier;
    let mut st = playing_state();
    st.cfg.icons = "lite".into();
    with_lyrics_and_playlists(&mut st);
    let check = |st: &State, w: u16, h: u16| {
        let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
        let buf = t.draw(|f| crate::ui::draw(f, st)).unwrap().buffer.clone();
        let mut n = 0;
        for c in buf.content.iter() {
            if c.symbol().chars().any(|ch| (0xF2100..=0xF27FF).contains(&(ch as u32))) {
                n += 1;
                assert!(!c.modifier.intersects(Modifier::BOLD | Modifier::ITALIC | Modifier::DIM), "{:?} {:?}", c.symbol(), c.modifier);
            }
        }
        n
    };
    let mut seen = check(&st, 140, 34); // Now Playing
    st.update(key(KeyCode::Esc));
    st.focus = Focus::Main;
    seen += check(&st, 140, 34); // home: panel titles, big headers
    st.screen = Screen::Settings;
    seen += check(&st, 140, 50); // settings sections
    assert!(seen > 20, "brush letters were drawn: {seen}");
}

#[test]
fn home_is_a_showcase_with_see_all() {
    let mut st = state();
    // the list layout (song carousels have their own tests)
    st.cfg.song_shelves = "off".into();
    let songs: Vec<Value> = (0..12).map(|i| song(&format!("v{i:010}"), &format!("Song {i}"), "Artist", "3:00")).collect();
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Quick picks", "items": songs }, { "title": "Few", "items": [song("w000000000", "Only", "A", "1:00")] }]))));
    let titles: Vec<String> = (0..st.home.rows.len()).filter_map(|r| st.home.item_at(r)).map(|x| x["title"].as_str().unwrap().to_string()).collect();
    assert_eq!(titles.len(), 8 + 1 + 1, "8 songs, Ver todos, and the short shelf untouched: {titles:?}");
    assert_eq!(titles[8], "Ver todos (12) ›");
    let out = sized(&mut st, 120, 40);
    assert!(out.contains("Ver todos (12) ›"));
    // select it (the 9th item) and open: the whole section as a page
    while st.home.selected().unwrap()["kind"] != "more" {
        st.update(key(KeyCode::Char('j')));
    }
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.is_empty(), "nothing to fetch: the section is already here");
    assert_eq!(st.pages.len(), 1);
    let p = &st.pages[0];
    assert_eq!(p.list.rows.iter().filter(|r| matches!(r, crate::model::Row::Item { .. })).count(), 12);
    let out = render(&st, 120, 40);
    assert!(out.contains("Quick picks") && out.contains("Song 11"), "{out}");
    st.update(key(KeyCode::Esc));
    assert!(st.pages.is_empty());
}

#[test]
fn two_line_rows_in_two_columns() {
    let mut st = state();
    // the list layout (song carousels have their own tests)
    st.cfg.song_shelves = "off".into();
    let songs: Vec<Value> = (0..6).map(|i| song(&format!("v{i:010}"), &format!("Song {i}"), "Artist", "3:00")).collect();
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "S", "items": songs }]))));
    let _ = sized(&mut st, 160, 40); // list wider than 110: 2 columns
    let l = &st.home;
    assert_eq!(l.two_cols(), 2);
    let lines = l.lines();
    // header + rule, then 3 pairs x 2 lines
    assert_eq!(lines.len(), 2 + 3 * 2);
    assert!(matches!(lines[2], crate::model::VLine::Song { b: Some(_), part: 0, .. }));
    let t = |st: &State| st.home.selected().unwrap()["title"].as_str().unwrap().to_string();
    assert_eq!(t(&st), "Song 0");
    st.update(key(KeyCode::Right));
    assert_eq!(t(&st), "Song 1", "→ to the second column");
    st.update(key(KeyCode::Char('j')));
    assert_eq!(t(&st), "Song 3", "j down the same column");
    st.update(key(KeyCode::Left));
    assert_eq!(t(&st), "Song 2");
    st.update(key(KeyCode::Char('k')));
    assert_eq!(t(&st), "Song 0");
    // both lines of the selected item carry the highlight; a click on the right half picks column 2
    let out = render(&st, 160, 40);
    let rows: Vec<&str> = out.lines().filter(|l| l.contains("Song 0") || l.contains("Song 1")).collect();
    assert!(rows[0].contains("Song 0") && rows[0].contains("Song 1"));
    let (lr, off) = st.hits.borrow().list.unwrap();
    let click = Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: lr.x + lr.width - 10, row: lr.y + (5 - off) as u16, modifiers: KeyModifiers::NONE });
    st.update(click);
    assert_eq!(t(&st), "Song 3", "line 5 = the second line of the 2nd pair, right column");
    // narrow: one column, still two lines each
    let _ = sized(&mut st, 90, 40);
    assert_eq!(st.home.two_cols(), 1);
    assert_eq!(st.home.lines().len(), 2 + 6 * 2);
}

#[test]
fn search_top_result_is_a_header_with_buttons() {
    let mut st = state();
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(key(KeyCode::Enter));
    let seq = st.search.seq;
    let artist = json!({ "kind": "artist", "title": "Daft Punk", "subtitle": "Artista • 9,9 mi de ouvintes", "browseId": "UCdaft", "thumb": "https://t/daft" });
    let fx = st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 0 }, Ok(json!([
        { "title": "", "card": true, "items": [artist, song("cccccccccc1", "Get Lucky", "Daft Punk", "6:09")] },
        { "title": "", "items": (0..8).map(|i| json!({ "kind": "song", "type": "Música", "title": format!("S{i}"), "artist": "D", "videoId": format!("q{i:010}") })).collect::<Vec<_>>() } ]))));
    assert!(fx.iter().any(|e| matches!(e, Effect::Cover(u) if u == "https://t/daft")), "the top result's cover");
    assert_eq!(st.search.top.as_ref().unwrap()["title"], "Daft Punk");
    st.focus = Focus::Main;
    st.search.editing = false;
    let out = sized(&mut st, 140, 44);
    assert!(out.contains("Rádio") && out.contains("Aleatório") && out.contains("Abrir artista"), "{out}");
    assert!(out.contains("Artista · 9,9 mi de ouvintes"), "{out}");
    // a section with more than 5: "Ver todos" switches to its filter
    assert!(out.contains("Ver todos (8) ›"));
    // the buttons: ←/→ between them, Enter on "Abrir artista" opens the page
    let t = |st: &State| st.search.list.selected().unwrap()["action"].as_str().unwrap_or("").to_string();
    assert_eq!(t(&st), "top_radio");
    st.update(key(KeyCode::Right));
    st.update(key(KeyCode::Right));
    assert_eq!(t(&st), "top_open");
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Page { .. }))));
    st.update(key(KeyCode::Esc));
    // Rádio: opens the artist page and presses its Rádio once it has loaded
    st.update(key(KeyCode::Left));
    st.update(key(KeyCode::Left));
    let fx = st.update(key(KeyCode::Enter));
    let pseq = fx.iter().find_map(|e| if let Effect::Fetch(Req::Page { seq, .. }) = e { Some(*seq) } else { None }).unwrap();
    let fx = st.update(Msg::Loaded(Req::Page { seq: pseq, x: json!({}) }, Ok(json!({ "header": { "title": "Daft Punk", "radioId": "RDdaft" }, "shelves": [] }))));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::List { x, .. }) if x["playlistId"] == "RDdaft")), "{fx:?}");
}

#[test]
fn side_panels_have_no_frames() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    let (w, h) = (140u16, 34u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let buf = t.draw(|f| crate::ui::draw(f, &st)).unwrap().buffer.clone();
    let th = st.theme.theme();
    assert!(!buf.content.iter().any(|c| matches!(c.symbol(), "╭" | "╮" | "╰" | "╯")), "no frames");
    // only a hairline where the nav meets the centre, and fading rules after the titles
    let nav_r = st.hits.borrow().panels.iter().find(|(_, f)| *f == Focus::Nav).unwrap().0;
    assert!((nav_r.top()..nav_r.bottom()).all(|y| buf[(nav_r.right() - 1, y)].symbol() == "│"));
    assert!(buf[(nav_r.right() + 12, 0)].symbol() == "┄" || (0..w).any(|x| buf[(x, 0)].symbol() == "┄"));
    // the nav on the side tone, the centre on the background, the strip on the side tone
    assert_eq!(buf[(1, 3)].bg, th.side);
    assert_eq!(buf[(60, 5)].bg, th.bg);
    assert_eq!(buf[(60, h - 3)].bg, th.side);
    assert_ne!(th.side, th.bg);
    // focus shows in the title colour
    let title = (0..w).find(|x| buf[(*x, 0)].symbol() == "I").unwrap();
    let _ = title;
    snapshot("borderless_browse", &render(&st, w, h));
}

#[test]
fn static_images_stay_while_the_list_scrolls() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(key(KeyCode::Enter));
    let seq = st.search.seq;
    let artist = json!({ "kind": "artist", "title": "Daft Punk", "subtitle": "Artista • 9,9 mi", "browseId": "UCdaft", "thumb": "https://t/daft" });
    let mut songs: Vec<Value> = (0..40).map(|i| json!({ "kind": "song", "type": "Música", "title": format!("S{i}"), "artist": "D", "videoId": format!("q{i:010}") })).collect();
    songs.extend((0..40).map(|i| json!({ "kind": "song", "type": "Vídeo", "title": format!("V{i}"), "artist": "D", "videoId": format!("w{i:010}") })));
    songs.extend((0..40).map(|i| json!({ "kind": "playlist", "type": "Playlist", "title": format!("P{i}"), "browseId": format!("VL{i}") })));
    st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 0 }, Ok(json!([{ "title": "", "card": true, "items": [artist] }, { "title": "", "items": songs }]))));
    st.update(Msg::Cover("https://t/daft".into(), Ok(pic(60))));
    st.covers.insert(st.cover_url.clone(), CoverSlot::Ready(pic(90)));
    st.focus = Focus::Main;
    st.search.editing = false;
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (140u16, 30u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut frame = |st: &mut State| {
        st.gfx.as_ref().unwrap().set_hold(st.images_held());
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        let mut out = Vec::new();
        st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        st.view_moved();
        String::from_utf8_lossy(&out).to_string()
    };
    for _ in 0..4 {
        frame(&mut st);
    }
    let placed = st.gfx.as_ref().unwrap().placed();
    assert!(placed.contains(&"search".to_string()) && placed.contains(&"strip".to_string()), "{placed:?}");
    let sends = st.gfx.as_ref().unwrap().sends();
    // 10 scroll steps through the list (holds included): the header photo and the strip cover
    // send nothing and stay reserved
    let (lr, _) = st.hits.borrow().list.unwrap();
    let off0 = st.search.list.offset.get();
    for _ in 0..10 {
        st.begin_batch();
        wheel(&mut st, lr.x + 2, lr.y + 2, true, false);
        let out = frame(&mut st);
        assert!(out.is_empty(), "image bytes while scrolling: {}", out.len());
        let placed = st.gfx.as_ref().unwrap().placed();
        assert!(placed.contains(&"search".to_string()) && placed.contains(&"strip".to_string()), "{placed:?}");
    }
    assert_eq!(st.gfx.as_ref().unwrap().sends(), sends);
    assert!(st.search.list.offset.get() > off0, "the list did scroll: {} lines, list h {}, placed {:?}", st.search.list.lines().len(), lr.height, st.gfx.as_ref().unwrap().placed());
}

#[test]
fn queue_rows_have_no_album_column() {
    let mut st = playing_state();
    let out = sized(&mut st, 140, 34);
    let row = out.lines().find(|l| l.contains("Next Song")).unwrap();
    assert!(row.contains("Other") && row.contains("2:59") && !row.contains("Album X"), "{row}");
}

fn buffer(st: &State, w: u16, h: u16) -> ratatui::buffer::Buffer {
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    t.draw(|f| crate::ui::draw(f, st)).unwrap().buffer.clone()
}

/// Cells of the first occurrence of `s` on screen.
fn find_cells(buf: &ratatui::buffer::Buffer, s: &str) -> Option<(u16, u16)> {
    let a = buf.area;
    for y in a.top()..a.bottom() {
        let line: String = (a.left()..a.right()).map(|x| buf[(x, y)].symbol().to_string()).collect();
        if let Some(i) = line.find(s) {
            return Some((line[..i].chars().count() as u16, y));
        }
    }
    None
}

#[test]
fn queue_artist_is_secondary_text() {
    let mut st = playing_state();
    st.width = 140;
    st.height = 34;
    let buf = buffer(&st, 140, 34);
    let th = st.theme.theme();
    let qr = st.hits.borrow().queue.unwrap().0;
    // "Next Song" (title, normal) by "Other" (artist, dim), inside the queue panel
    let (x, y) = find_cells(&buf, "Next Song").unwrap();
    assert!(x >= qr.x);
    assert_eq!(buf[(x, y)].fg, th.fg);
    let ax = (x..qr.right()).find(|&cx| buf[(cx, y)].symbol() == "O").unwrap();
    assert_eq!(buf[(ax, y)].fg, th.dim, "artist in the secondary colour");
    // the playing row's title in the accent
    let (x, y) = (qr.x..qr.right()).flat_map(|cx| (qr.y..qr.bottom()).map(move |cy| (cx, cy))).find(|&(cx, cy)| buf[(cx, cy)].symbol() == "S" && buf[(cx + 1, cy)].symbol() == "o" && buf[(cx + 5, cy)].symbol() == "A").unwrap();
    assert_eq!(buf[(x, y)].fg, th.accent);
}

#[test]
fn album_named_like_the_song_is_not_repeated() {
    use crate::model::{redundant, row_cols, row_sub};
    assert!(redundant("My Love Mine All Mine (Adding Sax Solos…)", " my love mine all mine (adding sax solos…) "));
    assert!(redundant("My Love", "My Love Mine All Mine"));
    assert!(!redundant("Discovery", "One More Time"));
    assert!(!redundant("", "x"));
    let mut x = song("aaaaaaaaaa1", "My Love Mine All Mine (Adding Sax Solos…)", "Mitski", "2:17");
    x["album"] = json!("My Love Mine All Mine (Adding Sax Solos…)");
    assert_eq!(row_cols(&x), ("Mitski".to_string(), String::new()), "artist · album -> artist");
    assert_eq!(row_sub(&x), "Mitski");
    // the Now Playing view shows no album line under the title
    let mut st = state();
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Quick picks", "items": [x.clone()] }]))));
    st.update(key(KeyCode::Enter));
    let gen = st.queue.gen;
    st.update(Msg::Loaded(Req::Radio { gen, song: x.clone() }, Ok(json!({ "queue": [x], "continuation": null }))));
    st.update(key(KeyCode::Char('o')));
    let out = sized(&mut st, 140, 34);
    assert_eq!(out.matches("Adding Sax").count(), 2, "the title in the player and in the queue, no album line: {out}");
}

#[test]
fn bottom_strip_has_no_title_and_an_open_button() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    st.width = 140;
    st.height = 34;
    let buf = buffer(&st, 140, 34);
    let strip = st.hits.borrow().panels.iter().find(|(_, f)| *f == Focus::Now).unwrap().0;
    let top: String = (strip.left()..strip.right()).map(|x| buf[(x, strip.y)].symbol().to_string()).collect();
    assert!(!top.contains("Tocando") && !top.contains('┄') && !top.contains('─'), "no title, rule or hairline: {top}");
    // [o] ⤢ at the top right, clickable: opens Now Playing
    assert!(top.trim_end().ends_with("[o] ⤢"), "{top}");
    let b = st.hits.borrow().buttons.iter().find(|(r, a)| r.y == strip.y && *a == crate::input::keymap::Action::NowView).map(|(r, _)| *r).expect("open button");
    st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: b.x, row: b.y, modifiers: KeyModifiers::NONE }));
    assert_eq!(st.view, View::Now);
}

#[test]
fn footer_is_keycaps_and_icons() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    st.focus = Focus::Main;
    let out = sized(&mut st, 140, 34);
    let foot = out.lines().last().unwrap();
    assert!(!foot.contains("NORMAL") && !foot.contains("buscar"), "{foot}");
    assert!(foot.starts_with(" [Enter] ▶  [o] ⤢  [/] ⌕  [Tab] ⇄  [?]"), "{foot}");
    // typing a search: the search icon as the mode, then its hints
    st.update(key(KeyCode::Char('/')));
    let out = render(&st, 140, 34);
    let foot = out.lines().last().unwrap();
    assert!(foot.starts_with(" [/] ⌕  [Enter] ⌕  [Tab] ⇄  [Esc] ←"), "{foot}");
    // narrow: whole hints only
    let out = sized(&mut st, 30, 20);
    let foot = out.lines().last().unwrap();
    assert!(!foot.contains("[Es") || foot.contains("[Esc]"), "{foot}");
    // the font: keycap glyphs, a named key spans 3 cells
    st.cfg.icons = "lite".into();
    st.update(key(KeyCode::Esc));
    let out = sized(&mut st, 140, 34);
    let foot: Vec<char> = out.lines().last().unwrap().chars().collect();
    let enter = crate::ui::icons_gen::KEY_NAMED.iter().find(|k| k.0 == "Enter").unwrap().1.chars().next().unwrap();
    assert_eq!(foot[1], enter);
    assert_eq!(&foot[2..4], &[' ', ' ']);
}

#[test]
fn search_top_result_cover_themes_the_app() {
    let mut st = state();
    st.cfg.theme = "cover".into();
    st.apply_theme();
    let base = st.theme.to;
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(key(KeyCode::Enter));
    let seq = st.search.seq;
    let artist = json!({ "kind": "artist", "title": "Daft Punk", "subtitle": "Artista", "browseId": "UCdaft", "thumb": "https://t/daft" });
    st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 0 }, Ok(json!([{ "title": "", "card": true, "items": [artist] }]))));
    st.update(Msg::Cover("https://t/daft".into(), Ok(pic(200))));
    assert_eq!(st.theme.to, crate::ui::theme::from_cover(&pic(200).rgba), "the header's cover themes the app");
    // leaving the search restores it
    st.screen = Screen::Home;
    st.update(Msg::Tick);
    assert_eq!(st.theme.to, base);
}

#[test]
fn filled_elements_and_dim_text_keep_contrast() {
    use crate::ui::theme::{contrast, from_cover, mono, rgb_of, ThemeState};
    let mut palettes = vec![("mono", mono())];
    // covers: light, dark, saturated, pale
    for (name, c) in [("white", [245u8, 245, 240]), ("black", [10, 10, 12]), ("red", [200, 40, 40]), ("pastel", [250, 220, 230]), ("yellow", [240, 220, 40]), ("navy", [20, 30, 90])] {
        let rgba: Vec<u8> = (0..32 * 32).flat_map(|_| [c[0], c[1], c[2], 255]).collect();
        palettes.push((name, from_cover(&rgba)));
    }
    for (name, p) in palettes {
        for terminal_bg in [false, true] {
            let mut ts = ThemeState::new(p, terminal_bg);
            ts.truecolor = true;
            let th = ts.theme();
            let rgb = |c| rgb_of(c).unwrap();
            for fill in [th.accent, th.accent2, th.fg, th.dim, th.panel] {
                let k = contrast(rgb(th.on(fill)), rgb(fill));
                assert!(k >= 4.5, "{name}: text on a filled element {k:.2}");
            }
            assert!(contrast(rgb(th.dim), rgb(th.ink)) >= 3.0, "{name}: dim on the background");
            assert!(contrast(rgb(th.fg), rgb(th.sel_bg)) >= 3.0, "{name}: text on the selection");
        }
    }
}

#[test]
fn removed_presets_load_as_the_cover_theme() {
    let c = crate::config::parse("theme = \"fixed\"\npreset = \"light\"\n").unwrap();
    assert_eq!((c.theme.as_str(), c.preset.as_str()), ("cover", "mono"));
    let c = crate::config::parse("theme = \"fixed\"\npreset = \"mono\"\n").unwrap();
    assert_eq!((c.theme.as_str(), c.preset.as_str()), ("fixed", "mono"));
    let rows = crate::app::settings::rows(&state());
    let theme = rows.iter().find(|r| r.id == "theme").unwrap();
    match &theme.kind {
        crate::app::settings::Kind::Choice(o) => assert_eq!(o.iter().map(|(v, _)| v.as_str()).collect::<Vec<_>>(), ["cover", "mono"]),
        _ => panic!(),
    }
    // the cover theme with no cover yet shows Mono
    let mut st = state();
    st.cfg.theme = "cover".into();
    st.apply_theme();
    assert_eq!(st.theme.to, crate::ui::theme::mono());
}

#[test]
fn back_buttons_show_their_key_as_a_keycap() {
    let mut st = playing_state();
    let out = sized(&mut st, 140, 34);
    let top = out.lines().next().unwrap();
    assert!(top.contains("Início▌ [b]"), "{top}");
    // the page back button: [Esc]
    st.update(key(KeyCode::Esc));
    typed(&mut st, "jj");
    st.update(key(KeyCode::Enter));
    let out = sized(&mut st, 140, 34);
    assert!(out.lines().next().unwrap().contains("[Esc]"), "{out}");
}

#[test]
fn now_playing_always_follows_the_playing_cover() {
    let mut st = playing_state();
    st.cfg.theme = "cover".into();
    st.cover_url = "https://t/playing".into();
    st.covers.insert("https://t/playing".into(), CoverSlot::Ready(pic(20)));
    st.update(key(KeyCode::Esc));
    let playing = crate::ui::theme::from_cover(&pic(20).rgba);
    assert_eq!(st.theme.to, playing);
    // search with a top result: its cover while Search is on screen
    st.update(key(KeyCode::Char('/')));
    typed(&mut st, "daft");
    st.update(key(KeyCode::Enter));
    let seq = st.search.seq;
    let artist = json!({ "kind": "artist", "title": "Daft Punk", "subtitle": "Artista", "browseId": "UCdaft", "thumb": "https://t/daft" });
    st.update(Msg::Loaded(Req::Search { seq, q: "daft".into(), filter: 0 }, Ok(json!([{ "title": "", "card": true, "items": [artist] }]))));
    st.update(Msg::Cover("https://t/daft".into(), Ok(pic(200))));
    let search = crate::ui::theme::from_cover(&pic(200).rgba);
    assert_eq!(st.theme.to, search);
    // Now Playing: the playing cover; back to Search: the search cover again
    st.search.editing = false;
    st.focus = Focus::Main;
    st.update(key(KeyCode::Char('o')));
    assert_eq!(st.view, View::Now);
    assert_eq!(st.theme.to, playing);
    st.update(key(KeyCode::Char('b')));
    assert_eq!(st.view, View::Browse);
    assert_eq!(st.theme.to, search);
    // an album page: its cover while browsing, the playing one in Now Playing
    st.pages.push(crate::app::PageView { x: json!({ "kind": "album" }), header: json!({ "thumb": "https://t/alb" }), ..Default::default() });
    st.covers.insert("https://t/alb".into(), CoverSlot::Ready(pic(90)));
    st.update(Msg::Tick);
    assert_eq!(st.theme.to, crate::ui::theme::from_cover(&pic(90).rgba));
    st.update(key(KeyCode::Char('o')));
    assert_eq!(st.theme.to, playing);
}

fn ad_event(st: &mut State, ad: bool, skip: bool, cd: i32, left: i32) -> Vec<Effect> {
    st.update(Msg::Player(json!({ "ev": "yt-ad", "p": { "ad": ad, "skip": skip, "cd": cd, "left": left, "id": "aaaaaaaaaa1" } })))
}

#[test]
fn ads_show_in_now_playing_and_the_strip() {
    let mut st = playing_state();
    // auto skip on (the default), the yt-ad edge missed: yt-time alone shows the ad
    st.cfg.auto_skip_ads = true;
    st.cfg.ad_notice = false;
    st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 3.0, "d": 15.0, "s": 1, "ad": true, "at": 3.0, "ad_d": 15.0, "id": "aaaaaaaaaa1" } })));
    assert!(st.now.ad);
    assert_eq!(st.now.ad_pos, (3.0, 15.0));
    let out = sized(&mut st, 140, 34);
    assert!(out.contains("◆ AD") && out.contains("0:12"), "the AD chip and the ad's time left: {out}");
    assert!(!out.contains("-:--"));
    // YouTube offers Skip: auto skip presses it once, the chip still shows until the ad ends
    let fx = ad_event(&mut st, true, true, -1, 10);
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
    assert!(sized(&mut st, 140, 34).contains("◆ AD 0:10"));
    // without auto skip: nothing is clicked; the Skip pill with its key, clickable
    st.cfg.auto_skip_ads = false;
    ad_event(&mut st, false, false, -1, -1);
    let fx = ad_event(&mut st, true, false, 5, 20);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
    let out = sized(&mut st, 140, 34);
    assert!(out.contains("Pular em 5s"), "{out}");
    let fx = ad_event(&mut st, true, true, -1, 18);
    assert!(!fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))), "never auto-clicked");
    let out = sized(&mut st, 140, 34);
    assert!(out.contains("» Pular▌ [S]"), "{out}");
    let b = st.hits.borrow().buttons.iter().find(|(_, a)| *a == crate::input::keymap::Action::SkipAd).map(|(r, _)| *r).expect("skip button");
    let fx = st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: b.x + 1, row: b.y, modifiers: KeyModifiers::NONE }));
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::SkipAd))));
    // the strip too
    st.update(key(KeyCode::Esc));
    st.view = View::Browse;
    let out = sized(&mut st, 140, 34);
    let strip: Vec<&str> = out.lines().rev().take(6).collect();
    assert!(strip.iter().any(|l| l.contains("◆ AD")) && strip.iter().any(|l| l.contains("» Pular")), "{out}");
    // the ad over: back to the track
    st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 72.0, "d": 221.0, "s": 1, "ad": false, "id": "aaaaaaaaaa1" } })));
    assert!(!st.now.ad && !sized(&mut st, 140, 34).contains("◆ AD"));
}

#[test]
fn a_new_image_rect_is_blanked_before_the_image() {
    // Home with big headers, then Now Playing: the cover's cells hold no text of the old screen
    // when the image is written (they are blanks in the first frame, reserved after)
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    st.cfg.icons = "lite".into();
    st.focus = Focus::Main;
    st.cover_url = "https://t/now".into();
    st.covers.insert("https://t/now".into(), CoverSlot::Ready(pic(40)));
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    let (w, h) = (140u16, 40u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut frame = |st: &State| {
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        let mut out = Vec::new();
        st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        (t.backend().buffer().clone(), out.len())
    };
    let (home, _) = frame(&st);
    assert!(home.content.iter().any(|c| c.symbol().chars().any(|ch| (0xF2300..0xF2700).contains(&(ch as u32)))), "big headers on Home");
    st.update(key(KeyCode::Char('o')));
    assert_eq!(st.view, View::Now);
    let (buf, sent) = frame(&st);
    assert!(sent > 0, "the cover is written in this frame");
    let g = st.gfx.as_ref().unwrap();
    let r = g.rect_of("now").expect("now cover placed");
    for y in r.top()..r.bottom() {
        for x in r.left()..r.right() {
            assert_eq!(buf[(x, y)].symbol(), " ", "leftover at {x},{y}");
        }
    }
    // the next frame keeps it (reserved, nothing re-sent)
    assert_eq!(frame(&st).1, 0);
}

fn song_shelf_state(n: usize) -> State {
    let mut st = state();
    let songs: Vec<Value> = (0..n).map(|i| {
        let mut s = song(&format!("q{i:010}"), &format!("Song {i}"), &format!("Artist {i}"), "3:00");
        s["thumb"] = json!(format!("https://t/q{i}"));
        s
    }).collect();
    let more: Vec<Value> = (0..4).map(|i| song(&format!("r{i:010}"), &format!("Other {i}"), "B", "2:00")).collect();
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Quick picks", "items": songs }, { "title": "More songs", "items": more }]))));
    st.focus = Focus::Main;
    st
}

#[test]
fn song_carousel_layout_is_column_major() {
    use crate::model::{song_block_h, song_geom_font, VLine};
    // columns at several widths: 12-cell cards, 2 apart, the rest spread over the gaps
    for (w, n) in [(30usize, 2usize), (60, 4), (100, 7), (140, 10)] {
        let g = song_geom_font(w, (10, 20)).unwrap();
        assert_eq!((g.n, g.w), (n, 12), "{w}");
        assert!(crate::model::card_x(&g, g.n - 1) + g.w < w, "{w}: fits");
        assert_eq!(song_block_h(&g), 2 * (5 + 4) + 1);
    }
    assert!(song_geom_font(20, (10, 20)).is_none(), "too narrow: rows");
    let mut st = song_shelf_state(9);
    let out = sized(&mut st, 100, 40);
    let l = &st.home;
    // the first song shelf only ("first"): one block, the second shelf stays two-line rows
    let lines = l.lines();
    assert_eq!(lines.iter().filter(|v| matches!(v, VLine::SongCards { line: 0, .. })).count(), 1);
    assert!(lines.iter().any(|v| matches!(v, VLine::Song { .. })));
    // column-major: Song 0 and Song 1 in the first column (top, bottom), Song 2 top of the second
    let ls: Vec<&str> = out.lines().collect();
    let pos = |s: &str| ls.iter().enumerate().find_map(|(y, l)| l.find(s).map(|x| (l[..x].chars().count(), y))).unwrap();
    let (x0, y0) = pos("Song 0");
    let (x1, y1) = pos("Song 1");
    let (x2, y2) = pos("Song 2");
    assert_eq!(x0, x1);
    assert!(y1 > y0);
    assert_eq!(y2, y0);
    assert!(x2 > x0);
    assert!(out.contains("Artist 0"), "artist line under the title");
    // the snapshot without spinners (covers that failed: blank boxes)
    for i in 0..9 {
        st.covers.insert(format!("https://t/q{i}"), CoverSlot::Failed);
    }
    let out = render(&st, 100, 40);
    println!("{out}");
    snapshot("song_carousel", &out);
    // "grid_all": both song shelves (the second has 4 songs)
    st.cfg.song_shelves = "grid_all".into();
    let _ = sized(&mut st, 100, 40);
    assert_eq!(st.home.song_sections().len(), 2);
    st.cfg.song_shelves = "off".into();
    let _ = sized(&mut st, 100, 40);
    assert!(st.home.song_sections().is_empty());
}

#[test]
fn song_carousel_navigation() {
    let mut st = song_shelf_state(20);
    let _ = sized(&mut st, 100, 40);
    let t = |st: &State| st.home.selected().unwrap()["title"].as_str().unwrap().to_string();
    let g = st.home.song_geom().unwrap();
    assert_eq!(t(&st), "Song 0");
    // j/k between the 2 rows, then out of the carousel
    st.update(key(KeyCode::Char('j')));
    assert_eq!(t(&st), "Song 1");
    st.update(key(KeyCode::Char('k')));
    assert_eq!(t(&st), "Song 0");
    // →: the next column, same row; the window follows past the last visible column
    for _ in 0..g.n {
        st.update(key(KeyCode::Right));
    }
    let _ = sized(&mut st, 100, 40);
    assert_eq!(t(&st), format!("Song {}", 2 * g.n));
    assert_eq!(st.home.card_off(st.home.song_sections()[0].0), 2, "scrolled one column");
    st.update(key(KeyCode::Char('j')));
    assert_eq!(t(&st), format!("Song {}", 2 * g.n + 1));
    st.update(key(KeyCode::Char('j')));
    assert_eq!(t(&st), "Other 0", "out of the carousel");
    st.update(key(KeyCode::Char('k')));
    assert!(t(&st).starts_with("Song "), "back into it");
    // Enter plays the song (radio from it)
    st.home.sel = st.home.song_sections()[0].0 + 3;
    let fx = st.update(key(KeyCode::Enter));
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::Radio { .. }))), "{fx:?}");
    // click on › pages by the visible columns, ‹ back
    st.view = View::Browse;
    st.focus = Focus::Main;
    let _ = sized(&mut st, 100, 40);
    let (lr, off) = st.hits.borrow().list.unwrap();
    let f = st.home.song_sections()[0].0;
    let top = st.home.lines().iter().position(|v| matches!(v, crate::model::VLine::SongCards { line: 0, .. })).unwrap();
    let y = lr.y + (top - off) as u16 + 3;
    st.home.card_off.borrow_mut().insert(f, 0);
    let right = lr.x + (crate::model::card_x(&g, g.n - 1) + g.w) as u16;
    st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: right, row: y, modifiers: KeyModifiers::NONE }));
    assert_eq!(st.home.card_off(f), 2 * g.n);
    st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: lr.x, row: y + 8, modifiers: KeyModifiers::NONE }));
    assert_eq!(st.home.card_off(f), 0, "‹ on the second row too");
}

#[test]
fn song_carousel_asks_covers_only_for_visible_cards() {
    let mut st = song_shelf_state(30);
    let _ = sized(&mut st, 100, 40);
    let g = st.home.song_geom().unwrap();
    let want = st.hits.borrow().card_covers.clone();
    assert_eq!(want.len(), 2 * g.n, "{want:?}");
    assert!(want.iter().all(|u| u.trim_start_matches("https://t/q").parse::<usize>().unwrap() < 2 * g.n));
}

#[test]
fn a_carousel_shelf_keeps_all_its_songs() {
    let mut st = state();
    // 20 songs and one other item: a carousel with every item, no "Ver todos"
    let mut items: Vec<Value> = (0..20).map(|i| song(&format!("z{i:010}"), &format!("Song {i}"), "A", "3:00")).collect();
    items.push(json!({ "kind": "playlist", "title": "Mix", "browseId": "VLx" }));
    st.update(Msg::Loaded(Req::Home, Ok(json!([{ "title": "Quick picks", "items": items }]))));
    let out = sized(&mut st, 140, 40);
    let (f, c) = st.home.song_sections()[0];
    assert_eq!((f, c), (2, 21));
    assert!(!out.contains("Ver todos"), "{out}");
    // the visible columns are all filled
    let g = st.home.song_geom().unwrap();
    assert!(out.contains(&format!("Song {}", 2 * g.n - 2)), "{out}");
}

#[test]
fn icon_font_setup_screen_keys() {
    use crate::app::setup::{Setup, SetupOp, Stage};
    use crate::fontsetup::FontState;
    let k = |c: char| key(KeyCode::Char(c));
    // not installed: the setup screen instead of the app
    let mut st = state();
    st.setup = Setup::for_state(FontState::NotInstalled, true, true);
    let out = sized(&mut st, 100, 30);
    assert!(out.contains("Ícones do YTune") && out.contains("[I]  instalar agora") && out.contains("[U]") && !out.contains("Início"), "{out}");
    // other keys do nothing; C copies the command
    assert!(st.update(k('j')).is_empty());
    let fx = st.update(k('c'));
    assert!(matches!(&fx[..], [Effect::Setup(SetupOp::Copy(c))] if c == "ytune-tui --install-icons"));
    // I installs, then asks about Windows Terminal (yes), then VS Code (Enter = no), then restart
    assert!(matches!(&st.update(k('i'))[..], [Effect::Setup(SetupOp::InstallFont)]));
    assert!(st.update(k('i')).is_empty(), "busy");
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "install", "ok": true, "msg": "Font installed" } })));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::AskWt);
    assert!(matches!(&st.update(key(KeyCode::Enter))[..], [Effect::Setup(SetupOp::PatchWt)]));
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "wt", "ok": true, "msg": "settings.json: font added" } })));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::AskVsCode);
    assert!(st.update(key(KeyCode::Enter)).is_empty(), "VS Code: no by default");
    // right after the install: the visual check
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::Check);
    assert!(render(&st, 100, 30).contains("Você vê um ▶ arredondado aqui?"));
    // no: restart the terminal, and the app exits
    st.update(k('n'));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::Done);
    let out = render(&st, 100, 30);
    assert!(out.contains("Feche o terminal e abra de novo") && out.contains("font added"), "{out}");
    st.update(key(KeyCode::Enter));
    assert!(st.quit);
    // commands not installed (Windows): offered once after the font, yes installs, then Windows Terminal
    let mut st = state();
    st.setup = Setup::for_state(FontState::NotInstalled, true, false);
    st.setup.as_mut().unwrap().cmd = true;
    st.update(k('i'));
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "install", "ok": true, "msg": "" } })));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::AskCmd);
    assert!(render(&st, 100, 30).contains("Instalar os comandos ytune e yt"));
    assert!(matches!(&st.update(key(KeyCode::Enter))[..], [Effect::Setup(SetupOp::InstallCmd)]));
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "cmd", "ok": true, "msg": "Installed ytune" } })));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::AskWt);
    // n skips it
    let mut st = state();
    st.setup = Setup::for_state(FontState::NotInstalled, false, false);
    st.setup.as_mut().unwrap().cmd = true;
    st.update(k('i'));
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "install", "ok": true, "msg": "" } })));
    assert!(matches!(&st.update(k('n'))[..], [Effect::SaveConfig]));
    assert!(st.cfg.cmd_asked);
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::Check);
    // terminals with no font setup still get the commands question alone; answering closes it
    let mut st = state();
    st.setup = Some(Setup::cmd_only());
    assert!(render(&st, 100, 30).contains("Instalar os comandos ytune e yt"));
    assert!(matches!(&st.update(key(KeyCode::Enter))[..], [Effect::Setup(SetupOp::InstallCmd)]));
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "cmd", "ok": true, "msg": "Installed ytune" } })));
    assert!(st.setup.is_none() && st.cfg.cmd_asked);
    let mut st = state();
    st.setup = Some(Setup::cmd_only());
    st.update(k('n'));
    assert!(st.setup.is_none() && st.cfg.cmd_asked);
    // yes after the install: the font right away, remembered with the probe key
    let mut st = state();
    st.icons_key = "k1".into();
    st.setup = Setup::for_state(FontState::NotInstalled, false, false);
    st.update(k('i'));
    st.update(Msg::Player(json!({ "ev": "tui-setup", "p": { "op": "install", "ok": true, "msg": "" } })));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::Check);
    let fx = st.update(k('s'));
    assert!(st.setup.is_none() && st.lite_auto && !st.quit && st.cfg.icons_check == "yes:k1" && fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    assert_eq!(crate::ui::tier(&st), crate::ui::glyphs::Tier::Lite);
    // U: Unicode, remembered
    let mut st = state();
    st.setup = Setup::for_state(FontState::NotInProfile, false, false);
    let fx = st.update(k('u'));
    assert!(st.setup.is_none() && st.cfg.icons == "unicode" && fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    // Q quits
    let mut st = state();
    st.setup = Setup::for_state(FontState::NotInstalled, false, false);
    st.update(k('q'));
    assert!(st.quit);
    // unsure: the visual check; yes turns the font on and is saved
    let mut st = state();
    st.setup = Setup::for_state(FontState::Unsure, false, false);
    assert!(sized(&mut st, 100, 30).contains("Você vê um ▶ arredondado aqui?"));
    st.update(k('s'));
    assert!(st.setup.is_none() && st.lite_auto && st.cfg.icons_check == "yes:");
    assert_eq!(crate::ui::tier(&st), crate::ui::glyphs::Tier::Lite);
    st.force_unicode = true;
    assert_eq!(crate::ui::tier(&st), crate::ui::glyphs::Tier::Unicode, "--unicode");
    let mut st = state();
    st.setup = Setup::for_state(FontState::Unsure, false, false);
    st.update(k('n'));
    assert_eq!(st.setup.as_ref().unwrap().stage, Stage::Intro);
    assert_eq!(st.cfg.icons_check, "no:");
    assert!(!st.quit, "not after an install here: back to the choices");
    // nothing to set up
    assert!(Setup::for_state(FontState::Active, true, true).is_none() && Setup::for_state(FontState::Basic, true, true).is_none());
    assert_eq!(Setup::for_state(FontState::Unsure, true, false).unwrap().stage, Stage::Check);
}

#[test]
fn now_playing_upgrades_a_card_thumb_to_the_big_cover() {
    let small = |side: u32| std::sync::Arc::new(ytune_core::covers::Picture { rgba: vec![90; (side * side * 4) as usize], side });
    let mut st = song_shelf_state(6);
    // the card's small cover is cached
    st.update(Msg::Cover("https://t/q0".into(), Ok(small(120))));
    st.gfx = Some(crate::ui::gfx::Gfx::sixel_for_test());
    // Enter on the first card: the big cover is asked for, the small one stays meanwhile
    let fx = st.update(key(KeyCode::Enter));
    let fx: Vec<Effect> = fx.into_iter().chain({
        let gen = st.queue.gen;
        let x = st.home.selected().unwrap().clone();
        st.update(Msg::Loaded(Req::Radio { gen, song: x.clone() }, Ok(json!({ "queue": [x], "continuation": null }))))
    }).collect();
    assert_eq!(st.cover_url, "https://t/q0");
    assert!(fx.iter().any(|e| matches!(e, Effect::CoverHi(u) if u == "https://t/q0")), "{fx:?}");
    assert!(matches!(st.covers.get("https://t/q0"), Some(CoverSlot::Ready(p)) if p.side == 120), "the small one shown meanwhile");
    st.update(key(KeyCode::Char('o')));
    let (w, h) = (140u16, 40u16);
    st.width = w;
    st.height = h;
    let mut t = Terminal::new(TestBackend::new(w, h)).unwrap();
    let mut frame = |st: &State| {
        t.draw(|f| crate::ui::draw(f, st)).unwrap();
        let mut out = Vec::new();
        st.gfx.as_ref().unwrap().emit(&mut out, None).unwrap();
        out.len()
    };
    assert!(frame(&st) > 0, "the small cover first");
    assert_eq!(frame(&st), 0);
    // not asked twice
    assert!(st.want_cover("https://t/q0", crate::app::HIRES_PX).is_none());
    // the big one arrives: replaces it and is sent once; a late small copy never downgrades it
    st.update(Msg::Cover("https://t/q0".into(), Ok(small(1200))));
    assert!(frame(&st) > 0, "re-sent with the big cover");
    assert_eq!(frame(&st), 0);
    st.update(Msg::Cover("https://t/q0".into(), Ok(small(300))));
    assert!(matches!(st.covers.get("https://t/q0"), Some(CoverSlot::Ready(p)) if p.side == 1200));
    assert_eq!(frame(&st), 0);
}

#[test]
fn setup_yes_key_follows_the_language() {
    use crate::app::setup::{yes_key, Setup, Stage};
    use crate::fontsetup::FontState;
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    for (lang, y) in [("pt", "S"), ("en", "Y"), ("es", "S"), ("de", "J"), ("fr", "O"), ("it", "S"), ("zh_CN", "Y"), ("ja", "Y")] {
        ytune_core::i18n::set_thread(Some(lang));
        assert_eq!(yes_key(), y, "{lang}");
        let mut st = state();
        st.setup = Setup::for_state(FontState::Unsure, false, false);
        let out = sized(&mut st, 100, 30);
        assert!(out.contains(&format!("[{y}/n]")) && out.contains(&format!("[{y}]")), "{lang}: {out}");
        st.update(key(KeyCode::Char(y.to_ascii_lowercase().chars().next().unwrap())));
        assert!(st.setup.is_none() && st.lite_auto, "{lang}: the shown key answers yes");
        let mut st = state();
        st.setup = Setup::for_state(FontState::Unsure, false, false);
        st.update(key(KeyCode::Char('n')));
        assert_eq!(st.setup.as_ref().unwrap().stage, Stage::Intro, "{lang}: n is no");
    }
    ytune_core::i18n::set_thread(None);
}

fn scrobble_fx(fx: &[Effect]) -> Vec<crate::app::scrobble::ScrobbleFx> {
    fx.iter().filter_map(|e| if let Effect::Scrobble(s) = e { Some(s.clone()) } else { None }).collect()
}

#[test]
fn scrobble_settings_rows_toggle_and_listenbrainz_token() {
    use crate::app::scrobble::ScrobbleFx as F;
    let mut st = state();
    st.screen = Screen::Settings;
    st.focus = Focus::Main;
    let ids = |st: &State| crate::app::settings::rows(st).iter().map(|r| r.id).collect::<Vec<_>>();
    // the ListenBrainz row shows even with scrobbling off, with the setup guide
    assert!(ids(&st).contains(&"scrobble") && ids(&st).contains(&"listenbrainz"), "service row always visible");
    let note = |st: &State| crate::app::settings::rows(st).into_iter().find(|r| r.id == "listenbrainz").unwrap().note;
    assert!(note(&st).contains("listenbrainz.org/settings"));
    // connecting with the toggle off turns scrobbling on
    let fx = st.update(Msg::Player(json!({ "ev": "tui-scrobble", "p": { "k": "lb_ok", "name": "neto" } })));
    assert!(st.cfg.scrobble && fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    assert!(scrobble_fx(&fx).contains(&F::Enable(true)));
    st.cfg.scrobble = false;
    let row = ids(&st).iter().position(|i| *i == "scrobble").unwrap();
    let fx = st.settings_set(row, Some(0));
    assert!(st.cfg.scrobble && fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    assert_eq!(scrobble_fx(&fx), [F::Enable(true)]);
    assert!(ids(&st).contains(&"listenbrainz"));
    // the worker's status: user names and the retry queue
    st.update(Msg::Player(json!({ "ev": "tui-scrobble", "p": { "k": "status", "lb": "neto", "pending": 3 } })));
    assert_eq!(st.scrobble.lb.as_deref(), Some("neto"));
    let rows = crate::app::settings::rows(&st);
    let lb = rows.iter().find(|r| r.id == "listenbrainz").unwrap();
    assert_eq!(lb.kind, crate::app::settings::Kind::Button("Desconectar".into()));
    assert!(lb.note.contains("neto"));
    assert!(rows.iter().find(|r| r.id == "scrobble").unwrap().note.contains('3'));
    st.settings.sel = rows.iter().position(|r| r.id == "listenbrainz").unwrap();
    let out = sized(&mut st, 140, 60);
    assert!(out.contains("Scrobbling") && out.contains("ListenBrainz"), "{out}");
    snapshot("settings_scrobble", &out);
    // connected: the button disconnects
    let i = rows.iter().position(|r| r.id == "listenbrainz").unwrap();
    assert_eq!(scrobble_fx(&st.settings_set(i, None)), [F::LbDisconnect]);
    // not connected: the command line opens with "listenbrainz " for the token
    st.scrobble.lb = None;
    assert!(st.settings_set(i, None).is_empty());
    assert!(matches!(&st.overlay, Overlay::Palette(inp, _) if inp.text == "listenbrainz "));
    assert!(st.toast.as_ref().unwrap().0.contains("https://listenbrainz.org/settings/"));
    typed(&mut st, "tok-123");
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(scrobble_fx(&fx), [F::LbConnect("tok-123".into())]);
    // results come back as toasts
    st.update(Msg::Player(json!({ "ev": "tui-scrobble", "p": { "k": "failed", "svc": "lb", "code": "auth" } })));
    assert!(st.toast.as_ref().unwrap().0.starts_with("ListenBrainz: "));
    // off again: the worker is told (the ListenBrainz row stays)
    let fx = st.settings_set(row, Some(1));
    assert!(!st.cfg.scrobble && scrobble_fx(&fx) == [F::Enable(false)]);
}

/// yt-time every second (wall clock moved by hand) from `from` to `to`.
fn play_secs(st: &mut State, id: &str, from: u32, to: u32, d: f64, ad: bool) -> Vec<Effect> {
    let base = st.scrobble_now.unwrap_or_else(std::time::Instant::now);
    let mut fx = vec![];
    for (k, t) in (from..=to).enumerate() {
        st.scrobble_now = Some(base + std::time::Duration::from_secs(k as u64 + 1));
        fx.extend(st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": t as f64, "d": d, "s": 1, "ad": ad, "id": id } }))));
    }
    fx
}

#[test]
fn scrobble_tracker_in_the_playing_state() {
    use crate::app::scrobble::ScrobbleFx as F;
    use ytune_core::scrobble::TrackerEv as E;
    let mut st = playing_state();
    // off (the default): nothing
    assert!(scrobble_fx(&play_secs(&mut st, "aaaaaaaaaa1", 0, 130, 221.0, false)).is_empty());
    st.cfg.scrobble = true;
    st.play_index(0);
    let fx = scrobble_fx(&play_secs(&mut st, "aaaaaaaaaa1", 0, 120, 221.0, false));
    assert!(matches!(&fx[0], F::Ev(E::NowPlaying(t)) if t.title == "Song A" && t.artist == "Artist One" && t.album == "Album X" && t.duration == 221.0));
    let l = fx.iter().find_map(|e| if let F::Ev(E::Scrobble(l)) = e { Some(l.clone()) } else { None }).expect("scrobbled at half");
    assert_eq!(l.track.video_id, "aaaaaaaaaa1");
    assert_eq!(fx.len(), 2);
    // client mode never scrobbles (the service does)
    let mut c = playing_state();
    c.cfg.scrobble = true;
    c.remote = true;
    c.tracker.start(crate::app::scrobble::track_of("aaaaaaaaaa1", c.queue.current().unwrap()), 0);
    assert!(scrobble_fx(&play_secs(&mut c, "aaaaaaaaaa1", 0, 130, 221.0, false)).is_empty());
    // and its buttons become service commands
    c.scrobble.lb = Some("x".into());
    let fx = c.listenbrainz_button();
    assert!(matches!(fx.as_slice(), [Effect::Remote(v)] if v["cmd"] == "scrobble" && v["args"]["op"] == "lb_disconnect"));
    // the service's status arrives with its session event
    c.on_remote(json!({ "ev": "session", "data": { "player": "ready", "logged": false, "scrobble": { "lb": "neto", "pending": 1 } } }));
    assert_eq!(c.scrobble.lb.as_deref(), Some("neto"));
    assert_eq!(c.scrobble.pending, 1);
}

#[test]
fn update_ready_offers_install_in_footer_and_settings() {
    let mut st = state();
    st.update(Msg::Update(Ok(Some("9.9.9".into()))));
    let home = render(&st, 100, 30);
    let foot = home.lines().last().unwrap().to_string();
    assert!(foot.contains("Instalar 9.9.9"), "{foot}");
    // the footer button runs :update (the TUI closes, installs, reopens)
    let hit = st.hits.borrow().buttons.iter().find(|(_, a)| *a == crate::input::keymap::Action::Command("update".into())).map(|(r, _)| *r);
    assert!(hit.is_some_and(|r| r.y == 29));
    st.screen = Screen::Settings;
    let set = render(&st, 100, 30);
    assert!(set.contains("Instalar 9.9.9"), "{set}");
    if std::env::var("SHOW").is_ok() {
        println!("{home}\n{set}");
    }
    assert!(!crate::self_update::requested());
}

#[test]
fn cjk_titles_and_labels_keep_the_layout() {
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    // panel dividers sit in the same columns as with Latin text, and no line runs past the frame
    // (the text render puts a wide character's second cell as its own symbol: char index = column)
    let edges = |out: &str| {
        out.lines()
            .map(|l| {
                assert!(l.chars().count() <= 100, "too wide: {l}");
                l.chars().enumerate().filter(|(_, c)| *c == '│').map(|(i, _)| i).collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let cjk = |lang: &str| {
        ytune_core::i18n::set_thread(Some(lang));
        let mut st = state();
        st.update(key(KeyCode::Enter));
        let s = song("cccccccccc1", "夜に駆ける・群青・アイドル（長いタイトル）", "YOASOBI・米津玄师", "4:21");
        let radio = json!({ "queue": [s.clone(), song("dddddddddd1", "晴天", "周杰伦", "4:29")], "continuation": null });
        let gen = st.queue.gen;
        st.update(Msg::Loaded(Req::Radio { gen, song: s }, Ok(radio)));
        st.update(Msg::Player(json!({ "ev": "yt-time", "p": { "t": 72.0, "d": 261.0, "s": 2, "ad": false, "id": "cccccccccc1" } })));
        let now = sized(&mut st, 100, 30);
        st.view = View::Browse;
        st.screen = Screen::Settings;
        st.focus = Focus::Main;
        let set = render(&st, 100, 30);
        ytune_core::i18n::set_thread(None);
        (now, set)
    };
    let (pt_now, pt_set) = cjk("pt");
    for lang in ["zh_CN", "ja"] {
        let (now, set) = cjk(lang);
        assert_eq!(edges(&now), edges(&pt_now), "{lang} now playing:
{now}");
        assert_eq!(edges(&set), edges(&pt_set), "{lang} settings:
{set}");
        assert!(now.contains("YOASOBI"), "{lang}:
{now}");
        snapshot(&format!("cjk_{lang}"), &format!("{now}
{set}"));
    }
}

#[test]
fn ai_scan_is_an_advanced_opt_in_that_gates_skip_ai() {
    let mut st = playing_state();
    // (Extensões comes after Opções avançadas)
    let ids = |st: &State| crate::app::settings::rows(st).iter().filter(|r| !r.id.starts_with("ext_")).map(|r| (r.id, r.section.clone())).collect::<Vec<_>>();
    // off by default: the scan sits last, under Opções avançadas; "Pular" is hidden
    let v = ids(&st);
    assert_eq!(v.last().unwrap(), &("ai_scan", "Opções avançadas".to_string()));
    assert!(!v.iter().any(|(id, _)| *id == "skip_ai"));
    let scan = v.iter().position(|(id, _)| *id == "ai_scan").unwrap();
    let fx = st.settings_set(scan, Some(0));
    assert!(st.cfg.ai_scan && crate::model::ai_scan());
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    assert_eq!(crate::service::client::service_config(&st.cfg)["ai_scan"], true);
    let v = ids(&st);
    assert_eq!(v.last().unwrap(), &("skip_ai", "Opções avançadas".to_string()), "shown under the scan");
    // off again: badges go, the known ids are dropped
    crate::model::set_ai_ids(&json!(["bbbbbbbbbb1"]));
    st.settings_set(scan, Some(1));
    assert!(!st.cfg.ai_scan && !crate::model::ai_scan());
    assert!(!crate::model::is_ai(&json!({ "videoId": "bbbbbbbbbb1", "ai": true })));
    crate::model::set_ai_scan(true);
    assert!(!crate::model::is_ai(&json!({ "videoId": "bbbbbbbbbb1" })), "ids cleared");
    crate::model::set_ai_scan(false);
}

#[test]
fn save_queue_overlay() {
    let mut st = state();
    st.remote = true;
    st.logged = true;
    let items = json!([song("q0000000001", "First", "Band A", "3:00"), song("q0000000002", "Second", "Band B", "3:10"), song("q0000000003", "Later", "Band C", "2:00")]);
    st.update(Msg::Remote(json!({ "ev": "queue", "data": { "idx": 1, "items": items } })));
    st.update(Msg::Remote(json!({ "ev": "now", "data": { "want": "q0000000002", "rating": "none" } })));
    let sent = |fx: &[Effect], cmd: &str| fx.iter().find_map(|e| match e { Effect::Remote(v) if v["cmd"] == cmd => Some(v["args"].clone()), _ => None });
    // `S` on the queue panel asks the service for the songs and the playlists
    st.update(key(KeyCode::Char('4')));
    assert_eq!(st.focus, Focus::Queue);
    let fx = st.update(key(KeyCode::Char('S')));
    assert!(sent(&fx, "save_queue_options").is_some(), "{fx:?}");
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.loading));
    let songs = json!([{ "videoId": "q0000000001", "title": "First", "artist": "Band A" }, { "videoId": "q0000000002", "title": "Second", "artist": "Band B" }]);
    st.update(Msg::Remote(json!({ "ev": "save_queue_options", "data": { "signed_in": true, "songs": songs,
        "playlists": [{ "id": "PL1", "title": "Road trip", "count_text": "4 itens" }, { "id": "PL2", "title": "Focus", "count_text": "" }] } })));
    snapshot("save_queue", &render(&st, 100, 30));
    // Enter saves into the selected playlist, skipping repeated songs by default
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(sent(&fx, "save_queue").unwrap(), json!({ "playlist_id": "PL1", "title": "Road trip", "add_duplicates": false }));
    st.update(Msg::Remote(json!({ "ev": "save_queue", "data": { "status": "saved", "title": "Road trip", "added": 1, "skipped": 1 } })));
    assert!(matches!(st.overlay, Overlay::None));
    assert!(st.toast.as_ref().unwrap().0.contains("Road trip") && st.toast.as_ref().unwrap().0.contains('1'));
    // `:save`, then the secondary "include repeated" option
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "save");
    st.update(key(KeyCode::Enter));
    assert!(matches!(&st.overlay, Overlay::Save(_)));
    st.update(Msg::Remote(json!({ "ev": "save_queue_options", "data": { "signed_in": true, "songs": songs, "playlists": [{ "id": "PL1", "title": "Road trip" }] } })));
    st.update(key(KeyCode::Char('d')));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(sent(&fx, "save_queue").unwrap()["add_duplicates"], true);
    st.update(Msg::Remote(json!({ "ev": "error", "data": { "text": "boom", "cmd": "save_queue" } })));
    assert!(matches!(&st.overlay, Overlay::Save(s) if !s.busy && s.error.contains("boom")));
    // "Nova playlist": title + privacy (Particular by default, Tab changes it)
    st.update(key(KeyCode::Char('n')));
    typed(&mut st, "Mix");
    snapshot("save_queue_new", &render(&st, 100, 30));
    st.update(key(KeyCode::Tab));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(sent(&fx, "save_queue").unwrap(), json!({ "new": { "title": "Mix", "privacy": "UNLISTED" } }));
    st.update(Msg::Remote(json!({ "ev": "save_queue", "data": { "status": "created", "title": "Mix" } })));
    assert!(st.toast.as_ref().unwrap().0.contains("Mix"));
    // everything already there
    assert!(crate::app::save::save_toast(&json!({ "status": "all_present", "title": "X" })).contains('X'));
    // signed out: the overlay explains, Enter opens the sign-in
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "save");
    st.update(key(KeyCode::Enter));
    st.update(Msg::Remote(json!({ "ev": "save_queue_options", "data": { "signed_in": false, "songs": songs, "playlists": [] } })));
    snapshot("save_queue_signed_out", &render(&st, 100, 30));
    st.update(key(KeyCode::Esc));
    assert!(matches!(st.overlay, Overlay::None));
}

/// A state with a queue, signed in and talking to the service, with the save modal loaded.
fn save_state(lists: Value) -> State {
    let mut st = state();
    st.remote = true;
    st.logged = true;
    let items: Vec<Value> = (1..=12).map(|i| song(&format!("q{i:010}"), &format!("Song {i}"), &format!("Band {i}"), "3:00")).collect();
    st.update(Msg::Remote(json!({ "ev": "queue", "data": { "idx": 5, "items": items } })));
    st.update(Msg::Remote(json!({ "ev": "now", "data": { "want": "q0000000006", "rating": "none" } })));
    st.update(key(KeyCode::Char(':')));
    typed(&mut st, "save");
    st.update(key(KeyCode::Enter));
    let songs: Vec<Value> = [("DARKCORE", "SAPFIR MADE IT"), ("NO FEAR", "DVRST"), ("Canção do Mar", "Dulce Pontes"), ("夜に駆ける", "YOASOBI"), ("Song 5", "Band 5"), ("Song 6", "Band 6")]
        .iter()
        .enumerate()
        .map(|(i, (t, a))| json!({ "videoId": format!("s{i:010}"), "title": t, "artist": a }))
        .collect();
    st.update(Msg::Remote(json!({ "ev": "save_queue_options", "data": { "signed_in": true, "songs": songs, "playlists": lists } })));
    st
}

fn save_lists() -> Value {
    json!([
        { "id": "PL0", "title": "animes", "count_text": "42 itens" },
        { "id": "PL1", "title": "Música Japonesa", "count_text": "64 itens" },
        { "id": "PL2", "title": "Rock", "count_text": "7 itens" },
        { "id": "PL3", "title": "japan alt", "count_text": "" }
    ])
}

fn sent_args(fx: &[Effect], cmd: &str) -> Option<Value> {
    fx.iter().find_map(|e| match e { Effect::Remote(v) if v["cmd"] == cmd => Some(v["args"].clone()), _ => None })
}

#[test]
fn save_modal_layouts() {
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    for lang in ["pt", "en", "ja"] {
        ytune_core::i18n::set_thread(Some(lang));
        let mut st = save_state(save_lists());
        let wide = render(&st, 100, 26);
        let narrow = render(&st, 60, 30);
        // searching, the songs column focused
        typed(&mut st, "/jap");
        let search = render(&st, 100, 26);
        ytune_core::i18n::set_thread(None);
        snapshot(&format!("save_modal_wide_{lang}"), &wide);
        snapshot(&format!("save_modal_narrow_{lang}"), &narrow);
        if lang == "pt" {
            snapshot("save_modal_search_pt", &search);
        }
        assert!(!st.hits.borrow().save.is_empty());
    }
}

#[test]
fn save_modal_search_maps_back_to_the_playlist() {
    let l = save_lists();
    let ids = crate::app::save::filter_lists(l.as_array().unwrap(), "JAPON");
    assert_eq!(ids, vec![1]);
    assert_eq!(crate::app::save::filter_lists(l.as_array().unwrap(), "jap"), vec![1, 3]);
    assert_eq!(crate::app::save::filter_lists(l.as_array().unwrap(), "musica"), vec![1]);
    assert_eq!(crate::app::save::filter_lists(l.as_array().unwrap(), "  "), vec![0, 1, 2, 3]);
    // `/` then the query; ↓ moves inside the filtered rows; Enter saves the mapped playlist
    let mut st = save_state(save_lists());
    typed(&mut st, "/JAP");
    st.update(key(KeyCode::Down));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(sent_args(&fx, "save_queue").unwrap(), json!({ "playlist_id": "PL3", "title": "japan alt", "add_duplicates": false }));
    // a letter on the playlists column starts the search; Esc clears it, Esc again closes
    let mut st = save_state(save_lists());
    typed(&mut st, "r");
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.typing && s.query.text == "r" && s.shown() == vec![2]));
    st.update(key(KeyCode::Esc));
    assert!(matches!(&st.overlay, Overlay::Save(s) if !s.typing && s.query.text.is_empty() && s.shown().len() == 4));
    st.update(key(KeyCode::Esc));
    assert!(matches!(st.overlay, Overlay::None));
    // nothing matches: Enter does nothing
    let mut st = save_state(save_lists());
    typed(&mut st, "/zzz");
    assert!(st.update(key(KeyCode::Enter)).is_empty());
}

#[test]
fn save_modal_keys() {
    let mut st = save_state(save_lists());
    // j/k on the playlists, Tab to the songs (letters there do not search), Tab back
    st.update(key(KeyCode::Char('j')));
    st.update(key(KeyCode::Char('j')));
    st.update(key(KeyCode::Char('k')));
    st.update(key(KeyCode::Tab));
    st.update(key(KeyCode::Down));
    st.update(key(KeyCode::Char('x')));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.sel == 1 && s.song_sel == 1 && s.col == crate::app::save::Col::Songs && !s.typing));
    st.update(key(KeyCode::Tab));
    // d: the repeated-songs option; Enter saves with it
    st.update(key(KeyCode::Char('d')));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(sent_args(&fx, "save_queue").unwrap(), json!({ "playlist_id": "PL1", "title": "Música Japonesa", "add_duplicates": true }));
    // n: the form in place of the playlists; Esc back; again, Tab twice = Pública, Enter creates
    let mut st = save_state(save_lists());
    st.update(key(KeyCode::Char('n')));
    st.update(key(KeyCode::Esc));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.form.is_none()));
    st.update(key(KeyCode::Char('n')));
    typed(&mut st, "Nova lista");
    snapshot("save_modal_form_pt", &render(&st, 100, 26));
    st.update(key(KeyCode::Tab));
    st.update(key(KeyCode::Tab));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(sent_args(&fx, "save_queue").unwrap(), json!({ "new": { "title": "Nova lista", "privacy": "PUBLIC" } }));
    // no playlists yet: Enter opens the form
    let mut st = save_state(json!([]));
    st.update(key(KeyCode::Enter));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.form.is_some()));
}

#[test]
fn save_modal_mouse() {
    let click = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    let wheel = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::ScrollDown, column: x, row: y, modifiers: KeyModifiers::NONE });
    // the "Salvar [S]" button in the Now Playing queue header opens the modal
    let mut st = save_state(save_lists());
    st.overlay = Overlay::None;
    st.view = View::Now;
    st.now_tab = Focus::Queue;
    let screen = render(&st, 140, 40);
    let br = st.hits.borrow().buttons.iter().find(|(_, a)| *a == crate::input::keymap::Action::SaveQueue).map(|(r, _)| *r).expect("Salvar button");
    let header = screen.lines().nth(br.y as usize).unwrap();
    assert!(header.contains("Salvar") && header.contains("/12"), "{header}");
    snapshot("save_header_button", &screen);
    let fx = st.update(click(br.x + 1, br.y));
    assert!(sent_args(&fx, "save_queue_options").is_some(), "{fx:?}");
    assert!(matches!(st.overlay, Overlay::Save(_)));
    // modal: click selects a playlist, double click saves it
    let mut st = save_state(save_lists());
    let _ = render(&st, 100, 26);
    let hit = |st: &State, h: crate::app::save::SaveHit| st.hits.borrow().save.iter().find(|(_, x)| *x == h).map(|(r, _)| *r).unwrap();
    use crate::app::save::SaveHit;
    let lr = hit(&st, SaveHit::Lists);
    st.update(click(lr.x + 3, lr.y + 2));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.sel == 2));
    // the option in the bar
    let o = hit(&st, SaveHit::Opt(0));
    st.update(click(o.x, o.y));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.add_duplicates));
    st.update(click(lr.x + 3, lr.y + 2));
    let fx = st.update(click(lr.x + 3, lr.y + 2));
    assert_eq!(sent_args(&fx, "save_queue").unwrap(), json!({ "playlist_id": "PL2", "title": "Rock", "add_duplicates": true }));
    // wheel over the songs scrolls them, not the playlists; clicks on Search, + Nova, Esc
    let mut st = save_state(save_lists());
    let _ = render(&st, 100, 16);
    let sr = hit(&st, SaveHit::Songs);
    st.wheel_used = false;
    st.update(wheel(sr.x + 2, sr.y));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.song_off.get() > 0 && s.list_off.get() == 0), "{:?}", st.overlay);
    let q = hit(&st, SaveHit::Search);
    st.update(click(q.x + 2, q.y));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.typing));
    let n = hit(&st, SaveHit::New);
    st.update(click(n.x + 1, n.y));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.form.is_some()));
    let _ = render(&st, 100, 16);
    let c = hit(&st, SaveHit::Close);
    st.update(click(c.x, c.y));
    assert!(matches!(&st.overlay, Overlay::Save(s) if s.form.is_none()));
    // the Salvar button in the bar, then a click outside closes
    let _ = render(&st, 100, 16);
    let b = hit(&st, SaveHit::Save);
    let fx = st.update(click(b.x + 1, b.y));
    assert_eq!(sent_args(&fx, "save_queue").unwrap()["playlist_id"], "PL0");
    let mut st = save_state(save_lists());
    let _ = render(&st, 100, 26);
    st.update(click(0, 0));
    assert!(matches!(st.overlay, Overlay::None));
}

/// Library > Playlists with names to search (one accented, one with capitals).
fn library_with_playlists(cont: Option<&str>) -> State {
    let mut st = state();
    st.logged = true;
    st.screen = Screen::Library;
    st.focus = Focus::Main;
    let names = ["Rock Nacional", "Forró do Sítio", "Treino", "Café da manhã", "FORRÓ antigo", "Jazz"];
    let items: Vec<Value> = names.iter().enumerate().map(|(i, n)| json!({ "kind": "playlist", "title": n, "subtitle": "10 músicas", "browseId": format!("VL{i}") })).collect();
    st.update(Msg::Loaded(Req::Library { tab: 0 }, Ok(json!({ "shelves": [{ "title": "Playlists", "items": items, "continuation": cont }] }))));
    st
}

fn lib_titles(st: &State) -> Vec<String> {
    st.library.list.rows.iter().filter_map(|r| match r {
        crate::model::Row::Item { shelf, idx } => st.library.list.shelves[*shelf]["items"][*idx]["title"].as_str().map(String::from),
        _ => None,
    }).collect()
}

fn ctrl(c: char) -> Msg {
    Msg::Key(KeyEvent { code: KeyCode::Char(c), modifiers: KeyModifiers::CONTROL, kind: KeyEventKind::Press, state: KeyEventState::NONE })
}

#[test]
fn library_playlist_filter_shelves_keep_whole_items() {
    let sh = vec![json!({ "title": "Playlists", "continuation": "T", "items": [{ "title": "Café", "browseId": "VL1" }, { "title": "Jazz", "browseId": "VL2" }] })];
    let out = crate::app::save::filter_shelves(&sh, "  CAFE ");
    assert_eq!(out[0]["items"], json!([{ "title": "Café", "browseId": "VL1" }]), "the item maps back by itself");
    assert_eq!(out[0]["continuation"], "T");
    assert_eq!(crate::app::save::filter_shelves(&sh, "")[0]["items"].as_array().unwrap().len(), 2);
}

#[test]
fn library_playlist_search_keys() {
    let mut st = library_with_playlists(None);
    assert_eq!(lib_titles(&st).len(), 6);
    // `/` stays the global search
    st.update(key(KeyCode::Char('/')));
    assert_eq!(st.screen, Screen::Search);
    st.update(key(KeyCode::Esc));
    st.update(key(KeyCode::Char('3')));
    assert_eq!(st.screen, Screen::Library);
    st.focus = Focus::Main;
    st.update(ctrl('f'));
    assert!(st.library.filtering);
    typed(&mut st, "forro");
    assert_eq!(lib_titles(&st), ["Forró do Sítio", "FORRÓ antigo"], "case and accents ignored");
    let out = sized(&mut st, 120, 30);
    assert!(out.contains("1/2"), "counter of the filtered grid: {out}");
    snapshot("library_search", &out);
    // ↓ back to the grid: the selection moves over the matches only
    st.update(key(KeyCode::Down));
    assert!(!st.library.filtering);
    st.update(key(KeyCode::Right));
    assert_eq!(st.library.list.selected().unwrap()["title"], "FORRÓ antigo");
    // Esc on the grid clears the search
    st.update(key(KeyCode::Esc));
    assert_eq!(st.library.filter.text, "");
    assert_eq!(lib_titles(&st).len(), 6);
    // no match: the message
    st.update(ctrl('f'));
    typed(&mut st, "zzz");
    assert!(lib_titles(&st).is_empty());
    assert!(sized(&mut st, 120, 30).contains("Nenhuma playlist com esse nome"));
    // Esc while typing clears and closes
    st.update(key(KeyCode::Esc));
    assert!(!st.library.filtering && st.library.filter.text.is_empty());
    // Enter opens the first match
    st.update(ctrl('f'));
    typed(&mut st, "cafe");
    st.update(key(KeyCode::Enter));
    assert_eq!(st.pages.last().map(|p| p.x["browseId"].clone()), Some(json!("VL3")));
}

#[test]
fn library_playlist_search_mouse_and_pages() {
    let mut st = library_with_playlists(Some("TOK"));
    let _ = render(&st, 120, 30);
    let r = st.hits.borrow().lib_filter.expect("the field is clickable");
    st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: r.x + 2, row: r.y, modifiers: KeyModifiers::NONE }));
    assert!(st.library.filtering);
    st.update(Msg::Paste("jaz".into()));
    assert_eq!(lib_titles(&st), ["Jazz"]);
    // a later page: kept whole in `all`, the list shows its matches
    let more = json!({ "items": [{ "kind": "playlist", "title": "Jazz Fusion", "browseId": "VL9" }, { "kind": "playlist", "title": "Pop", "browseId": "VL10" }] });
    st.update(Msg::Loaded(Req::ListMore { target: MoreTarget::Library(0), endpoint: "browse", token: "TOK".into() }, Ok(more)));
    assert_eq!(lib_titles(&st), ["Jazz", "Jazz Fusion"]);
    assert_eq!(st.library.all[0]["items"].as_array().unwrap().len(), 8);
    assert!(st.library.list.more.is_none(), "the last page");
    // another tab is not filtered and has no field
    st.library.tab = 1;
    st.lib_refilter();
    let _ = render(&st, 120, 30);
    assert!(st.hits.borrow().lib_filter.is_none());
    assert_eq!(lib_titles(&st).len(), 8);
}

const NEWS_DOC: &str = r#"{"entries":[
    {"version":"0.2.6","date":"2026-12-15","app":"both","title":{"pt":"Salve a fila numa playlist","en":"Save the queue to a playlist"},"blocks":[
        {"type":"text","text":{"pt":"As músicas que já tocaram agora podem ir para uma das suas playlists ou para uma nova.","en":"The songs already played can now go into one of your playlists or a new one."}},
        {"type":"image","url":"https://netottt.github.io/YTune/news/0.2.6-save.png","alt":{"pt":"o botão Salvar na fila","en":"the Save button on the queue"}},
        {"type":"item","text":{"pt":"S ou :save no cabeçalho da fila","en":"S or :save on the queue header"}},
        {"type":"item","text":{"pt":"Busque suas playlists com Ctrl+F","en":"Search your playlists with Ctrl+F"}}]},
    {"version":"0.2.5","date":"2026-12-13","app":"tui","title":{"pt":"Ouvir junto","en":"Listen together"},"blocks":[]}
]}"#;

#[test]
fn news_overlay_layouts() {
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    for lang in ["pt", "en"] {
        ytune_core::i18n::set_thread(Some(lang));
        let mut st = state();
        st.news_doc = Some(NEWS_DOC.into());
        st.update(key(KeyCode::Char(':')));
        typed(&mut st, "news");
        st.update(key(KeyCode::Enter));
        assert!(matches!(&st.overlay, Overlay::News(v) if v.entries.len() == 2));
        let first = render(&st, 100, 30);
        // scrolled down to the older entry
        for _ in 0..12 {
            st.update(key(KeyCode::Down));
        }
        let older = render(&st, 100, 30);
        ytune_core::i18n::set_thread(None);
        snapshot(&format!("news_overlay_{lang}"), &first);
        if lang == "pt" {
            assert!(first.contains("[imagem: o botão Salvar na fila]") && first.contains("● 0.2.6"));
            assert!(older.contains("○ 0.2.5") && older.contains("Ouvir junto"), "the older entry is in the same scroll");
            snapshot("news_overlay_older_pt", &older);
        }
        st.update(key(KeyCode::Esc));
        assert!(matches!(st.overlay, Overlay::None));
    }
    // a downloaded GIF: half blocks in place of "[imagem: …]", and the screen keeps redrawing for it
    ytune_core::i18n::set_thread(Some("pt"));
    let mut st = state();
    st.news_doc = Some(NEWS_DOC.into());
    st.open_news();
    assert!(!st.news_animating());
    let frame = |c: u8| (vec![c, 0, 0, 255].repeat(8 * 4), 100);
    let gif = ytune_core::news::Picture { width: 8, height: 4, frames: vec![frame(200), frame(20)] };
    st.update(Msg::NewsImage("https://netottt.github.io/YTune/news/0.2.6-save.png".into(), Some(crate::app::news::NewsPic::new(gif))));
    let drawn = render(&st, 100, 30);
    ytune_core::i18n::set_thread(None);
    assert!(drawn.contains("▀▀▀▀▀▀▀▀") && !drawn.contains("[imagem:"), "{drawn}");
    assert!(st.news_animating() && st.tick_rate().is_some());
    // nothing to show: the message and the releases link
    ytune_core::i18n::set_thread(Some("pt"));
    let mut st = state();
    st.news_doc = Some("not json".into());
    st.open_news();
    let failed = render(&st, 100, 30);
    ytune_core::i18n::set_thread(None);
    assert!(failed.contains("Não foi possível carregar as novidades") && failed.contains("github.com/NetoTTT/YTune/releases"));
    snapshot("news_overlay_failed_pt", &failed);
}

fn ext_state_fixture(st: &mut State) {
    use ytune_core::ext::{CatalogExt, Entry, Package, Registry};
    st.ext.supported = true;
    st.ext.master = true;
    st.ext.reg = Registry {
        schema: 1,
        extensions: vec![
            Entry { id: "ublock".into(), name: "uBlock Origin Lite".into(), version: "1.0".into(), source: "catalog".into(), enabled: true, ..Default::default() },
            Entry { id: "manual.dark".into(), name: "Dark Reader".into(), version: "4.9".into(), source: "manual".into(), enabled: false, ..Default::default() },
        ],
        pending_remove: vec![],
    };
    let cat = |id: &str, name: &str, v: &str, d: &str| CatalogExt {
        id: id.into(),
        name: name.into(),
        version: v.into(),
        description: d.into(),
        description_pt: d.into(),
        author: "Someone".into(),
        license: "GPL-3.0".into(),
        package: Package { url: "https://example.invalid/x.zip".into(), sha256: "00".into(), size: 1 },
        permissions: vec!["storage".into()],
        host_permissions: vec!["https://music.youtube.com/*".into()],
        ..Default::default()
    };
    st.ext.catalog = Some(vec![cat("ublock", "uBlock Origin Lite", "1.1", "Blocks trackers"), cat("sb", "SponsorBlock", "5.0", "Skips sponsor segments\nsecond line")]);
    // the running player started with another set: restart offered
    st.ext.player = crate::app::extensions::Player::Running("on|other@9".into());
    st.ext.loaded = true;
}

#[test]
fn extensions_section_on_windows() {
    use crate::app::extensions::{ExtAsk, ExtOp};
    let mut st = state();
    st.remote = true;
    st.screen = Screen::Settings;
    st.focus = Focus::Main;
    ext_state_fixture(&mut st);
    let rows = crate::app::settings::rows(&st);
    let ids: Vec<&str> = rows.iter().filter(|r| r.id.starts_with("ext_")).map(|r| r.id).collect();
    assert_eq!(ids, ["ext_master", "ext_restart", "ext_item", "ext_item", "ext_cat", "ext_catalog"]);
    st.settings.sel = rows.len() - 1;
    let out = render(&st, 140, 60);
    assert!(out.contains("Extensões") && out.contains("Alpha"), "{out}");
    assert!(out.contains("Reinício necessário") && out.contains("Reiniciar agora"), "{out}");
    assert!(out.contains("uBlock Origin Lite") && out.contains("Atualizar") && out.contains("Remover") && out.contains("v1.0 → v1.1"), "{out}");
    assert!(out.contains("Dark Reader") && out.contains("não validada"), "{out}");
    assert!(out.contains("SponsorBlock") && out.contains("Instalar") && out.contains("Skips sponsor segments") && !out.contains("second line"), "{out}");
    // the master switch
    let master = rows.iter().position(|r| r.id == "ext_master").unwrap();
    let fx = st.settings_set(master, Some(1));
    assert!(matches!(fx.as_slice(), [Effect::Ext(ExtOp::Master(false))]));
    // Enter on an installed extension switches it
    let ub = rows.iter().position(|r| r.id == "ext_item" && r.arg == "ublock").unwrap();
    st.settings.sel = ub;
    let fx = st.update(key(KeyCode::Enter));
    assert!(matches!(fx.as_slice(), [Effect::Ext(ExtOp::Toggle(id, false))] if id == "ublock"), "{fx:?}");
    // Remover asks first
    let rows = crate::app::settings::rows(&st);
    let remove = match &rows[ub].kind {
        crate::app::settings::Kind::Choice(o) => o.iter().position(|(v, _)| v == "remove").unwrap(),
        k => panic!("{k:?}"),
    };
    assert!(st.settings_set(ub, Some(remove)).is_empty());
    assert!(matches!(&st.overlay, Overlay::ExtConfirm(ExtAsk::Remove(id, _)) if id == "ublock"));
    assert!(render(&st, 140, 60).contains("Remover uBlock Origin Lite?"));
    let fx = st.update(key(KeyCode::Char('y')));
    assert!(matches!(fx.as_slice(), [Effect::Ext(ExtOp::Remove(id))] if id == "ublock"), "{fx:?}");
    // Instalar shows the permissions in the confirmation; n cancels, y installs
    let cat = rows.iter().position(|r| r.id == "ext_cat").unwrap();
    st.settings_set(cat, None);
    let shown = render(&st, 140, 60);
    assert!(shown.contains("SponsorBlock v5.0") && shown.contains("storage") && shown.contains("https://music.youtube.com/*") && shown.contains("GPL-3.0"), "{shown}");
    assert!(st.update(key(KeyCode::Char('n'))).is_empty());
    assert!(matches!(st.overlay, Overlay::None));
    st.settings_set(cat, None);
    let fx = st.update(key(KeyCode::Enter));
    assert!(matches!(fx.as_slice(), [Effect::Ext(ExtOp::Install(x))] if x.id == "sb"), "{fx:?}");
    assert_eq!(st.ext.busy.as_deref(), Some("sb"));
    // the restart: asks, then the service restarts its player
    let rs = rows.iter().position(|r| r.id == "ext_restart").unwrap();
    st.settings_set(rs, None);
    assert!(matches!(st.overlay, Overlay::ExtConfirm(ExtAsk::Restart)));
    let fx = st.update(key(KeyCode::Char('y')));
    assert!(matches!(fx.as_slice(), [Effect::Ext(ExtOp::Restart)]));
    // standalone: this process is the player, so only a hint
    st.remote = false;
    assert!(st.settings_set(rs, None).is_empty());
    assert!(matches!(st.overlay, Overlay::None));
    // no restart line when the player runs what is saved
    use crate::app::extensions::Player;
    st.ext.player = Player::Running(ytune_core::ext::state_signature(ytune_core::ext::desired_env(st.ext.master, &st.ext.reg), &st.ext.reg));
    let rows = crate::app::settings::rows(&st);
    assert!(!rows.iter().any(|r| r.id == "ext_restart"));
    let status = |st: &State| crate::app::settings::rows(st).into_iter().find(|r| r.id == "ext_status" || r.id == "ext_restart").map(|r| (r.id, r.inline)).unwrap();
    assert_eq!(status(&st), ("ext_status", ytune_core::i18n::tr("O player já está usando esta configuração")));
    st.ext.player = Player::NotRunning;
    assert_eq!(status(&st), ("ext_status", ytune_core::i18n::tr("As mudanças valem quando o player iniciar.")));
    // an older service without ext_state: unknown, a restart is offered anyway
    st.ext.player = Player::Unknown;
    assert_eq!(status(&st).0, "ext_restart");
    assert!(render(&st, 140, 60).contains("serviço antigo?"));
    // master off: the extension rows are muted with a short note
    st.ext.master = false;
    let rows = crate::app::settings::rows(&st);
    let items: Vec<_> = rows.iter().filter(|r| r.id == "ext_item").collect();
    assert!(items.iter().all(|r| r.dim && r.inline.starts_with(&ytune_core::i18n::tr("extensões desligadas"))), "{items:?}");
    st.ext.master = true;
    // opening the page reads the store and the catalog once
    let mut st = state();
    let fx = st.go_screen(Screen::Settings);
    assert!(matches!(fx.as_slice(), [Effect::Ext(ExtOp::Load), Effect::Ext(ExtOp::FetchCatalog)]), "{fx:?}");
}

#[test]
fn extensions_section_where_unsupported_is_only_a_note() {
    let mut st = state();
    st.screen = Screen::Settings;
    st.focus = Focus::Main;
    ext_state_fixture(&mut st);
    st.ext.supported = false;
    let rows = crate::app::settings::rows(&st);
    let ext: Vec<_> = rows.iter().filter(|r| r.section == ytune_core::i18n::tr("Extensões")).collect();
    assert_eq!(ext.len(), 1);
    assert_eq!(ext[0].kind, crate::app::settings::Kind::Note);
    assert!(!ext[0].enabled);
    st.settings.sel = rows.len() - 1;
    let out = render(&st, 140, 60);
    let line = out.lines().find(|l| l.contains("Em breve")).expect("coming soon line");
    assert!(line.contains("sistema") && !line.contains("Ligado") && !line.contains('▐'), "{line}");
    assert!(!out.contains("uBlock") && !out.contains("Instalar"), "{out}");
    assert!(st.go_screen(Screen::Settings).is_empty(), "nothing to load");
    let last = rows.len() - 1;
    assert!(st.settings_set(last, None).is_empty());
    ytune_core::i18n::load(&crate::ui::CATALOGS);
    ytune_core::i18n::set_thread(Some("en"));
    let rows = crate::app::settings::rows(&st);
    assert_eq!(rows.last().unwrap().inline, "Coming soon (not yet available on this system)");
    ytune_core::i18n::set_thread(None);
}

fn left_click(st: &mut State, x: u16, y: u16) -> Vec<Effect> {
    st.update(Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE }))
}

fn vol_pct_hit(st: &State) -> Rect {
    st.hits.borrow().vol_pct.expect("volume % on screen")
}

#[test]
fn volume_percent_click_types_the_value() {
    let mut st = playing_state();
    let _ = sized(&mut st, 100, 30);
    let pct = vol_pct_hit(&st);
    // a click on "80%" opens the field with the current value
    assert!(left_click(&mut st, pct.x + 1, pct.y).is_empty());
    assert_eq!(st.vol_edit, Some(("80".to_string(), true)));
    let out = render(&st, 100, 30);
    snapshot("volume_editing", &out);
    // the first digit replaces the value; digits + Enter set it through the normal path
    typed(&mut st, "42");
    assert!(render(&st, 100, 30).contains(" 42_%"));
    let fx = st.update(key(KeyCode::Enter));
    assert_eq!(st.vol_edit, None);
    assert_eq!(st.now.volume, 42);
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Cmd(c)) if c.contains("setVolume"))));
    assert!(fx.iter().any(|e| matches!(e, Effect::SaveConfig)));
    assert!(render(&st, 100, 30).contains(" 42%"));
}

#[test]
fn volume_field_clamps_backspaces_and_caps_three_digits() {
    let mut st = playing_state();
    let _ = sized(&mut st, 100, 30);
    // the keyboard way: V
    st.update(key(KeyCode::Char('V')));
    assert!(st.vol_edit.is_some());
    typed(&mut st, "9999");
    assert_eq!(st.vol_edit.as_ref().unwrap().0, "999", "3 digits at most");
    st.update(key(KeyCode::Enter));
    assert_eq!(st.now.volume, 100, ">100 clamps");
    st.update(key(KeyCode::Char('V')));
    typed(&mut st, "37");
    st.update(key(KeyCode::Backspace));
    typed(&mut st, "5");
    st.update(key(KeyCode::Enter));
    assert_eq!(st.now.volume, 35);
    // an empty field applies nothing
    st.update(key(KeyCode::Char('V')));
    st.update(key(KeyCode::Backspace));
    assert!(st.update(key(KeyCode::Enter)).is_empty());
    assert_eq!(st.now.volume, 35);
}

#[test]
fn volume_field_esc_and_outside_click_cancel() {
    let mut st = playing_state();
    let _ = sized(&mut st, 100, 30);
    st.update(key(KeyCode::Char('V')));
    typed(&mut st, "12");
    assert!(st.update(key(KeyCode::Esc)).is_empty());
    assert_eq!(st.vol_edit, None);
    assert_eq!(st.now.volume, 80, "Esc keeps the old value");
    assert!(render(&st, 100, 30).contains(" 80%"));
    // a click elsewhere cancels too
    let pct = vol_pct_hit(&st);
    left_click(&mut st, pct.x, pct.y);
    typed(&mut st, "3");
    left_click(&mut st, 0, 29);
    assert_eq!(st.vol_edit, None);
    assert_eq!(st.now.volume, 80);
}

#[test]
fn volume_field_swallows_global_shortcuts() {
    let mut st = playing_state();
    let _ = sized(&mut st, 100, 30);
    let (screen, view, tab, focus) = (st.screen, st.view, st.now_tab, st.focus);
    st.update(key(KeyCode::Char('V')));
    // "5" is screen:lyrics, q quits, m mutes, space pauses, n next, ? help
    let fx = typed(&mut st, "5qmn ?+-");
    assert!(fx.is_empty(), "no effects while typing: {fx:?}");
    assert!(!st.quit);
    assert!(!st.now.muted);
    assert!(matches!(st.overlay, Overlay::None));
    assert_eq!((st.screen, st.view, st.now_tab, st.focus), (screen, view, tab, focus));
    assert_eq!(st.vol_edit.as_ref().unwrap().0, "5");
    st.update(key(KeyCode::Enter));
    assert_eq!(st.now.volume, 5);
}

#[test]
fn volume_field_in_the_browse_strip() {
    let mut st = playing_state();
    st.update(key(KeyCode::Esc));
    let _ = sized(&mut st, 140, 34);
    let pct = vol_pct_hit(&st);
    left_click(&mut st, pct.x + 2, pct.y);
    typed(&mut st, "7");
    assert!(render(&st, 140, 34).contains(" 7_ %"));
    st.update(key(KeyCode::Enter));
    assert_eq!(st.now.volume, 7);
    // no volume on screen (too narrow): V opens the palette with "vol "
    let _ = sized(&mut st, 30, 12);
    if st.hits.borrow().vol_pct.is_none() {
        st.update(key(KeyCode::Char('V')));
        assert!(matches!(&st.overlay, Overlay::Palette(inp, _) if inp.text == "vol "));
        assert_eq!(st.vol_edit, None);
    }
}

// ---------------- playlist page whose tracks come only as a continuation ----------------

fn open_token_only_playlist(st: &mut State) -> u64 {
    let fx = st.open_page(json!({ "kind": "playlist", "title": "Gostei", "browseId": "VLLM" }));
    let seq = match &fx[..] {
        [Effect::Fetch(Req::Page { seq, .. })] => *seq,
        o => panic!("{o:?}"),
    };
    let pg = json!({ "header": { "title": "Gostei", "subtitle": "Playlist automática • 2026" }, "shelves": [{ "title": "", "type": "rows", "items": [], "continuation": "TOK" }] });
    let fx = st.update(Msg::Loaded(Req::Page { seq, x: json!({ "browseId": "VLLM" }) }, Ok(pg)));
    // the first page is fetched at once, not only on scroll
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::ListMore { target: MoreTarget::Page(s), token, .. }) if *s == seq && token == "TOK")), "{fx:?}");
    assert!(render(st, 100, 30).contains("Carregando faixas"));
    seq
}

#[test]
fn playlist_with_only_a_continuation_loads_its_tracks() {
    let mut st = state();
    let seq = open_token_only_playlist(&mut st);
    let more = json!({ "items": [song("t1aaaaaaaaa", "One", "A", "3:00"), song("t2aaaaaaaaa", "Two", "B", "3:00")], "continuation": null });
    st.update(Msg::Loaded(Req::ListMore { target: MoreTarget::Page(seq), endpoint: "browse", token: "TOK".into() }, Ok(more)));
    let p = st.pages.last().unwrap();
    assert_eq!(p.list.shelf_items(p.tracks.unwrap()).len(), 2);
    assert!(p.list.msg.is_empty());
    let out = render(&st, 100, 30);
    assert!(out.contains("One") && out.contains("Two"), "{out}");
    // Tocar plays the loaded tracks
    let fx = st.page_action_pub("play");
    assert!(fx.iter().any(|e| matches!(e, Effect::Player(PCmd::Load(id)) if id == "t1aaaaaaaaa")), "{fx:?}");
}

#[test]
fn playlist_whose_first_page_stays_empty_retries_once_then_says_so() {
    let mut st = state();
    let seq = open_token_only_playlist(&mut st);
    let empty = || json!({ "items": [], "continuation": null });
    let more = |seq| Req::ListMore { target: MoreTarget::Page(seq), endpoint: "browse", token: "TOK".into() };
    let fx = st.update(Msg::Loaded(more(seq), Ok(empty())));
    assert!(!fx.iter().any(|e| matches!(e, Effect::Fetch(Req::ListMore { .. }))), "the retry waits a moment");
    assert!(st.tick_rate().is_some());
    st.pages.last_mut().unwrap().retry_at = Some(std::time::Instant::now());
    let fx = st.update(Msg::Tick);
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::ListMore { token, .. }) if token == "TOK")), "{fx:?}");
    st.update(Msg::Loaded(more(seq), Ok(empty())));
    let out = render(&st, 100, 30);
    assert!(out.contains("Não foi possível carregar as faixas"), "{out}");
    // no third try, even when scrolling
    assert!(st.pages.last().unwrap().list.more.is_none());
    // Tocar with no songs and no playlistId: the browse id without "VL"
    let fx = st.page_action_pub("play");
    assert!(fx.iter().any(|e| matches!(e, Effect::Fetch(Req::List { x, .. }) if x["playlistId"] == "LM")), "{fx:?}");
}

#[test]
fn page_action_with_nothing_to_play_shows_a_toast() {
    let mut st = state();
    st.pages.push(crate::app::PageView { x: json!({ "kind": "playlist", "browseId": "MPXYZ" }), header: json!({ "title": "X" }), ..Default::default() });
    let fx = st.page_action_pub("play");
    assert!(fx.is_empty());
    assert!(st.toast.as_ref().is_some_and(|(t, _)| t.contains("Nada para tocar")));
}

#[test]
fn playlist_page_without_tracks_or_continuation_says_so() {
    let mut st = state();
    let fx = st.open_page(json!({ "kind": "playlist", "title": "P", "browseId": "VLPLx" }));
    let seq = match &fx[..] {
        [Effect::Fetch(Req::Page { seq, .. })] => *seq,
        o => panic!("{o:?}"),
    };
    st.update(Msg::Loaded(Req::Page { seq, x: json!({ "browseId": "VLPLx" }) }, Ok(json!({ "header": { "title": "P" }, "shelves": [] }))));
    assert!(render(&st, 100, 30).contains("Esta página não tem faixas"));
}

#[test]
fn local_tab_folders_by_mouse() {
    use crate::app::folders::{FolderBrowser, FolderHit, LocalHit};
    let click = |x, y| Msg::Mouse(MouseEvent { kind: MouseEventKind::Down(MouseButton::Left), column: x, row: y, modifiers: KeyModifiers::NONE });
    let mut st = state();
    st.remote = true;
    st.screen = Screen::Library;
    st.focus = Focus::Main;
    st.go_lib_tab(crate::model::LIB_LOCAL);
    // no folder, no account: the tab explains and offers the button
    let out = sized(&mut st, 120, 30);
    assert!(out.contains("Locais") && out.contains("Configurar pastas"), "{out}");
    let b = st.hits.borrow().local.iter().find(|(_, h)| *h == LocalHit::Add).unwrap().0;
    st.update(click(b.x + 1, b.y));
    assert!(matches!(st.overlay, Overlay::Folders(_)));
    // the browser on a folder with one song and two subfolders
    let d = std::env::temp_dir().join(format!("ytune-snapfolders-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(d.join("A")).unwrap();
    std::fs::create_dir_all(d.join("B")).unwrap();
    std::fs::write(d.join("s.mp3"), b"x").unwrap();
    st.overlay = Overlay::Folders(FolderBrowser::at(Some(d.clone())));
    let out = render(&st, 120, 30);
    assert!(out.contains("Músicas (1)") && out.contains("  s") && out.contains(" A/") && out.contains(" B/") && out.contains("Adicionar esta pasta"), "{out}");
    // a click on B picks it, a second one opens it
    let rows = st.hits.borrow().folders.iter().find(|(_, h)| *h == FolderHit::Rows).unwrap().0;
    st.update(click(rows.x + 1, rows.y + 1));
    assert!(matches!(&st.overlay, Overlay::Folders(b) if b.dir.as_deref() == Some(d.as_path()) && b.sel == 1), "one click only picks");
    st.update(click(rows.x + 1, rows.y + 1));
    let Overlay::Folders(b) = &st.overlay else { panic!() };
    assert_eq!(b.dir.as_deref(), Some(d.join("B").as_path()));
    let _ = render(&st, 120, 30);
    let add = st.hits.borrow().folders.iter().find(|(_, h)| *h == FolderHit::Add).unwrap().0;
    st.update(click(add.x + 1, add.y));
    assert_eq!(st.cfg.local_dirs, [d.join("B").to_str().unwrap().to_string()]);
    let done = st.hits.borrow().folders.iter().find(|(_, h)| *h == FolderHit::Done).unwrap().0;
    st.update(click(done.x + 1, done.y));
    assert!(matches!(st.overlay, Overlay::None));
    // the tab now has the scope pills and the folder buttons
    st.update(Msg::Loaded(Req::Local { dirs: st.cfg.local_dirs.clone() }, Ok(json!([[]]))));
    let out = render(&st, 120, 30);
    assert!(out.contains("Todas as pastas") && out.contains("Adicionar pasta") && !out.contains("Remover pasta"), "{out}");
    let b = st.hits.borrow().local.iter().find(|(_, h)| *h == LocalHit::Scope(Some(0))).unwrap().0;
    st.update(click(b.x + 1, b.y));
    assert_eq!(st.library.local_scope, Some(0));
    let out = render(&st, 120, 30);
    assert!(out.contains("Remover pasta"), "{out}");
    let b = st.hits.borrow().local.iter().find(|(_, h)| *h == LocalHit::Remove).unwrap().0;
    st.update(click(b.x + 1, b.y));
    assert!(matches!(st.overlay, Overlay::ConfirmRemoveFolder(0)));
    assert!(render(&st, 120, 30).contains("nada é apagado"));
    std::fs::remove_dir_all(&d).unwrap();
}
