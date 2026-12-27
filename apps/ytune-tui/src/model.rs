// InnerTube values (ytune-core parsers) turned into what the terminal lists show. Mirrors the helpers
// of the GUI (apps/ytune/src/app/mod.rs) so both apps label and group things the same way.
use serde_json::{json, Value};
use std::cell::Cell;
use std::collections::HashSet;
use ytune_core::i18n::tr;

pub fn fmt_t(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// "1:23" / "83" / "1:02:03" -> seconds.
pub fn parse_t(s: &str) -> Option<f64> {
    let mut total = 0.0;
    for p in s.trim().split(':') {
        total = total * 60.0 + p.trim().parse::<f64>().ok()?;
    }
    Some(total)
}

thread_local! {
    /// Video ids the service found labelled "made with AI" (its `now` part's `ai_ids`).
    static AI_IDS: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(HashSet::new());
}

thread_local! {
    /// "Detectar músicas feitas com IA (alpha)": off = no "IA" badge anywhere.
    static AI_SCAN: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn set_ai_scan(on: bool) {
    AI_SCAN.with(|c| c.set(on));
}

pub fn ai_scan() -> bool {
    AI_SCAN.with(|c| c.get())
}

/// Takes the service's list of AI-labelled ids (absent: kept).
pub fn set_ai_ids(v: &Value) {
    let Some(a) = v.as_array() else { return };
    AI_IDS.with(|s| *s.borrow_mut() = a.iter().filter_map(|x| x.as_str().map(String::from)).collect());
}

/// A row YouTube labels "made with AI" (badged "IA").
pub fn is_ai(x: &Value) -> bool {
    ai_scan() && (x["ai"] == true || x["videoId"].as_str().is_some_and(|v| AI_IDS.with(|s| s.borrow().contains(v))))
}

pub fn is_video(x: &Value) -> bool {
    matches!(x["mvt"].as_str(), Some("OMV") | Some("UGC") | Some("OFFICIAL_SOURCE_MUSIC"))
}

/// Item type words YouTube puts in front of a byline.
const TYPE_WORDS: [&str; 38] = [
    "Música", "Song", "Canção", "Canción", "Vídeo", "Video", "Vidéo", "Episódio", "Episode", "Titel", "Chanson", "Brano",
    "Álbum", "Album", "Single", "EP", "Playlist", "Artista", "Artist", "Künstler", "Artiste", "Podcast", "Perfil", "Profile",
    "歌曲", "视频", "专辑", "单曲", "艺人", "播放列表", "播客", "曲", "動画", "アルバム", "シングル", "アーティスト", "プレイリスト", "ポッドキャスト",
];

/// Byline without the leading item type ("Álbum • Daft Punk" -> "Daft Punk"; the kind icon says it).
pub fn strip_type(s: &str) -> &str {
    match s.split_once(" • ") {
        Some((ty, rest)) if TYPE_WORDS.contains(&ty.trim()) => rest,
        _ if TYPE_WORDS.contains(&s.trim()) => "",
        _ => s,
    }
}

/// Byline of a song row; a bare duration ("3:05") there is hidden.
pub fn song_sub(x: &Value) -> String {
    let a = x["artist"].as_str().or(x["subtitle"].as_str()).unwrap_or("");
    // "Música • Artist" -> "Artist" (the type is not part of the byline)
    let a = strip_type(a);
    if a.split(':').all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit())) {
        String::new()
    } else {
        a.to_string()
    }
}

/// `a` repeats `b`: equal, or one contains the other (case-insensitive, trimmed). An album named
/// like its song ("My Love Mine All Mine (Adding Sax Solos…)") is not shown twice.
pub fn redundant(a: &str, b: &str) -> bool {
    let (a, b) = (a.trim().to_lowercase(), b.trim().to_lowercase());
    !a.is_empty() && !b.is_empty() && (a.contains(&b) || b.contains(&a))
}

/// Columns of a list row after its 3-cell mark.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Cols {
    pub title: usize,
    pub artist: usize,
    pub info: usize,
    /// blank before the duration (it sits at the far right on panels up to 140 columns, right after
    /// the info column on wider ones)
    pub pre_dur: usize,
    /// the duration, right-aligned in 7 cells (0: no duration column)
    pub dur: usize,
    /// blank after it (wide panels)
    pub tail: usize,
}

/// Column widths for a row `w` wide: title ~42% (at most 48), artist ~32% (at most 32), info the
/// rest (at most 36); what the caps leave goes before the duration (≤ 140 cols) or to the end.
pub fn col_widths(w: usize) -> Cols {
    let dur = if w >= 40 { 7 } else { 0 };
    let avail = w.saturating_sub(3 + dur);
    let title = (avail * 42 / 100).min(48);
    let artist = (avail * 32 / 100).min(32);
    let info = (avail - title - artist).min(36);
    let left = avail - title - artist - info;
    let (pre_dur, tail) = if w <= 140 { (left, 0) } else { (0, left) };
    Cols { title, artist, info, pre_dur, dur, tail }
}

/// A row's artist and info columns: songs give their artist and album (videos: the views line);
/// other items split their subtitle ("Artist • 2013" -> "Artist", "2013").
pub fn row_cols(x: &Value) -> (String, String) {
    if x["kind"] == "song" {
        let extra = if is_video(x) { x["info"].as_str() } else { x["album"].as_str().or(x["info"].as_str()) };
        let a = song_sub(x);
        let title = x["title"].as_str().unwrap_or("");
        let e = extra.filter(|e| *e != a && !redundant(e, title)).unwrap_or("").to_string();
        return (a, e);
    }
    let sub = strip_type(x["subtitle"].as_str().unwrap_or(""));
    // an artist is the item itself: its line ("69,9 mi de ouvintes") goes to the info column
    if x["kind"] == "artist" {
        return (String::new(), sub.to_string());
    }
    let mut parts = sub.split(" • ").filter(|p| !p.trim().is_empty());
    let a = parts.next().unwrap_or("").to_string();
    (a, parts.collect::<Vec<_>>().join(" • "))
}

/// Artist plus the album (songs) or the views/plays line (videos).
pub fn row_sub(x: &Value) -> String {
    if x["kind"] != "song" {
        return strip_type(x["subtitle"].as_str().unwrap_or("")).to_string();
    }
    let mut parts = vec![song_sub(x)];
    let extra = if is_video(x) { x["info"].as_str() } else { x["album"].as_str().or(x["info"].as_str()) };
    if let Some(e) = extra {
        if !parts.contains(&e.to_string()) && !redundant(e, x["title"].as_str().unwrap_or("")) {
            parts.push(e.to_string());
        }
    }
    parts.retain(|p| !p.trim().is_empty());
    parts.join(" • ")
}

/// Cover for a track: a clip uses its song version's album art when YouTube gave one.
pub fn art_thumb(x: &Value) -> String {
    if is_video(x) {
        if let Some(t) = x["alt"]["thumb"].as_str().filter(|t| !t.is_empty() && !is_video(&x["alt"])) {
            return t.to_string();
        }
    }
    x["thumb"].as_str().unwrap_or("").to_string()
}

/// Label in front of non-song rows.
pub fn kind_tag(x: &Value) -> &'static str {
    match x["kind"].as_str().unwrap_or("") {
        "album" => "Album",
        "artist" => "Artist",
        "playlist" => "Playlist",
        "song" if is_video(x) => "Video",
        "song" | "section" => "",
        _ => "List",
    }
}

