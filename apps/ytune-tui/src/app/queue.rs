// Queue and radio rules, a faithful UI-free port of the GUI's queue.rs / queue_edit.rs.
use crate::model::{is_video, norm_key};
use serde_json::Value;
use std::collections::{HashMap, HashSet};

#[derive(Default, Debug)]
pub struct Queue {
    pub items: Vec<Value>,
    pub idx: Option<usize>,
    pub cont: Option<String>,
    pub unshuffled: Option<Vec<Value>>,
    pub shuffle: bool,
    /// 0 off, 1 all, 2 one
    pub repeat: u8,
    pub loading_more: bool,
    /// Bumped on every new queue: late answers for an older one are dropped.
    pub gen: u64,
    pub prefer_video: bool,
    pub banned: HashSet<String>,
}

/// What "next"/"previous" leads to.
#[derive(Debug, PartialEq)]
pub enum Step {
    Play(usize),
    /// End of the queue: a fresh radio from this track.
    Radio(Value),
    Nothing,
}

/// Small xorshift shuffle: order only has to look random.
pub fn shuffle<T>(v: &mut [T]) {
    let mut x = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(1) | 1;
    for i in (1..v.len()).rev() {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        v.swap(i, (x % (i as u64 + 1)) as usize);
    }
}

fn vid(x: &Value) -> String {
    x["videoId"].as_str().unwrap_or("").to_string()
}

