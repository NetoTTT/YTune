// The play queue as plain data (no I/O, no UI): items (InnerTube item objects), the current index
// and the repeat / shuffle modes. Whoever owns the queue (the service today, any front end that
// plays in-process) uses it; front ends mirror its JSON form (`to_json` / `from_json`).
use crate::item::{is_video, norm_key};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

#[derive(Clone, Debug, Default)]
pub struct Queue {
    pub items: Vec<Value>,
    pub idx: Option<usize>,
    pub shuffle: bool,
    /// 0 off, 1 all, 2 one
    pub repeat: u8,
    /// Bumped on every new queue (a replaced list, not an edit).
    pub gen: u64,
    /// Bumped on every change of the list or its modes (items, order, shuffle, repeat, gen), not of
    /// `idx`: who sends the queue rebuilds its JSON only when this moved. The methods here bump it;
    /// code that writes the fields itself calls `touch`. Not part of the JSON nor of `==`.
    pub rev: u64,
}

impl PartialEq for Queue {
    fn eq(&self, o: &Self) -> bool {
        (&self.items, self.idx, self.shuffle, self.repeat, self.gen) == (&o.items, o.idx, o.shuffle, o.repeat, o.gen)
    }
}

pub fn video_id(x: &Value) -> &str {
    x["videoId"].as_str().unwrap_or("")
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

/// A fetched list made ready to queue: the preferred version (song or clip, `prefer_video`),
/// `banned` tracks out, duplicates out (same id or same title + artist, also against `existing`).
pub fn prep(q: Vec<Value>, existing: &[Value], banned: &HashSet<String>, prefer_video: bool) -> Vec<Value> {
    let mut out: Vec<Value> = Vec::new();
    let mut keys: HashMap<String, usize> = HashMap::new();
    let mut ids: HashSet<String> = existing.iter().filter_map(|x| x["videoId"].as_str().map(String::from)).collect();
    let old_keys: HashSet<String> = existing.iter().map(norm_key).collect();
    for mut x in q {
        if let Some(alt) = x.get("alt").cloned() {
            if alt.is_object() && is_video(&alt) == prefer_video && is_video(&x) != prefer_video {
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
        let id = video_id(&x).to_string();
        if banned.contains(&id) || x["alt"]["videoId"].as_str().map(|a| banned.contains(a)).unwrap_or(false) {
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
                if is_video(&out[j]) != prefer_video && is_video(&x) == prefer_video {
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

impl Queue {
    /// A new list, `idx` the track that plays.
    pub fn set(&mut self, items: Vec<Value>, idx: usize) {
        self.idx = (!items.is_empty()).then(|| idx.min(items.len() - 1));
        self.items = items;
        self.gen += 1;
        self.touch();
    }

    /// The list or a mode changed (see `rev`).
    pub fn touch(&mut self) {
        self.rev = self.rev.wrapping_add(1);
    }

    /// The same queue edited elsewhere (reordered, grown, shuffled): the playing track keeps
    /// playing, so the index follows its id (or `hint` when the id is not there).
    pub fn replace_keep(&mut self, items: Vec<Value>, playing: &str, hint: Option<usize>) {
        let by_id = (!playing.is_empty()).then(|| {
            // the occurrence nearest to the hint when the id repeats
            let h = hint.unwrap_or(0);
            items.iter().enumerate().filter(|(_, x)| video_id(x) == playing).map(|(i, _)| i).min_by_key(|i| i.abs_diff(h))
        });
        self.idx = match by_id.flatten() {
            Some(i) => Some(i),
            None => hint.filter(|i| *i < items.len()),
        };
        self.items = items;
        self.touch();
    }

    pub fn current(&self) -> Option<&Value> {
        self.idx.and_then(|i| self.items.get(i))
    }

    /// The index that plays after the current one; `auto` = the track ended by itself (repeat one
    /// replays it). None at the end with repeat off.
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

    /// The index before the current one (repeat all wraps).
    pub fn prev_index(&self) -> Option<usize> {
        let i = self.idx?;
        if i > 0 {
            Some(i - 1)
        } else if self.repeat >= 1 && !self.items.is_empty() {
            Some(self.items.len() - 1)
        } else {
            None
        }
    }

    /// Adds after the current track (`next`) or at the end.
    pub fn add(&mut self, x: Value, next: bool) {
        match (next, self.idx) {
            (true, Some(i)) => self.items.insert(i + 1, x),
            _ => self.items.push(x),
        }
        if self.idx.is_none() {
            self.idx = Some(self.items.len() - 1);
        }
        self.touch();
    }

    /// Removes items[i] (never the playing one). False when nothing changed.
    pub fn remove(&mut self, i: usize) -> bool {
        if i >= self.items.len() || self.idx == Some(i) {
            return false;
        }
        self.items.remove(i);
        self.touch();
        if let Some(c) = self.idx {
            if i < c {
                self.idx = Some(c - 1);
            }
        }
        true
    }

    /// Moves items[from] to `to`; the playing track's index follows it.
    pub fn move_item(&mut self, from: usize, to: usize) -> bool {
        let n = self.items.len();
        if from >= n || to >= n || from == to {
            return false;
        }
        let x = self.items.remove(from);
        self.items.insert(to, x);
        self.touch();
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

    pub fn clear(&mut self) {
        self.items.clear();
        self.idx = None;
        self.gen += 1;
        self.touch();
    }

    /// The protocol's `queue` part.
    pub fn to_json(&self) -> Value {
        json!({ "items": self.items, "idx": self.idx, "shuffle": self.shuffle, "repeat": self.repeat, "gen": self.gen })
    }

    /// A mirrored `queue` part back to the model.
    pub fn from_json(v: &Value) -> Queue {
        Queue {
            items: v["items"].as_array().cloned().unwrap_or_default(),
            idx: v["idx"].as_u64().map(|i| i as usize),
            shuffle: v["shuffle"] == true,
            repeat: v["repeat"].as_u64().unwrap_or(0).min(2) as u8,
            gen: v["gen"].as_u64().unwrap_or(0),
            rev: 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(ids: &[&str]) -> Vec<Value> {
        ids.iter().map(|i| json!({ "videoId": i })).collect()
    }

    #[test]
    fn navigation_and_repeat() {
        let mut x = Queue::default();
        x.set(q(&["a", "b", "c"]), 2);
        assert_eq!(x.next_index(true), None);
        x.repeat = 1;
        assert_eq!(x.next_index(true), Some(0));
        x.repeat = 2;
        assert_eq!(x.next_index(true), Some(2), "repeat one replays when the track ends");
        assert_eq!(x.next_index(false), Some(0), "but next by hand moves on");
        x.idx = Some(0);
        assert_eq!(x.prev_index(), Some(2));
        x.repeat = 0;
        assert_eq!(x.prev_index(), None);
    }

    #[test]
    fn edits_keep_the_playing_track() {
        let mut x = Queue::default();
        x.set(q(&["a", "b", "c", "d"]), 1);
        assert!(!x.remove(1), "never the playing one");
        assert!(x.remove(0));
        assert_eq!(x.idx, Some(0));
        assert!(x.move_item(0, 2));
        assert_eq!(video_id(x.current().unwrap()), "b");
        x.replace_keep(q(&["d", "c", "b", "e"]), "b", Some(0));
        assert_eq!(x.idx, Some(2));
        x.add(json!({ "videoId": "n" }), true);
        assert_eq!(video_id(&x.items[3]), "n");
        let back = Queue::from_json(&x.to_json());
        assert_eq!(back, x);
        x.clear();
        assert_eq!(x.idx, None);
    }

    #[test]
    fn rev_moves_with_the_list_not_the_index() {
        let mut x = Queue::default();
        let mut last = x.rev;
        let mut moved = |x: &Queue| {
            let m = x.rev != last;
            last = x.rev;
            m
        };
        x.set(q(&["a", "b", "c"]), 0);
        assert!(moved(&x));
        x.idx = Some(1);
        assert!(!moved(&x), "the index alone is not a revision");
        x.add(json!({ "videoId": "d" }), true);
        assert!(moved(&x));
        assert!(x.move_item(0, 3) && moved(&x));
        assert!(!x.move_item(0, 0) && !moved(&x), "no change, no revision");
        assert!(x.remove(3) && moved(&x));
        x.replace_keep(q(&["c", "b"]), "b", None);
        assert!(moved(&x));
        x.clear();
        assert!(moved(&x));
        let y = Queue { rev: 99, ..x.clone() };
        assert_eq!(x, y, "rev is not part of ==");
    }

}