pub const SEARCH_FILTERS: [(&str, &str); 6] =
    [("", "Tudo"), ("songs", "Músicas"), ("videos", "Vídeos"), ("albums", "Álbuns"), ("artists", "Artistas"), ("playlists", "Playlists")];

/// Library tabs: browse id and label (same as the GUI).
pub const LIB_TABS: [(&str, &str); 6] = [
    ("FEmusic_liked_playlists", "Playlists"),
    ("VLLM", "Músicas curtidas"),
    ("FEmusic_liked_albums", "Álbuns"),
    ("FEmusic_library_corpus_artists", "Artistas"),
    ("FEmusic_history", "Histórico"),
    ("", "Locais"),
];
/// The local songs' tab (the last one, always shown: with no folder it offers "Configurar pastas").
pub const LIB_LOCAL: usize = LIB_TABS.len() - 1;

/// Search "All": top result, then sections by type in YouTube Music's own order.
pub fn group_all(shelves: Vec<Value>) -> Vec<Value> {
    const SECTIONS: [&str; 7] = ["Músicas", "Vídeos", "Álbuns", "Artistas", "Playlists", "Episódios e podcasts", "Perfis"];
    let mut seen = HashSet::new();
    let mut fresh = |x: &Value| {
        let k = x["videoId"].as_str().or(x["browseId"].as_str()).unwrap_or("").to_string();
        !k.is_empty() && seen.insert(k)
    };
    let mut out = Vec::new();
    let mut groups: Vec<Vec<Value>> = vec![vec![]; SECTIONS.len()];
    for sh in shelves {
        let items = sh["items"].as_array().cloned().unwrap_or_default();
        if sh["card"] == true && out.is_empty() {
            let top: Vec<Value> = items.into_iter().filter(|x| fresh(x)).collect();
            if !top.is_empty() {
                out.push(json!({ "title": tr("Melhor resultado"), "items": top }));
            }
            continue;
        }
        for x in items {
            if !fresh(&x) {
                continue;
            }
            let g = match x["type"].as_str().unwrap_or("") {
                "Música" | "Song" | "Canção" | "Canción" | "Titel" | "Lied" | "Titre" | "Chanson" | "Brano" | "歌曲" | "曲" => 0,
                "Vídeo" | "Video" | "Vidéo" | "视频" | "動画" => 1,
                "Álbum" | "Album" | "Single" | "EP" | "Audiobook" | "Audiolivro" | "Sencillo" | "Singolo" | "Hörbuch"
                | "Audiolibro" | "Livre audio" | "专辑" | "单曲" | "有声读物" | "アルバム" | "シングル" | "オーディオブック" => 2,
                "Artista" | "Artist" | "Künstler" | "Artiste" | "艺人" | "アーティスト" => 3,
                "Playlist" | "Lista de reproducción" | "播放列表" | "プレイリスト" => 4,
                "Episódio" | "Episode" | "Podcast" | "Episodio" | "Pódcast" | "Folge" | "Épisode" | "播客" | "单集" | "ポッドキャスト" | "エピソード" => 5,
                "Perfil" | "Profile" | "Profil" | "Profilo" | "个人资料" | "プロフィール" => 6,
                _ => match x["kind"].as_str().unwrap_or("") {
                    "song" if is_video(&x) => 1,
                    "song" => 0,
                    "album" => 2,
                    "artist" => 3,
                    "playlist" => 4,
                    _ => 5,
                },
            };
            groups[g].push(x);
        }
    }
    for (g, title) in groups.into_iter().zip(SECTIONS) {
        if !g.is_empty() {
            out.push(json!({ "title": tr(title), "items": g }));
        }
    }
    out
}

/// One list for a search filter (all items as rows).
pub fn flat_filter(shelves: Vec<Value>, title: &str) -> Vec<Value> {
    let items: Vec<Value> = shelves.iter().flat_map(|x| x["items"].as_array().cloned().unwrap_or_default()).collect();
    // the results shelf's next page, when YouTube has more
    let cont = shelves.iter().rev().find_map(|x| x["continuation"].as_str().map(String::from));
    vec![json!({ "title": title, "items": items, "continuation": cont })]
}

/// Showcase shelves (home, "Tudo" search): a section with more than `max` rows (not a card row)
/// keeps the first `max` and gets a "Ver todos (N) ›" item that opens it whole (`more` holds the
/// whole section) or, with `filter`, switches the search to that filter.
pub fn showcase(shelves: Vec<Value>, max: usize, filter_of: impl Fn(&str) -> Option<usize>) -> Vec<Value> {
    shelves
        .into_iter()
        .map(|mut sh| {
            let items = sh["items"].as_array().cloned().unwrap_or_default();
            let cards = items.iter().all(is_card);
            if cards || items.len() <= max {
                return sh;
            }
            let title = sh["title"].as_str().unwrap_or("").to_string();
            let mut more = json!({ "kind": "more", "title": ytune_core::i18n::trf("Ver todos ({}) ›", &[&items.len().to_string()]), "section": sh.clone() });
            if let Some(f) = filter_of(&title) {
                more["filter"] = json!(f);
            }
            let mut keep: Vec<Value> = items.into_iter().take(max).collect();
            keep.push(more);
            sh["items"] = json!(keep);
            sh["continuation"] = Value::Null;
            sh
        })
        .collect()
}

/// Library page shelves without the targetless "new playlist" tile.
pub fn library_shelves(pg: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for sh in pg["shelves"].as_array().into_iter().flatten() {
        let items: Vec<Value> =
            sh["items"].as_array().into_iter().flatten().filter(|x| x["browseId"].is_string() || x["videoId"].is_string()).cloned().collect();
        if !items.is_empty() {
            out.push(json!({ "title": sh["title"], "items": items, "continuation": sh["continuation"] }));
        }
    }
    out
}

#[derive(Clone, Debug, PartialEq)]
pub enum Row {
    /// section title (top row of the two-row header)
    Header(String),
    /// second header row: the bottom half of the big title, then a thin rule
    Rule(String),
    /// blank row: before a section (not the first) and between pill items (albums, playlists, artists)
    Gap,
    Item { shelf: usize, idx: usize },
}

/// Kinds shown as cards (cover + title) when a whole section is made of them, see ListView::lines.
pub fn is_card_kind(kind: &str) -> bool {
    matches!(kind, "album" | "single" | "ep" | "playlist" | "mix" | "artist")
}

pub fn is_card(x: &Value) -> bool {
    !is_video(x) && is_card_kind(x["kind"].as_str().unwrap_or(""))
}

/// Symbols in the emoji blocks that every font draws as one plain cell (and the UI itself uses):
/// left as text.
const KEEP: &str = "♩♪♫♬♥♡★☆✓✗❝✱";

/// Text-default pictographs (☀ ✈ ❤ ✔ ☎ ⬆ …) that Windows Terminal may still draw as a 2-cell emoji.
fn text_default_pictograph(c: char) -> bool {
    matches!(c as u32, 0x2600..=0x27BF | 0x2B00..=0x2BFF) && !KEEP.contains(c)
}