impl Queue {
    /// Preferred version (song/clip), banned tracks out, duplicates out (same id or same title+artist).
    pub fn prep(&self, q: Vec<Value>, existing: &[Value]) -> Vec<Value> {
        let pref_video = self.prefer_video;
        let mut out: Vec<Value> = Vec::new();
        let mut keys: HashMap<String, usize> = HashMap::new();
        let mut ids: HashSet<String> = existing.iter().filter_map(|x| x["videoId"].as_str().map(String::from)).collect();
        let old_keys: HashSet<String> = existing.iter().map(norm_key).collect();
        for mut x in q {
            if let Some(alt) = x.get("alt").cloned() {
                if alt.is_object() && is_video(&alt) == pref_video && is_video(&x) != pref_video {
                    let mut a = alt;
                    let mut prim = x.clone();
                    if let Some(o) = prim.as_object_mut() {
                        o.remove("alt");
                    }
                    a["alt"] = prim;
                    if a["thumb"].is_null() {
                        a["thumb"] = x["thumb"].clone();
                    }
                    x = a;
                }
            }
            let id = vid(&x);
            if self.banned.contains(&id) || x["alt"]["videoId"].as_str().map(|a| self.banned.contains(a)).unwrap_or(false) {
                continue;
            }
            if !ids.insert(id) {
                continue;
            }
            let k = norm_key(&x);
            if k.len() > 1 && old_keys.contains(&k) {
                continue;
            }
            match keys.get(&k) {
                Some(&j) if k.len() > 1 => {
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
        out
    }

    /// New queue; with shuffle on, everything after `idx` is shuffled.
    pub fn set(&mut self, mut q: Vec<Value>, idx: usize, cont: Option<String>) {
        if self.shuffle {
            self.unshuffled = Some(q.clone());
            if idx + 1 < q.len() {
                shuffle(&mut q[idx + 1..]);
            }
        } else {
            self.unshuffled = None;
        }
        self.load(q, idx, cont);
    }

    pub fn load(&mut self, q: Vec<Value>, idx: usize, cont: Option<String>) {
        self.items = q;
        self.cont = cont;
        self.idx = Some(idx);
    }

    pub fn current(&self) -> Option<&Value> {
        self.idx.and_then(|i| self.items.get(i))
    }

    /// Index that plays after the current one; `auto` = the track ended by itself (repeat one replays).
    pub fn next_index(&self, auto: bool) -> Option<usize> {
        let i = self.idx?;
        let n = self.items.len();
        if auto && self.repeat == 2 {
            return Some(i);
        }
        if i + 1 < n {
            Some(i + 1)
        } else if self.repeat >= 1 && n > 0 {
            Some(0)
        } else {
            None
        }
    }

    /// Id the bridge switches to at the end of the current track (the last one again at the end of
    /// the queue, where the app starts a radio).
    pub fn next_id(&self) -> String {
        self.next_index(true).or(self.idx).and_then(|j| self.items.get(j)).map(vid).unwrap_or_default()
    }

    pub fn step(&self, d: isize, auto: bool) -> Step {
        let Some(i) = self.idx else { return Step::Nothing };
        let n = self.items.len();
        let j = if d > 0 {
            self.next_index(auto)
        } else if i > 0 {
            Some(i - 1)
        } else if self.repeat >= 1 && n > 0 {
            Some(n - 1)
        } else {
            None
        };
        match j {
            Some(j) => Step::Play(j),
            None if d > 0 => self.items.get(i).cloned().map(Step::Radio).unwrap_or(Step::Nothing),
            None => Step::Nothing,
        }
    }

    /// Moves items[from] to `to`; the playing index follows its track.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        let n = self.items.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        let x = self.items.remove(from);
        self.items.insert(to, x);
        if let Some(i) = self.idx {
            self.idx = Some(if i == from {
                to
            } else if from < i && to >= i {
                i - 1
            } else if from > i && to <= i {
                i + 1
            } else {
                i
            });
        }
        true
    }

    /// Removes items[i] (never the playing track).
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.items.len() || self.idx == Some(i) {
            return false;
        }
        let x = self.items.remove(i);
        if let Some(c) = self.idx {
            if i < c {
                self.idx = Some(c - 1);
            }
        }
        if let Some(u) = self.unshuffled.as_mut() {
            if let Some(p) = u.iter().position(|y| y["videoId"] == x["videoId"]) {
                u.remove(p);
            }
        }
        true
    }

    /// Everything but the playing track.
    pub fn clear(&mut self) {
        let cur = self.current().cloned();
        self.unshuffled = None;
        self.cont = None;
        match cur {
            Some(c) => self.load(vec![c], 0, None),
            None => {
                self.items.clear();
                self.idx = None;
            }
        }
    }

    pub fn toggle_shuffle(&mut self) {
        self.shuffle = !self.shuffle;
        if self.items.is_empty() {
            return;
        }
        let idx = self.idx.unwrap_or(0);
        let cont = self.cont.clone();
        let q = self.items.clone();
        if self.shuffle {
            let mut nq = q.clone();
            if idx + 1 < nq.len() {
                shuffle(&mut nq[idx + 1..]);
            }
            self.unshuffled = Some(q);
            self.load(nq, idx, cont);
        } else if let Some(orig) = self.unshuffled.take() {
            let have: HashSet<String> = q.iter().map(vid).collect();
            let mut nq: Vec<Value> = orig.into_iter().filter(|x| have.contains(&vid(x))).collect();
            let inq: HashSet<String> = nq.iter().map(vid).collect();
            nq.extend(q.iter().filter(|x| !inq.contains(&vid(x))).cloned());
            let cur = q.get(idx).map(vid);
            let ni = cur.and_then(|c| nq.iter().position(|x| vid(x) == c)).unwrap_or(0);
            self.load(nq, ni, cont);
        }
    }

    pub fn cycle_repeat(&mut self) {
        self.repeat = (self.repeat + 1) % 3;
    }

    pub fn append(&mut self, more: Vec<Value>, cont: Option<String>) {
        let more = self.prep(more, &self.items.clone());
        if let Some(u) = self.unshuffled.as_mut() {
            u.extend(more.iter().cloned());
        }
        self.items.extend(more);
        self.cont = cont;
        self.loading_more = false;
    }

    /// "Add to queue": at the end (skipped when already queued).
    pub fn push(&mut self, x: Value) -> bool {
        if self.items.iter().any(|y| y["videoId"] == x["videoId"]) {
            return false;
        }
        if let Some(u) = self.unshuffled.as_mut() {
            u.push(x.clone());
        }
        self.items.push(x);
        true
    }

    /// "Play next": right after the playing track (moved there if already queued).
    pub fn insert_next(&mut self, x: Value) {
        let at = self.idx.map(|i| i + 1).unwrap_or(0);
        if let Some(p) = self.items.iter().position(|y| y["videoId"] == x["videoId"]) {
            if Some(p) == self.idx {
                return;
            }
            let to = if p < at { at - 1 } else { at };
            self.move_item(p, to);
            return;
        }
        if let Some(u) = self.unshuffled.as_mut() {
            u.push(x.clone());
        }
        self.items.insert(at.min(self.items.len()), x);
    }

    /// Close to the end of a radio/playlist with a continuation: time to fetch more.
    pub fn wants_more(&self) -> Option<String> {
        let near = self.idx.map(|i| i + 4 >= self.items.len()).unwrap_or(false);
        if near && !self.loading_more {
            self.cont.clone()
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn song(id: &str) -> Value {
        json!({"kind":"song","videoId":id,"title":format!("t{id}"),"artist":format!("a{id}")})
    }

    fn q(n: usize) -> Queue {
        let mut q = Queue::default();
        q.set((0..n).map(|i| song(&i.to_string())).collect(), 0, None);
        q
    }

    #[test]
    fn next_and_repeat() {
        let mut q = q(3);
        assert_eq!(q.step(1, false), Step::Play(1));
        q.idx = Some(2);
        assert!(matches!(q.step(1, false), Step::Radio(_)));
        q.repeat = 1;
        assert_eq!(q.step(1, false), Step::Play(0));
        q.repeat = 2;
        assert_eq!(q.step(1, true), Step::Play(2));
        assert_eq!(q.step(1, false), Step::Play(0));
        q.repeat = 0;
        q.idx = Some(0);
        assert_eq!(q.step(-1, false), Step::Nothing);
    }

    #[test]
    fn move_keeps_playing_index() {
        let mut q = q(5);
        q.idx = Some(2);
        q.move_item(0, 4);
        assert_eq!(q.idx, Some(1));
        q.move_item(1, 3);
        assert_eq!(q.idx, Some(3));
        assert_eq!(q.current().unwrap()["videoId"], "2");
    }

    #[test]
    fn remove_never_playing() {
        let mut q = q(3);
        q.idx = Some(1);
        assert!(!q.remove(1));
        assert!(q.remove(0));
        assert_eq!(q.idx, Some(0));
        assert_eq!(q.current().unwrap()["videoId"], "1");
    }

    #[test]
    fn prep_dedupes_and_bans() {
        let mut q = Queue::default();
        q.banned.insert("x".into());
        let out = q.prep(vec![song("1"), song("1"), song("x"), json!({"videoId":"9","title":"t1","artist":"a1"})], &[]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn shuffle_roundtrip_restores_order() {
        let mut q = q(20);
        q.toggle_shuffle();
        assert_eq!(q.items[0]["videoId"], "0");
        q.toggle_shuffle();
        let ids: Vec<String> = q.items.iter().map(vid).collect();
        assert_eq!(ids, (0..20).map(|i| i.to_string()).collect::<Vec<_>>());
    }

    #[test]
    fn play_next_and_push() {
        let mut q = q(3);
        q.insert_next(song("9"));
        assert_eq!(q.items[1]["videoId"], "9");
        q.insert_next(song("2"));
        assert_eq!(q.items[1]["videoId"], "2");
        assert!(!q.push(song("9")));
        assert!(q.push(song("7")));
        assert_eq!(q.next_id(), "2");
    }
}
