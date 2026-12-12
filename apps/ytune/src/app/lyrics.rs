// Lyrics.
use super::*;

impl App {
    // ---------------- lyrics ----------------

    pub fn set_np_tab(self: &Rc<Self>, i: i32) {
        self.ui.set_np_tab(i);
        log("np-tab", json!({ "tab": i }));
        if i == 1 {
            self.load_lyrics();
        }
        self.lyrics_clock();
    }

    /// Fetches the lyrics of the current track (only while the "Letra" tab is open).
    pub(super) fn load_lyrics(self: &Rc<Self>) {
        let vid = self.st.borrow().want.clone();
        if vid.is_empty() {
            self.ui.set_lyrics_msg(tr("Toque uma música para ver a letra.").into());
            return;
        }
        if self.lyr.borrow().vid == vid {
            return;
        }
        *self.lyr.borrow_mut() = Lyr { vid: vid.clone(), cur: -1, ..Default::default() };
        self.lyrics_model.set_vec(vec![]);
        self.ui.set_lyrics_source("".into());
        self.ui.set_lyrics_synced(false);
        self.ui.set_lyrics_msg(tr("Carregando letra…").into());
        let api = self.api.clone();
        let fallback = self.ui.get_lyrics_fallback();
        let track = {
            let st = self.st.borrow();
            let x = st.idx.and_then(|i| st.queue.get(i)).filter(|x| x["videoId"].as_str() == Some(vid.as_str())).cloned().unwrap_or(Value::Null);
            let mut t = ytune_core::item::track_of(&vid, &x);
            if t.duration <= 0.0 {
                t.duration = st.dur;
            }
            t
        };
        let t0 = Instant::now();
        let v2 = vid.clone();
        bg(
            move || -> Result<Value, String> {
                api.lyrics_for(&v2, &track, fallback)
            },
            move |app, r| {
                if app.lyr.borrow().vid != vid {
                    return;
                }
                match r {
                    Ok(l) if l["instrumental"] == true => {
                        log("lyrics", json!({ "id": vid, "ms": t0.elapsed().as_millis(), "instrumental": true }));
                        app.ui.set_lyrics_msg(tr("Instrumental").into());
                    }
                    Ok(l) if !l.is_null() => {
                        let lines = l["lines"].as_array().cloned().unwrap_or_default();
                        let synced = l["synced"] == true;
                        log("lyrics", json!({ "id": vid, "ms": t0.elapsed().as_millis(), "synced": synced, "lines": lines.len(), "source": l["source"] }));
                        let st = if synced { 2 } else { 3 };
                        app.lyrics_model.set_vec(lines.iter().map(|x| LyricLine { text: x["t"].as_str().unwrap_or("").trim().into(), st }).collect::<Vec<_>>());
                        {
                            let mut lyr = app.lyr.borrow_mut();
                            lyr.lines = lines;
                            lyr.synced = synced;
                            lyr.cur = -1;
                        }
                        app.ui.set_lyrics_synced(synced);
                        app.ui.set_lyrics_source(if l["provider"] == "lrclib" { tr("Letra: LRCLIB").into() } else { s(&l["source"]) });
                        app.ui.set_lyrics_msg("".into());
                        app.ui.set_lyrics_y(0.0);
                        app.lyrics_clock();
                    }
                    Ok(_) => {
                        log("lyrics", json!({ "id": vid, "ms": t0.elapsed().as_millis(), "none": true }));
                        app.ui.set_lyrics_msg(tr(if fallback { "Não encontramos a letra desta música." } else { "Esta música não tem letra no YouTube Music." }).into());
                    }
                    Err(e) => {
                        log("error", json!({ "where": "lyrics", "e": e }));
                        app.lyr.borrow_mut().vid.clear();
                        app.ui.set_lyrics_msg(tr("Não deu para carregar a letra.").into());
                    }
                }
            },
        );
    }

    /// Synced lyrics: a 200 ms clock (only while the lyrics are on screen) that highlights the line
    /// being sung and scrolls it to ~1/3 of the panel.
    pub(super) fn lyrics_clock(self: &Rc<Self>) {
        let on = self.ui.get_expanded() && self.ui.get_np_tab() == 1 && self.lyr.borrow().synced;
        if !on {
            self.lyr_timer.stop();
            return;
        }
        if self.lyr_timer.running() {
            return;
        }
        self.lyr_timer.start(TimerMode::Repeated, Duration::from_millis(200), || with_app(|a| a.lyrics_tick()));
        self.lyrics_tick();
    }

    pub(super) fn lyrics_tick(self: &Rc<Self>) {
        if !(self.ui.get_expanded() && self.ui.get_np_tab() == 1 && self.lyr.borrow().synced) {
            self.lyr_timer.stop();
            return;
        }
        let ms = {
            let st = self.st.borrow();
            if st.want != self.lyr.borrow().vid {
                return;
            }
            let extra = if st.playing && !st.ad { st.t_at.map(|t| t.elapsed().as_secs_f64().min(1.5)).unwrap_or(0.0) } else { 0.0 };
            ((st.t + extra) * 1000.0) as i64
        };
        let (cur, old, heights) = {
            let lyr = self.lyr.borrow();
            let cur = lyr.lines.iter().rposition(|l| l["ms"].as_i64().map(|m| m <= ms).unwrap_or(false)).map(|i| i as i32).unwrap_or(-1);
            let heights: f32 = lyr.lines.iter().take(cur.max(0) as usize).map(|l| if l["t"].as_str().unwrap_or("").trim().is_empty() { LYR_GAP } else { LYR_LINE }).sum();
            (cur, lyr.cur, heights)
        };
        if cur == old {
            return;
        }
        self.lyr.borrow_mut().cur = cur;
        for i in 0..self.lyrics_model.row_count() {
            let mut r = self.lyrics_model.row_data(i).unwrap();
            let want = match (i as i32).cmp(&cur) {
                std::cmp::Ordering::Less => 0,
                std::cmp::Ordering::Equal => 1,
                std::cmp::Ordering::Greater => 2,
            };
            if r.st != want {
                r.st = want;
                self.lyrics_model.set_row_data(i, r);
            }
        }
        // Panel height ~ window - player bar - paddings - tab row.
        let h = self.ui.window().size().to_logical(self.ui.window().scale_factor()).height;
        let panel = (h - 92.0 - 60.0 - 56.0).max(200.0);
        let y = if cur < 0 { 0.0 } else { -(LYR_PAD + heights - panel * 0.33).max(0.0) };
        self.ui.set_lyrics_y(y);
        log("lyric-line", json!({ "i": cur, "ms": ms, "y": y }));
    }
}