/// Text from YouTube made safe for cells. Emoji stay; each grapheme cluster is one unit and the
/// terminal and unicode-width (which ratatui and our layout use) must agree on its width:
/// - a text-default pictograph without U+FE0F gets one (emoji presentation, 2 cells everywhere),
///   U+FE0E on one becomes U+FE0F, a bare keycap gets its U+FE0F;
/// - stray U+FE0E / U+200D outside a sequence are dropped.
///
/// Every emoji cluster (ZWJ sequences, flags, keycaps, skin tones) then measures exactly 2.
pub fn clean_text(s: &str) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    if s.is_ascii() {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len() + 4);
    for g in s.graphemes(true) {
        if g.chars().all(|c| c == '\u{FE0E}' || c == '\u{200D}') {
            continue;
        }
        let mut cs: Vec<char> = g.chars().collect();
        if cs.len() <= 2 && text_default_pictograph(cs[0]) && cs.get(1).is_none_or(|c| *c == '\u{FE0E}') {
            cs.truncate(1);
            cs.push('\u{FE0F}');
        } else if cs.len() == 2 && cs[1] == '\u{20E3}' {
            cs.insert(1, '\u{FE0F}');
        }
        out.extend(cs);
    }
    out
}

/// Cuts `s` to `w` columns, whole grapheme clusters only (an emoji or CJK character is never split;
/// when a 2-cell one does not fit the result is a column short and the caller pads). `ell` adds "…"
/// when something was cut. Expects text already through `clean_text`.
pub fn cut_clusters(s: &str, w: usize, ell: bool) -> String {
    use unicode_segmentation::UnicodeSegmentation;
    use unicode_width::UnicodeWidthStr;
    if s.width() <= w {
        return s.to_string();
    }
    let room = if ell { w.saturating_sub(1) } else { w };
    let mut out = String::new();
    let mut used = 0;
    for g in s.graphemes(true) {
        let gw = g.width();
        if used + gw > room {
            break;
        }
        out.push_str(g);
        used += gw;
    }
    if ell && w > 0 {
        out.push('…');
    }
    out
}

/// Card size for a list `width` wide: `n` cards visible per carousel, each `w` cells wide with a
/// box `box_h` rows tall (rounded border around a square-ish cover), then 2 title rows; `h` is the
/// carousel's height in lines. One cell is left on each side for the ‹ › markers and 2 between cards.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CardGeom {
    pub n: usize,
    pub w: usize,
    pub box_h: usize,
    pub h: usize,
    /// cells between cards: at least CARD_GAP, plus the width left over so a row spans the panel
    pub gap: usize,
}

pub const CARD_GAP: usize = 2;
const CARD_MIN_W: usize = 12;
/// the card width aimed for: as many of these as fit (no cap), then the row is spread to the width
const CARD_TARGET_W: usize = 16;
const CARD_MAX_W: usize = 22;

/// Pixel size of a terminal cell when the terminal did not say (half blocks: 2 pixels per cell
/// vertically, so a square is twice as many columns as rows).
pub const DEFAULT_CELL: (u16, u16) = (10, 20);

/// Cells (cols, rows) for a cover `cols` wide with a cell of `font` pixels: rows = floor(cols * cell
/// width / cell height), so the box is at most a fraction of a row flatter than a square; the
/// cover is then cropped to the box's exact shape (gfx::crop_to, cover::draw_fill): no gap.
pub fn square_cells(cols: usize, font: (u16, u16)) -> (usize, usize) {
    let (fw, fh) = (font.0.max(1) as usize, font.1.max(1) as usize);
    (cols.max(1), (cols * fw / fh).max(1))
}

/// None when fewer than 2 cards fit (the list falls back to one item per line).
#[cfg_attr(not(test), allow(dead_code))]
pub fn card_geom(width: usize) -> Option<CardGeom> {
    card_geom_font(width, DEFAULT_CELL)
}

/// Card size for the terminal's real cell size: the box hugs a square cover.
pub fn card_geom_font(width: usize, font: (u16, u16)) -> Option<CardGeom> {
    let avail = width.checked_sub(2)?;
    if (avail + CARD_GAP) / (CARD_MIN_W + CARD_GAP) < 2 {
        return None;
    }
    let n = ((avail + CARD_GAP) / (CARD_TARGET_W + CARD_GAP)).max(2);
    let budget = ((avail + CARD_GAP) / n - CARD_GAP).min(CARD_MAX_W);
    let (c, rows) = square_cells(budget - 2, font);
    let w = c + 2;
    // what is left of the width goes into the gaps
    let left = avail.saturating_sub(n * w + (n - 1) * CARD_GAP);
    Some(CardGeom { n, w, box_h: rows + 2, h: rows + 4, gap: CARD_GAP + left / (n - 1) })
}

/// A shelf shown as a song carousel (Home): at least 3 songs and (nearly) only songs. The same test
/// decides at load time (such a shelf is not cut to a showcase) and when drawing.
pub fn song_shelf(items: &[Value]) -> bool {
    let songs = items.iter().filter(|x| x["kind"] == "song").count();
    songs >= 3 && songs * 5 >= items.len() * 4 && !items.iter().any(|x| x["kind"] == "more")
}

/// Song card: a small square cover this many columns wide (+1 margin each side), title, artist.
const SONG_COVER_W: usize = 10;

/// Song carousel size: `n` visible columns of 2 cards (column-major), each card `w` wide; `box_h`
/// the cover box (blank row, cover rows, the ▔ row), `h` one card row (box + title + artist); the
/// block is 2 card rows with a blank line between them (`song_block_h`).
pub fn song_geom_font(width: usize, font: (u16, u16)) -> Option<CardGeom> {
    let avail = width.checked_sub(2)?;
    let w = SONG_COVER_W + 2;
    let n = (avail + CARD_GAP) / (w + CARD_GAP);
    if n < 2 {
        return None;
    }
    let (_, rows) = square_cells(SONG_COVER_W, font);
    let left = avail.saturating_sub(n * w + (n - 1) * CARD_GAP);
    Some(CardGeom { n, w, box_h: rows + 2, h: rows + 4, gap: CARD_GAP + left / (n - 1) })
}

/// Lines of a song carousel: two card rows and the blank between them.
pub fn song_block_h(g: &CardGeom) -> usize {
    2 * g.h + 1
}

/// Column (from the list's left edge) where visible card `j` starts.
pub fn card_x(g: &CardGeom, j: usize) -> usize {
    1 + j * (g.w + g.gap)
}

/// One screen line of a list: a plain row (header, rule, gap, item), or line `line` of a carousel
/// holding the rows `first..first + count`.
#[derive(Clone, Debug, PartialEq)]
pub enum VLine {
    Row(usize),
    /// `start`: None in a carousel (its window scrolls, see card_off), Some(k) for a grid row
    /// showing cards k.. of the section
    Cards { first: usize, count: usize, line: usize, start: Option<usize> },
    /// blank line between grid rows
    Blank,
    /// line `part` (0 title, 1 byline) of a two-line item row; `b`: the item beside it in the
    /// second column (wide panels)
    Song { a: usize, b: Option<usize>, part: u8 },
    /// line `line` of a song carousel holding rows `first..first + count`: cards in 2 rows,
    /// column-major (item 0 top, 1 bottom, 2 top of the next column…)
    SongCards { first: usize, count: usize, line: usize },
}

/// Panels at least this wide lay two-line rows out in 2 columns.
pub const TWO_COLS_W: usize = 110;

