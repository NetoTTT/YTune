// Copy link, item actions.
use super::*;

impl App {
    /// "Copiar link": page -1 = queue row `ii`, -2 = the playing track, else a page item.
    pub fn copy_link(&self, which: i32, si: usize, ii: usize) {
        let link = match which {
            -2 => {
                let st = self.st.borrow();
                let w = st.want.clone();
                match st.queue.iter().find(|x| x["videoId"].as_str() == Some(w.as_str())) {
                    Some(x) => item_link(x),
                    None => (!w.is_empty() && !ytune_core::item::is_local_id(&w)).then(|| format!("https://music.youtube.com/watch?v={w}")),
                }
            }
            -1 => self.st.borrow().queue.get(ii).and_then(item_link),
            _ => self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).and_then(item_link)),
        };
        let Some(link) = link else { return };
        log("copy-link", json!({ "link": link }));
        self.toast(&if set_clipboard(&link) { tr("Link copiado") } else { tr("Não deu para copiar o link") });
    }

    /// A click on the big now-playing title: "Title - Artist" to the clipboard.
    pub fn copy_title(&self) {
        if self.st.borrow().ad {
            return;
        }
        let title = self.ui.get_now_title().to_string();
        let Some(text) = title_text(&title, &self.ui.get_now_artist()) else { return };
        log("copy-title", json!({ "len": text.chars().count() }));
        self.toast(&if set_clipboard(&text) { trf("Copiado: {}", &[title.trim()]) } else { tr("Não deu para copiar o título") });
    }

    /// Click on a shelf item: songs play (with their radio; on an album/playlist page,
    /// the page's track list), everything else opens its page.
    pub fn activate(self: &Rc<Self>, which: i32, si: usize, ii: usize) {
        let Some(x) = self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).cloned()) else { return };
        log("activate", json!({ "page": which, "shelf": si, "item": ii, "kind": x["kind"], "title": x["title"] }));
        // Library > Locais: the shown songs, from this one, in the service's local queue
        if which == LIBRARY && self.on_local_tab() {
            let songs = self.page(which).data.borrow()[si]["items"].as_array().cloned().unwrap_or_default();
            return self.play_local(songs, ii);
        }
        // a plain guest's song click is a send; a DJ's is asked like the host's (below)
        if x["kind"] == "song" && self.following() && !self.together.borrow().asks_pick {
            return self.pick_for_host(&x);
        }
        if x["kind"] == "song" {
            let tracks_si = self.detail_meta.borrow()["tracks"].as_i64().unwrap_or(-1);
            let from_list = (which == DETAIL && tracks_si == si as i64) || (which == LIBRARY && self.st.borrow().lib_tab == 1);
            if from_list {
                let songs = self.page(which).data.borrow()[si]["items"].as_array().cloned().unwrap_or_default();
                // a host whose room plays its queue: play now or add to the room queue
                let s2 = songs.clone();
                if self.ask_pick(x.clone(), move |app| app.play_tracks(s2, ii, false)) {
                    return;
                }
                return self.play_tracks(songs, ii, false);
            }
            let x2 = x.clone();
            if self.ask_pick(x.clone(), move |app| app.start_radio(x2)) {
                return;
            }
            self.start_radio(x);
        } else if x["browseId"].is_string() {
            self.open_page(x, true);
        } else {
            let x2 = x.clone();
            if self.ask_pick(x.clone(), move |app| app.play_list(x2)) {
                return;
            }
            self.play_list(x);
        }
    }

    /// Play overlay on a card: plays without opening the page.
    pub fn play_item(self: &Rc<Self>, which: i32, si: usize, ii: usize) {
        let Some(x) = self.page(which).data.borrow().get(si).and_then(|sh| sh["items"].get(ii).cloned()) else { return };
        log("play-item", json!({ "page": which, "kind": x["kind"], "title": x["title"] }));
        if which == LIBRARY && self.on_local_tab() {
            return self.activate(which, si, ii);
        }
        // a plain guest's song click is a send; a DJ's is asked like the host's (below)
        if x["kind"] == "song" && self.following() && !self.together.borrow().asks_pick {
            return self.pick_for_host(&x);
        }
        let x2 = x.clone();
        let song = x["kind"] == "song";
        if self.ask_pick(x.clone(), move |app| if song { app.start_radio(x2) } else { app.play_list(x2) }) {
            return;
        }
        if song {
            self.start_radio(x);
        } else {
            self.play_list(x);
        }
    }

    /// Queue = `tracks` (from a page), starting at `i`; `shuffled` shuffles them first.
    pub fn play_tracks(self: &Rc<Self>, tracks: Vec<Value>, i: usize, shuffled: bool) {
        let mut q: Vec<Value> = tracks.into_iter().filter(|t| t["kind"] == "song").collect();
        if q.is_empty() {
            return;
        }
        let first = q.get(i).cloned();
        if shuffled {
            shuffle(&mut q);
        }
        let q = self.prep_queue(q, &[]);
        let start = if shuffled { 0 } else { first.and_then(|f| q.iter().position(|x| x["videoId"] == f["videoId"])).unwrap_or(0) };
        {
            let mut st = self.st.borrow_mut();
            st.gen += 1;
        }
        log("tracks", json!({ "len": q.len(), "start": start, "shuffle": shuffled }));
        self.set_queue(q, start, None);
        self.play_index(start);
    }
}

/// What "copy the title" puts on the clipboard: "Title - Artist" (just the title without an
/// artist); None when nothing is playing.
pub fn title_text(title: &str, artist: &str) -> Option<String> {
    let (t, a) = (title.trim(), artist.trim());
    if t.is_empty() {
        return None;
    }
    Some(if a.is_empty() { t.to_string() } else { format!("{t} - {a}") })
}

#[cfg(test)]
mod title_tests {
    use super::title_text;

    #[test]
    fn title_and_artist() {
        assert_eq!(title_text("The Meaning of Love", "Depeche Mode").as_deref(), Some("The Meaning of Love - Depeche Mode"));
        assert_eq!(title_text(" Solo ", " ").as_deref(), Some("Solo"));
        assert_eq!(title_text("", "X"), None);
    }
}
