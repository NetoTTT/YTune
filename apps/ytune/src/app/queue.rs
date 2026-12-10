// Queue: starting playlists and radios.
use super::*;

impl App {
    // ---------------- queue ----------------

    /// Applies "Preferir música/clipe" (swap to the counterpart version when YouTube gives one), drops
    /// banned tracks, and removes duplicates (same normalized title + artist, or same id) keeping the
    /// preferred version. `existing` is the part of the queue already shown (only used for dedupe).
    pub(super) fn prep_queue(&self, q: Vec<Value>, existing: &[Value]) -> Vec<Value> {
        let (pref_video, banned) = {
            let st = self.st.borrow();
            (st.prefer_video, st.banned.clone())
        };
        let mut out: Vec<Value> = Vec::new();
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut ids: HashSet<String> = existing.iter().filter_map(|x| x["videoId"].as_str().map(String::from)).collect();
        let old_keys: HashSet<String> = existing.iter().map(norm_key).collect();
        let (mut swapped, mut dups, mut ban) = (0, 0, 0);
        for mut x in q {
            if let Some(alt) = x.get("alt").cloned() {
                if alt.is_object() && is_video(&alt) == pref_video && is_video(&x) != pref_video {
                    let mut a = alt;
                    let mut prim = x.clone();
                    prim.as_object_mut().map(|o| o.remove("alt"));
                    a["alt"] = prim;
                    if a["thumb"].is_null() {
                        a["thumb"] = x["thumb"].clone();
                    }
                    x = a;
                    swapped += 1;
                }
            }
            let id = x["videoId"].as_str().unwrap_or("").to_string();
            if banned.contains(&id) || x["alt"]["videoId"].as_str().map(|a| banned.contains(a)).unwrap_or(false) {
                ban += 1;
                continue;
            }
            if !ids.insert(id) {
                dups += 1;
                continue;
            }
            let k = norm_key(&x);
            if k.len() > 1 && old_keys.contains(&k) {
                dups += 1;
                continue;
            }
            match keys.get(&k) {
                Some(&j) if k.len() > 1 => {
                    dups += 1;
                    // Keep the version matching the preference.
                    if is_video(&out[j]) != pref_video && is_video(&x) == pref_video {
                        out[j] = x;
                    }
                }
                _ => {
                    keys.insert(k, out.len());
                    out.push(x);
                }
            }
        }
        log("queue-prep", json!({ "in": out.len() + dups + ban, "out": out.len(), "swapped": swapped, "dups": dups, "banned": ban,
            "prefer": if pref_video { "OMV" } else { "ATV" },
            "types": out.iter().map(|x| x["mvt"].as_str().unwrap_or("?")).collect::<Vec<_>>().join(",") }));
        out
    }

    /// New queue. With shuffle on, everything after `idx` is shuffled (the order is kept to restore).
    pub(super) fn set_queue(&self, mut q: Vec<Value>, idx: usize, cont: Option<String>) {
        let shuffled = self.st.borrow().shuffle;
        if shuffled {
            self.st.borrow_mut().unshuffled = Some(q.clone());
            if idx + 1 < q.len() {
                shuffle(&mut q[idx + 1..]);
            }
        } else {
            self.st.borrow_mut().unshuffled = None;
        }
        self.load_queue(q, idx, cont);
    }

    /// Replaces the queue as given (no shuffle bookkeeping).
    pub(super) fn load_queue(&self, q: Vec<Value>, idx: usize, cont: Option<String>) {
        let rows: Vec<Item> = q.iter().map(|x| self.item(x, ROW)).collect();
        self.queue_model.set_vec(rows);
        {
            let mut st = self.st.borrow_mut();
            st.queue = q;
            st.cont = cont;
            st.idx = Some(idx);
        }
        self.push_queue(true);
        self.sync_next();
    }

    /// Index that plays after the current one. `auto` = the track ended by itself (repeat one replays it).
    pub(super) fn next_index(&self, auto: bool) -> Option<usize> {
        let st = self.st.borrow();
        let i = st.idx?;
        let n = st.queue.len();
        if auto && st.repeat == 2 {
            return Some(i);
        }
        if i + 1 < n {
            Some(i + 1)
        } else if st.repeat >= 1 && n > 0 {
            Some(0)
        } else {
            None
        }
    }

    /// Tells the bridge which track comes next, so it can switch right at the end of the current one
    /// (before YouTube Music's own autoplay starts its pick).
    /// At the very end of the queue the app restarts the last track with a fresh radio, so
    /// that track is the "next" one.
    pub(super) fn sync_next(&self) {
        // client mode: the service, which advances the queue, tells the bridge itself
        if service::queue_remote() {
            return;
        }
        let j = self.next_index(true).or(self.st.borrow().idx);
        let id = j.and_then(|j| self.st.borrow().queue.get(j).and_then(|x| x["videoId"].as_str().map(String::from))).unwrap_or_default();
        self.cmd(&format!("{{op:'setNext',id:{}}}", serde_json::to_string(&id).unwrap()));
    }
}