/// Shelves flattened into a scrollable list: section headers + items. Only items are selectable.
#[derive(Default, Debug)]
pub struct ListView {
    pub shelves: Vec<Value>,
    pub rows: Vec<Row>,
    pub sel: usize,
    /// first visible screen line (VLine index)
    pub offset: Cell<usize>,
    /// width the list was last drawn at (carousels depend on it; 0 = one item per line)
    pub width: Cell<usize>,
    /// first visible card of each carousel (by its first row)
    pub card_off: std::cell::RefCell<std::collections::HashMap<usize, usize>>,
    /// pixel size of a terminal cell (gfx), DEFAULT_CELL when unknown; cards are sized from it
    pub font: Cell<(u16, u16)>,
    /// album / playlist pages: the action rows (Tocar, Aleatório) are buttons in the page header,
    /// not list lines; ←/→ move between them
    pub header_actions: Cell<bool>,
    /// shelf whose rows show track numbers (album / playlist pages)
    pub numbered: Cell<Option<usize>>,
    /// item rows take two lines (title; artist · info) — browse lists; pages keep one line
    pub two_line: Cell<bool>,
    /// song shelves as carousels of song cards: 0 off, 1 the first song shelf, 2 all (Home)
    pub song_cards: Cell<u8>,
    pub msg: String,
    pub loading: bool,
    /// next page of the last shelf (a continuation token) and whether it is being fetched
    pub more: Option<String>,
    pub more_loading: bool,
}

impl ListView {
    pub fn set(&mut self, shelves: Vec<Value>) {
        self.rows.clear();
        for (si, sh) in shelves.iter().enumerate() {
            let items = sh["items"].as_array().map(|a| a.len()).unwrap_or(0);
            if items == 0 {
                continue;
            }
            if let Some(t) = sh["title"].as_str().filter(|t| !t.is_empty()) {
                if !self.rows.is_empty() {
                    self.rows.push(Row::Gap);
                }
                self.rows.push(Row::Header(t.to_string()));
                self.rows.push(Row::Rule(t.to_string()));
            }
            for i in 0..items {
                self.rows.push(Row::Item { shelf: si, idx: i });
            }
        }
        self.more = shelves.last().and_then(|s| s["continuation"].as_str()).filter(|t| !t.is_empty()).map(String::from);
        self.more_loading = false;
        self.shelves = shelves;
        self.sel = self.rows.iter().position(|r| matches!(r, Row::Item { .. })).unwrap_or(0);
        self.offset.set(0);
        self.loading = false;
    }

    /// The next page of the last shelf: new items (deduped by videoId / browseId) appended; the
    /// cursor and scroll stay. `token`: the page after this one, None at the end.
    pub fn append(&mut self, items: Vec<Value>, token: Option<String>) {
        self.more_loading = false;
        self.more = token.filter(|t| !t.is_empty());
        let Some(last) = self.shelves.len().checked_sub(1) else { return };
        let key = |x: &Value| x["videoId"].as_str().or(x["browseId"].as_str()).unwrap_or("").to_string();
        let have: std::collections::HashSet<String> = self.shelves[last]["items"].as_array().into_iter().flatten().map(key).collect();
        let fresh: Vec<Value> = items.into_iter().filter(|x| {
            let k = key(x);
            !k.is_empty() && !have.contains(&k)
        }).collect();
        if fresh.is_empty() {
            return;
        }
        let start = self.shelves[last]["items"].as_array().map(|a| a.len()).unwrap_or(0);
        if let Some(a) = self.shelves[last]["items"].as_array_mut() {
            a.extend(fresh.iter().cloned());
        }
        for i in 0..fresh.len() {
            self.rows.push(Row::Item { shelf: last, idx: start + i });
        }
    }

    /// Items after the cursor.
    pub fn items_after_sel(&self) -> usize {
        self.rows.iter().skip(self.sel + 1).filter(|r| matches!(r, Row::Item { .. })).count()
    }

    pub fn item_at(&self, row: usize) -> Option<&Value> {
        match self.rows.get(row)? {
            Row::Item { shelf, idx } => self.shelves.get(*shelf)?["items"].get(*idx),
            _ => None,
        }
    }

    pub fn selected(&self) -> Option<&Value> {
        self.item_at(self.sel)
    }

    pub fn selected_pos(&self) -> Option<(usize, usize)> {
        match self.rows.get(self.sel)? {
            Row::Item { shelf, idx } => Some((*shelf, *idx)),
            _ => None,
        }
    }

    pub fn shelf_items(&self, shelf: usize) -> Vec<Value> {
        self.shelves.get(shelf).and_then(|s| s["items"].as_array().cloned()).unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        !self.rows.iter().any(|r| matches!(r, Row::Item { .. }))
    }

    /// Moves the cursor by `d` items (headers skipped), clamped. A carousel counts as one stop:
    /// moving into it lands on its first visible card, moving out of it leaves it whole.
    pub fn move_by(&mut self, d: isize) {
        if self.is_empty() {
            return;
        }
        // a grid: j/k (and page keys) move by rows of cards, same column, clamped
        if let (Some((f, c)), Some(g)) = (self.grid(), self.geom()) {
            if self.sel >= f && self.sel < f + c {
                let rows = if d.abs() <= 1 { 1 } else { (d.unsigned_abs() / (g.h + 1)).max(1) };
                let k = (self.sel - f) as isize + d.signum() * (rows * g.n) as isize;
                self.sel = f + k.clamp(0, c as isize - 1) as usize;
                return;
            }
        }
        // a song carousel: j/k between its 2 rows, then out of it (from its first / last card)
        if let Some((f, c)) = self.song_sections().into_iter().find(|(f, c)| self.sel >= *f && self.sel < f + c) {
            let k = self.sel - f;
            if d == 1 && k % 2 == 0 && k + 1 < c {
                self.sel += 1;
                return;
            }
            if d == -1 && k % 2 == 1 {
                self.sel -= 1;
                return;
            }
            self.sel = if d > 0 { f + c - 1 } else { f };
        }
        // two-line rows in 2 columns: j/k move down / up the same column
        if self.two_cols() == 2 && d.abs() == 1 {
            if let Some((a, n)) = self.two_run(self.sel) {
                let k = (self.sel - a) as isize + 2 * d;
                if k >= 0 && (k as usize) < n {
                    self.sel = a + k as usize;
                    return;
                }
                // out of the run: on from its last / first item
                if d > 0 && (self.sel - a) + 1 < n {
                    self.sel = a + n - 1;
                } else if d < 0 && self.sel > a {
                    self.sel = a;
                }
            }
        }
        let cars = self.groups();
        let car_of = |row: usize| cars.iter().copied().find(|(f, c)| row >= *f && row < f + c);
        let mut i = self.sel as isize;
        let mut left = d.abs();
        let step = d.signum();
        while left > 0 {
            let mut j = match car_of(i as usize) {
                Some((f, c)) if step > 0 => (f + c) as isize,
                Some((f, _)) => f as isize - 1,
                None => i + step,
            };
            while j >= 0 && (j as usize) < self.rows.len() && !matches!(self.rows[j as usize], Row::Item { .. }) {
                j += step;
            }
            if j < 0 || j as usize >= self.rows.len() {
                break;
            }
            i = match car_of(j as usize) {
                Some((f, c)) => (f + self.card_off(f).min(c - 1)) as isize,
                None => j,
            };
            left -= 1;
        }
        self.sel = i as usize;
    }

    pub fn top(&mut self) {
        self.sel = 0;
        self.move_by(0);
        if !matches!(self.rows.get(0), Some(Row::Item { .. })) {
            self.move_by(1);
        }
    }

    pub fn bottom(&mut self) {
        if let Some(p) = self.rows.iter().rposition(|r| matches!(r, Row::Item { .. })) {
            self.sel = p;
        }
    }

    /// Selects a row by screen position (mouse); headers are ignored.
    pub fn select_row(&mut self, row: usize) -> bool {
        if matches!(self.rows.get(row), Some(Row::Item { .. })) {
            self.sel = row;
            true
        } else {
            false
        }
    }

    /// Card size at the current width and cell size.
    pub fn geom(&self) -> Option<CardGeom> {
        let f = self.font.get();
        card_geom_font(self.width.get(), if f.0 == 0 { DEFAULT_CELL } else { f })
    }

    fn is_action(&self, row: usize) -> bool {
        self.item_at(row).map(|x| x["kind"] == "action").unwrap_or(false)
    }

    /// The header buttons (action rows) as (first row, count), when they are in the header.
    pub fn action_group(&self) -> Option<(usize, usize)> {
        if !self.header_actions.get() {
            return None;
        }
        let f = (0..self.rows.len()).find(|r| self.is_action(*r))?;
        let c = (f..self.rows.len()).take_while(|r| self.is_action(*r)).count();
        Some((f, c))
    }

    /// Carousels plus the header buttons: groups moved through with ←/→, one stop for j/k.
    fn groups(&self) -> Vec<(usize, usize)> {
        let mut g = self.carousels();
        g.extend(self.song_sections());
        g.extend(self.action_group());
        g
    }

    /// Song card size at the current width and cell size.
    pub fn song_geom(&self) -> Option<CardGeom> {
        let f = self.font.get();
        song_geom_font(self.width.get(), if f.0 == 0 { DEFAULT_CELL } else { f })
    }

    /// Song shelves shown as song carousels (first row, count): sections of 3+ songs, the first one
    /// or all of them (`song_cards`), when 2 columns fit.
    pub fn song_sections(&self) -> Vec<(usize, usize)> {
        let mode = self.song_cards.get();
        if mode == 0 || self.song_geom().is_none() {
            return vec![];
        }
        let mut out = vec![];
        let mut i = 0;
        while i < self.rows.len() {
            let Row::Item { shelf, .. } = self.rows[i] else {
                i += 1;
                continue;
            };
            let mut end = i;
            while matches!(self.rows.get(end), Some(Row::Item { shelf: s, .. }) if *s == shelf) {
                end += 1;
            }
            let items: Vec<Value> = (i..end).filter_map(|r| self.item_at(r).cloned()).collect();
            if song_shelf(&items) {
                out.push((i, end - i));
                if mode == 1 {
                    break;
                }
            }
            i = end;
        }
        out
    }

    /// Carousels at the current width as (first row, count): sections whose items are all cards,
    /// except a grid.
    pub fn carousels(&self) -> Vec<(usize, usize)> {
        let g = self.grid();
        self.card_sections().into_iter().filter(|s| Some(*s) != g).collect()
    }

    /// A list whose only section is made of cards (library tabs, such pages) shows them as a grid
    /// filling the panel instead of one carousel row.
    pub fn grid(&self) -> Option<(usize, usize)> {
        let secs = self.card_sections();
        let items = self.rows.iter().filter(|r| matches!(r, Row::Item { .. })).count();
        match secs.as_slice() {
            [(f, c)] if *c == items && *c > 1 => Some((*f, *c)),
            _ => None,
        }
    }

    /// Every section made only of cards (carousels and the grid).
    pub fn card_sections(&self) -> Vec<(usize, usize)> {
        if self.geom().is_none() {
            return vec![];
        }
        let mut out = vec![];
        let mut i = 0;
        while i < self.rows.len() {
            let Row::Item { shelf, .. } = self.rows[i] else {
                i += 1;
                continue;
            };
            let mut end = i;
            while matches!(self.rows.get(end), Some(Row::Item { shelf: s, .. }) if *s == shelf) {
                end += 1;
            }
            if (i..end).all(|r| self.item_at(r).map(is_card).unwrap_or(false)) {
                out.push((i, end - i));
            }
            i = end;
        }
        out
    }

    /// First visible card of the carousel starting at row `first`.
    pub fn card_off(&self, first: usize) -> usize {
        self.card_off.borrow().get(&first).copied().unwrap_or(0)
    }

    /// Screen lines at the current width: a carousel takes CardGeom::h lines.
    pub fn lines(&self) -> Vec<VLine> {
        let cars = self.carousels();
        let songs = self.song_sections();
        let sg = self.song_geom();
        let grid = self.grid();
        let g = self.geom();
        let h = g.map(|g| g.h).unwrap_or(0);
        let skip_actions = self.header_actions.get();
        let mut out = vec![];
        let mut i = 0;
        while i < self.rows.len() {
            if skip_actions && self.is_action(i) {
                i += 1;
                continue;
            }
            if let (Some((first, count)), Some(g)) = (grid.filter(|(f, _)| *f == i), g) {
                for row in 0..count.div_ceil(g.n) {
                    if row > 0 {
                        out.push(VLine::Blank);
                    }
                    out.extend((0..h).map(|line| VLine::Cards { first, count, line, start: Some(row * g.n) }));
                }
                i += count;
            } else if let Some(&(first, count)) = cars.iter().find(|(f, _)| *f == i) {
                out.extend((0..h).map(|line| VLine::Cards { first, count, line, start: None }));
                i += count;
            } else if let (Some(&(first, count)), Some(sg)) = (songs.iter().find(|(f, _)| *f == i), sg) {
                out.extend((0..song_block_h(&sg)).map(|line| VLine::SongCards { first, count, line }));
                i += count;
            } else if let Some((start, len)) = self.two_run(i).filter(|(st, _)| *st == i) {
                let per = self.two_cols();
                let run: Vec<usize> = (start..start + len).collect();
                for ch in run.chunks(per) {
                    for part in 0..2 {
                        out.push(VLine::Song { a: ch[0], b: ch.get(1).copied(), part });
                    }
                }
                i += len;
            } else {
                out.push(VLine::Row(i));
                i += 1;
            }
        }
        out
    }

    fn is_two(&self, r: usize) -> bool {
        self.two_line.get() && self.item_at(r).map(|x| !matches!(x["kind"].as_str(), Some("action") | Some("more"))).unwrap_or(false)
    }

    /// Columns of two-line rows at the current width.
    pub fn two_cols(&self) -> usize {
        if self.width.get() >= TWO_COLS_W {
            2
        } else {
            1
        }
    }

    /// The run of consecutive two-line rows (same section, outside card rows) holding row `r`:
    /// (first row, count).
    pub fn two_run(&self, r: usize) -> Option<(usize, usize)> {
        if !self.is_two(r) || self.card_sections().iter().chain(self.song_sections().iter()).any(|(f, c)| r >= *f && r < f + c) {
            return None;
        }
        let Row::Item { shelf, .. } = self.rows[r] else { return None };
        let same = |k: usize| self.is_two(k) && matches!(self.rows[k], Row::Item { shelf: s, .. } if s == shelf);
        let mut a = r;
        while a > 0 && same(a - 1) {
            a -= 1;
        }
        let mut b = r;
        while b + 1 < self.rows.len() && same(b + 1) {
            b += 1;
        }
        Some((a, b - a + 1))
    }

    /// The carousel (first row, count) holding the cursor, if any.
    pub fn sel_carousel(&self) -> Option<(usize, usize)> {
        self.card_sections().into_iter().find(|(f, c)| self.sel >= *f && self.sel < f + c)
    }

    /// The carousel or header button group holding the cursor.
    fn sel_group(&self) -> Option<(usize, usize)> {
        self.groups().into_iter().find(|(f, c)| self.sel >= *f && self.sel < f + c)
    }

    /// Mouse wheel: scrolls the view `d` screen lines (not the selection). The cursor stays unless
    /// it left the view; then it moves to the nearest item fully on screen.
    pub fn scroll_view(&mut self, d: isize, h: usize) {
        let lines = self.lines();
        let max = lines.len().saturating_sub(h);
        let off = self.wheel_target(&lines, self.offset.get(), d).clamp(0, max as isize) as usize;
        self.offset.set(off);
        // an item's line span: a carousel counts whole
        let span = |i: usize| -> (usize, usize) {
            match &lines[i] {
                VLine::Cards { line, .. } => {
                    let top = i - line;
                    (top, top + self.block_len(&lines, top) - 1)
                }
                VLine::Song { part, .. } => {
                    let top = i - *part as usize;
                    (top, top + 1)
                }
                VLine::SongCards { line, .. } => {
                    let top = i - line;
                    (top, top + self.block_len(&lines, top) - 1)
                }
                _ => (i, i),
            }
        };
        if self.header_actions.get() && self.is_action(self.sel) {
            return;
        }
        let Some(cur) = self.line_of(&lines, self.sel) else { return };
        let (t, b) = span(cur);
        if t >= off && b < off + h {
            return;
        }
        let item_rows = |i: usize| -> Option<usize> {
            match &lines[i] {
                VLine::Row(r) if matches!(self.rows[*r], Row::Item { .. }) => Some(*r),
                VLine::Cards { first, count, line: 0, start } => Some(first + start.unwrap_or_else(|| self.card_off(*first)).min(count - 1)),
                VLine::Song { a, part: 0, .. } => Some(*a),
                VLine::SongCards { first, count, line: 0 } => Some(first + self.card_off(*first).min(count - 1)),
                _ => None,
            }
        };
        let visible = |i: &usize| {
            let (t, b) = span(*i);
            t >= off && b < off + h
        };
        let pick = if t < off { (off..(off + h).min(lines.len())).find(|i| visible(i) && item_rows(*i).is_some()) } else { (off..(off + h).min(lines.len())).rev().find(|i| visible(i) && item_rows(*i).is_some()) };
        if let Some(i) = pick {
            let top = span(i).0;
            if let Some(r) = item_rows(top) {
                self.sel = r;
            }
        }
    }

    /// A line where the view may rest in a list with cards: the top of a card block, a section
    /// header, the list's start.
    fn is_stop(&self, lines: &[VLine], i: usize) -> bool {
        // a section header lands whole and below the top row (its Gap line on top)
        i == 0 || matches!(lines.get(i), Some(VLine::Cards { line: 0, .. } | VLine::SongCards { line: 0, .. })) || matches!(lines.get(i), Some(VLine::Row(r)) if matches!(self.rows[*r], Row::Gap))
    }

    /// Where a wheel step of `d` lines from `off` lands: in lists with cards a step goes to the next
    /// / previous card row or section (cards always land whole), but at most `d` lines through
    /// plain rows (songs keep scrolling by `d`).
    fn wheel_target(&self, lines: &[VLine], off: usize, d: isize) -> isize {
        let n = d.unsigned_abs();
        let is_cards = |l: &VLine| matches!(l, VLine::Cards { .. } | VLine::SongCards { .. });
        if n == 0 || !lines.iter().any(is_cards) {
            return off as isize + d;
        }
        let cards = |a: usize, b: usize| lines[a.min(lines.len())..b.min(lines.len())].iter().any(is_cards);
        if d > 0 {
            let s = (off + 1..lines.len()).find(|i| self.is_stop(lines, *i)).unwrap_or(lines.len());
            if !cards(off, s) && s - off > n {
                (off + n) as isize
            } else {
                s as isize
            }
        } else {
            let s = (0..off).rev().find(|i| self.is_stop(lines, *i)).unwrap_or(0);
            if !cards(s, off) && off - s > n {
                (off - n) as isize
            } else {
                s as isize
            }
        }
    }

    /// Shift+wheel over a carousel: scrolls its cards by `d` (the cursor stays in the window).
    pub fn scroll_carousel_at(&mut self, line: usize, d: isize) -> bool {
        if let Some(VLine::SongCards { first, count, .. }) = self.lines().get(line).cloned() {
            self.scroll_songs(first, count, d);
            return true;
        }
        let Some(VLine::Cards { first, count, start: None, .. }) = self.lines().get(line).cloned() else { return false };
        let Some(g) = self.geom() else { return false };
        let o = (self.card_off(first) as isize + d).clamp(0, count.saturating_sub(g.n) as isize) as usize;
        self.card_off.borrow_mut().insert(first, o);
        if self.sel >= first && self.sel < first + count {
            self.sel = self.sel.clamp(first + o, first + o + g.n.min(count) - 1);
        }
        true
    }

    /// Song carousel at row `first`: scrolls `d` columns (the cursor stays in the window, same row).
    fn scroll_songs(&mut self, first: usize, count: usize, d: isize) {
        let Some(g) = self.song_geom() else { return };
        let cols = count.div_ceil(2);
        let o = (self.card_off(first) as isize / 2 + d).clamp(0, cols.saturating_sub(g.n) as isize) as usize;
        self.card_off.borrow_mut().insert(first, o * 2);
        if self.sel >= first && self.sel < first + count {
            let k = self.sel - first;
            let col = (k / 2).clamp(o, o + g.n - 1);
            self.sel = first + (col * 2 + k % 2).min(count - 1);
        }
    }

    /// Keeps the selected card inside its carousel's visible window (and the others in range).
    fn sync_card_off(&self) {
        if let Some(g) = self.song_geom() {
            let mut offs = self.card_off.borrow_mut();
            for (f, c) in self.song_sections() {
                let o = offs.entry(f).or_insert(0);
                let mut col = *o / 2;
                if self.sel >= f && self.sel < f + c {
                    let k = (self.sel - f) / 2;
                    if k < col {
                        col = k;
                    }
                    if k >= col + g.n {
                        col = k + 1 - g.n;
                    }
                }
                *o = col.min(c.div_ceil(2).saturating_sub(g.n)) * 2;
            }
        }
        let Some(g) = self.geom() else { return };
        let mut offs = self.card_off.borrow_mut();
        for (f, c) in self.carousels() {
            let o = offs.entry(f).or_insert(0);
            if self.sel >= f && self.sel < f + c {
                let k = self.sel - f;
                if k < *o {
                    *o = k;
                }
                if k >= *o + g.n {
                    *o = k + 1 - g.n;
                }
            }
            *o = (*o).min(c.saturating_sub(g.n));
        }
    }

    /// ←/→ inside a carousel: the neighbouring card (stays at the ends). False when the cursor is
    /// not in a carousel (the caller does the key's usual thing).
    pub fn move_in_carousel(&mut self, d: isize) -> bool {
        // a song carousel: the neighbouring column, same row
        if let Some((f, c)) = self.song_sections().into_iter().find(|(f, c)| self.sel >= *f && self.sel < f + c) {
            let k = (self.sel - f) as isize + 2 * d.signum();
            if k >= 0 && (k as usize) < c {
                self.sel = f + k as usize;
            }
            self.sync_card_off();
            return true;
        }
        // two-line rows in 2 columns: ←/→ between the columns
        if self.two_cols() == 2 {
            if let Some((a, n)) = self.two_run(self.sel) {
                let k = self.sel - a;
                if d > 0 && k % 2 == 0 && k + 1 < n {
                    self.sel += 1;
                } else if d < 0 && k % 2 == 1 {
                    self.sel -= 1;
                }
                return true;
            }
        }
        let Some((f, c)) = self.sel_group().or(self.grid().filter(|(f, c)| self.sel >= *f && self.sel < f + c)) else { return false };
        let k = (self.sel - f) as isize + d.signum();
        if k >= 0 && (k as usize) < c {
            self.sel = f + k as usize;
        }
        self.sync_card_off();
        true
    }

    /// Mouse: selects the item at screen line `line` (from the top of the list) and column `x`
    /// (from the list's left edge). False on headers, gaps and between cards.
    pub fn select_at(&mut self, line: usize, x: usize) -> bool {
        match self.lines().get(line) {
            Some(VLine::Row(r)) => {
                let r = *r;
                self.select_row(r)
            }
            Some(VLine::Cards { first, count, line, start }) => {
                let (first, count, line, start) = (*first, *count, *line, *start);
                let Some(g) = self.geom() else { return false };
                // a carousel's ‹ › (the whole height of the boxes): a page of cards
                if start.is_none() && line < g.box_h && (x == 0 || x >= card_x(&g, g.n - 1) + g.w) {
                    let d = if x == 0 { -(g.n as isize) } else { g.n as isize };
                    let o = (self.card_off(first) as isize + d).clamp(0, count.saturating_sub(g.n) as isize) as usize;
                    self.card_off.borrow_mut().insert(first, o);
                    if self.sel >= first && self.sel < first + count {
                        self.sel = self.sel.clamp(first + o, first + o + g.n.min(count) - 1);
                    }
                    return false;
                }
                if x < 1 || (x - 1) % (g.w + g.gap) >= g.w {
                    return false;
                }
                let k = start.unwrap_or_else(|| self.card_off(first)) + (x - 1) / (g.w + g.gap);
                if (x - 1) / (g.w + g.gap) >= g.n {
                    return false;
                }
                if k >= count {
                    return false;
                }
                self.sel = first + k;
                true
            }
            Some(VLine::SongCards { first, count, line }) => {
                let (first, count, line) = (*first, *count, *line);
                let Some(g) = self.song_geom() else { return false };
                // ‹ › down the whole block: a page of columns
                if x == 0 || x >= card_x(&g, g.n - 1) + g.w {
                    self.scroll_songs(first, count, if x == 0 { -(g.n as isize) } else { g.n as isize });
                    return false;
                }
                let r = line / (g.h + 1);
                if line % (g.h + 1) == g.h || (x - 1) % (g.w + g.gap) >= g.w {
                    return false;
                }
                let j = (x - 1) / (g.w + g.gap);
                let k = self.card_off(first) + 2 * j + r;
                if j >= g.n || k >= count {
                    return false;
                }
                self.sel = first + k;
                true
            }
            Some(VLine::Song { a, b, .. }) => {
                let r = match b {
                    Some(b) if x >= self.width.get() / 2 => *b,
                    _ => *a,
                };
                self.select_row(r)
            }
            Some(VLine::Blank) | None => false,
        }
    }

    fn line_of(&self, lines: &[VLine], row: usize) -> Option<usize> {
        lines.iter().position(|l| match l {
            VLine::Row(r) => *r == row,
            VLine::Cards { first, count, start: None, .. } => row >= *first && row < first + count,
            VLine::Cards { first, count, start: Some(s), .. } => row >= first + s && row < first + (s + self.geom().map(|g| g.n).unwrap_or(1)).min(*count),
            VLine::Blank => false,
            VLine::Song { a, b, .. } => *a == row || *b == Some(row),
            VLine::SongCards { first, count, .. } => row >= *first && row < first + count,
        })
    }

    /// Lines of the card block (one carousel, or one grid row) starting at line `top`.
    fn block_len(&self, lines: &[VLine], top: usize) -> usize {
        let key = |l: &VLine| match l {
            VLine::Cards { first, start, .. } => Some((*first, *start)),
            VLine::Song { a, .. } => Some((*a, Some(usize::MAX))),
            VLine::SongCards { first, .. } => Some((*first, Some(usize::MAX - 1))),
            _ => None,
        };
        let Some(first) = lines.get(top) else { return 1 };
        let k = key(first);
        lines[top..].iter().take_while(|l| key(l) == k && k.is_some()).count().max(1)
    }

    /// Keeps the cursor inside a viewport of `h` screen lines (called while drawing): a whole
    /// carousel when it fits. Returns the first visible line.
    pub fn scroll_for(&self, h: usize) -> usize {
        self.sync_card_off();
        let lines = self.lines();
        if lines.is_empty() {
            self.offset.set(0);
            return 0;
        }
        let mut off = self.offset.get();
        if h == 0 {
            return off;
        }
        // the cursor on a header button (not a list line): the view stays where it is
        let Some(top) = self.line_of(&lines, self.sel) else {
            let off = self.offset.get().min(lines.len().saturating_sub(h));
            self.offset.set(off);
            return off;
        };
        let bottom = top + self.block_len(&lines, top) - 1;
        if top < off {
            // show the section header above the cursor too
            off = top;
            while off > 0 && matches!(lines.get(off - 1), Some(VLine::Row(r)) if matches!(self.rows[*r], Row::Header(_) | Row::Rule(_))) {
                off -= 1;
            }
        }
        if bottom >= off + h {
            off = (bottom + 1 - h).min(top);
            // land on a whole card row when that still shows the cursor's block
            if matches!(lines.get(off), Some(VLine::Cards { line, .. } | VLine::SongCards { line, .. }) if *line > 0) {
                if let Some(s) = (off + 1..=top).find(|i| self.is_stop(&lines, *i)) {
                    if bottom < s + h {
                        off = s;
                    }
                }
            }
        }
        off = off.min(lines.len().saturating_sub(h));
        self.offset.set(off);
        off
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shelves() -> Vec<Value> {
        vec![
            json!({"title": "A", "items": [{"kind":"song","title":"s1","videoId":"v1"},{"kind":"song","title":"s2","videoId":"v2"}]}),
            json!({"title": "B", "items": [{"kind":"album","title":"al","browseId":"MPREb1"}]}),
        ]
    }

    fn card_list(width: usize) -> ListView {
        let mut l = ListView::default();
        let al = |t: &str| json!({"kind":"album","title":t});
        l.set(vec![
            json!({"title": "Songs", "items": [{"kind":"song","title":"s1","videoId":"v1"},{"kind":"song","title":"s2","videoId":"v2"}]}),
            json!({"title": "Albums", "items": [al("a0"), al("a1"), al("a2"), al("a3"), al("a4"), al("a5"), al("a6")]}),
            json!({"title": "Mixed", "items": [al("m0"), {"kind":"song","title":"m1","videoId":"v3"}]}),
            json!({"title": "More", "items": [al("b0"), al("b1")]}),
        ]);
        l.width.set(width);
        l
    }

    #[test]
    fn card_rows_fill_the_width() {
        assert_eq!(card_geom(27), None, "fewer than 2 cards: list fallback");
        for w in [30usize, 50, 80, 100, 160, 220, 400] {
            let g = card_geom(w).unwrap();
            assert!(g.n >= 2 && (12..=22).contains(&g.w), "{w}: {g:?}");
            assert!(g.gap >= CARD_GAP);
            let end = card_x(&g, g.n - 1) + g.w;
            // the row spans the width: the last card ends within a gap's rounding of the › marker
            assert!(end < w && end + g.n > w - 1, "{w}: ends at {end} ({g:?})");
            assert_eq!(g.h, g.box_h + 2);
        }
        // no cap: a wide panel gets many cards, not 6 and a hole
        assert!(card_geom(220).unwrap().n >= 11, "{:?}", card_geom(220));
        assert!(card_geom(160).unwrap().n > card_geom(100).unwrap().n);
    }

    #[test]
    fn carousel_navigation() {
        let mut l = card_list(56);
        let g = card_geom(56).unwrap();
        assert_eq!(g.n, 3);
        let t = |l: &ListView| l.selected().unwrap()["title"].as_str().unwrap().to_string();
        // only the all-card sections are carousels; "Mixed" stays one item per line
        assert_eq!(l.carousels().len(), 2);
        assert_eq!(l.lines().iter().filter(|v| matches!(v, VLine::Cards { line: 0, .. })).count(), 2);
        // j/k: songs one by one, a carousel is one stop
        let mut seen = vec![];
        for _ in 0..7 {
            seen.push(t(&l));
            l.move_by(1);
        }
        assert_eq!(seen, ["s1", "s2", "a0", "m0", "m1", "b0", "b0"]);
        l.move_by(-3);
        assert_eq!(t(&l), "a0");
        // ←/→ inside; the window follows the selection
        for _ in 0..5 {
            assert!(l.move_in_carousel(1));
        }
        assert_eq!(t(&l), "a5");
        let (f, _) = l.sel_carousel().unwrap();
        assert_eq!(l.card_off(f), 3, "a5 is the last of 3 visible");
        l.move_in_carousel(1);
        l.move_in_carousel(1);
        assert_eq!(t(&l), "a6", "stays at the end");
        assert_eq!(l.card_off(f), 4);
        // leaving and coming back lands on the first visible card
        l.move_by(1);
        assert_eq!(t(&l), "m0");
        l.move_by(-1);
        assert_eq!(t(&l), "a4");
        l.move_by(-1);
        assert_eq!(t(&l), "s2");
        assert!(!l.move_in_carousel(1), "songs are not in a carousel");
        // mouse: line + column -> card
        let lines = l.lines();
        let li = lines.iter().position(|v| matches!(v, VLine::Cards { line: 2, .. })).unwrap();
        assert!(l.select_at(li, card_x(&g, 1) + 3));
        assert_eq!(t(&l), "a5", "second visible card with the window at 4");
        assert!(!l.select_at(li, card_x(&g, 1) - 1), "the gap between cards");
        // scrolling keeps the whole carousel in view
        l.offset.set(0);
        let h = g.h;
        let off = l.scroll_for(h);
        let first_card_line = lines.iter().position(|v| matches!(v, VLine::Cards { .. })).unwrap();
        assert!(off <= first_card_line && first_card_line + g.h <= off + h);
        // narrow: no carousels, plain rows
        let l = card_list(20);
        assert!(l.carousels().is_empty());
        assert_eq!(l.lines().len(), l.rows.len());
    }

    #[test]
    fn emoji_clusters_measure_two_cells() {
        use unicode_segmentation::UnicodeSegmentation;
        use unicode_width::UnicodeWidthStr;
        let cases = [
            ("\u{1F525}\u{1F525}", "\u{1F525}\u{1F525}", 4),                       // emoji only: kept
            ("\u{1F3C3} 인 운동 \u{1F3C3}", "\u{1F3C3} 인 운동 \u{1F3C3}", 13),     // emoji + hangul
            ("\u{1F1E7}\u{1F1F7}", "\u{1F1E7}\u{1F1F7}", 2),                       // flag
            ("1\u{FE0F}\u{20E3}", "1\u{FE0F}\u{20E3}", 2),                         // keycap
            ("1\u{20E3}", "1\u{FE0F}\u{20E3}", 2),                                 // bare keycap
            ("\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}", "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}\u{200D}\u{1F466}", 2), // ZWJ family
            ("\u{1F3C3}\u{200D}\u{2642}\u{FE0F}", "\u{1F3C3}\u{200D}\u{2642}\u{FE0F}", 2),
            ("\u{1F44B}\u{1F3FD}", "\u{1F44B}\u{1F3FD}", 2),                       // skin tone
            ("I \u{2764} U", "I \u{2764}\u{FE0F} U", 6),                           // ❤ without FE0F
            ("\u{2600}\u{FE0E}", "\u{2600}\u{FE0F}", 2),                           // text selector -> emoji
            ("\u{FE0E}a\u{200D}", "a\u{200D}", 1),                                 // stray selector dropped
            ("♪ Lo-fi • 夜", "♪ Lo-fi • 夜", 12),                                  // plain symbols untouched
        ];
        for (inp, want, w) in cases {
            let got = clean_text(inp);
            assert_eq!(got, want, "{inp:?}");
            assert_eq!(got.width(), w, "{inp:?}");
            for g in got.graphemes(true) {
                if g.chars().any(|c| c as u32 >= 0x1F000 || c == '\u{FE0F}') {
                    assert_eq!(g.width(), 2, "{g:?}");
                }
            }
        }
    }

    #[test]
    fn cutting_never_splits_a_cluster() {
        use unicode_width::UnicodeWidthStr;
        let s = clean_text("運動 \u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} mix");
        for w in 0..=s.width() {
            let c = cut_clusters(&s, w, true);
            assert!(c.width() <= w, "{w}: {c:?}");
            assert!(c.width() + 1 >= w.min(s.width()), "at most one column short: {w} {c:?}");
            assert!(!c.contains("\u{200D}…") && !c.ends_with("\u{200D}"), "{c:?}");
        }
        assert_eq!(cut_clusters("運動abc", 4, true), "運…", "odd width: the 2-cell char that does not fit is left out");
        assert_eq!(cut_clusters("運動abc", 3, true), "運…");
        assert_eq!(cut_clusters("a運動", 2, false), "a");
    }

    #[test]
    fn list_skips_headers() {
        let mut l = ListView::default();
        l.set(shelves());
        // Header, Rule, s1, s2, Gap, Header, Rule, al
        assert_eq!(l.rows.len(), 8);
        assert_eq!(l.sel, 2);
        l.move_by(1);
        assert_eq!(l.selected().unwrap()["title"], "s2");
        l.move_by(1);
        assert_eq!(l.selected().unwrap()["title"], "al");
        l.move_by(5);
        assert_eq!(l.selected().unwrap()["title"], "al");
        l.move_by(-10);
        assert_eq!(l.selected().unwrap()["title"], "s1");
        l.bottom();
        assert_eq!(l.sel, 7);
        l.top();
        assert_eq!(l.sel, 2);
    }

    #[test]
    fn times() {
        assert_eq!(fmt_t(83.4), "1:23");
        assert_eq!(parse_t("1:23"), Some(83.0));
        assert_eq!(parse_t("1:02:03"), Some(3723.0));
        assert_eq!(parse_t("x"), None);
    }

    #[test]
    fn dedupe_key_ignores_tags() {
        let a = json!({"title": "Song (Official Video)", "artist": "Band, Other"});
        let b = json!({"title": "Song", "artist": "Band"});
        assert_eq!(ytune_core::item::norm_key(&a), ytune_core::item::norm_key(&b));
    }
}
