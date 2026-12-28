// Key bindings: defaults, overrides from tui.toml ([keys]), and key sequences ("g g").
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use std::collections::{BTreeMap, HashMap};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub code: KeyCode,
    pub mods: KeyModifiers,
}

impl Key {
    /// Normalised: Shift is implied by an uppercase/symbol char, so it is dropped for chars.
    pub fn from_event(e: &KeyEvent) -> Key {
        let mut mods = e.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SHIFT);
        let code = match e.code {
            KeyCode::Char(c) => {
                mods.remove(KeyModifiers::SHIFT);
                // Ctrl+letter arrives lowercase on most terminals
                KeyCode::Char(if mods.contains(KeyModifiers::CONTROL) { c.to_ascii_lowercase() } else { c })
            }
            KeyCode::BackTab => {
                mods.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            c => c,
        };
        Key { code, mods }
    }

    pub fn parse(s: &str) -> Result<Key, String> {
        let s = s.trim();
        if s.chars().count() == 1 {
            return Ok(Key { code: KeyCode::Char(s.chars().next().unwrap()), mods: KeyModifiers::NONE });
        }
        let parts: Vec<&str> = s.split('+').collect();
        let (last, mods_s) = parts.split_last().ok_or("empty key")?;
        let mut mods = KeyModifiers::NONE;
        for m in mods_s {
            match m.to_ascii_lowercase().as_str() {
                "ctrl" | "c" | "control" => mods |= KeyModifiers::CONTROL,
                "alt" | "a" | "meta" => mods |= KeyModifiers::ALT,
                "shift" | "s" => mods |= KeyModifiers::SHIFT,
                o => return Err(format!("unknown modifier '{o}'")),
            }
        }
        let l = last.to_ascii_lowercase();
        let code = match l.as_str() {
            "space" => KeyCode::Char(' '),
            "enter" | "return" => KeyCode::Enter,
            "esc" | "escape" => KeyCode::Esc,
            "tab" if mods.contains(KeyModifiers::SHIFT) => {
                mods.remove(KeyModifiers::SHIFT);
                KeyCode::BackTab
            }
            "tab" => KeyCode::Tab,
            "backtab" => KeyCode::BackTab,
            "backspace" | "bs" => KeyCode::Backspace,
            "up" => KeyCode::Up,
            "down" => KeyCode::Down,
            "left" => KeyCode::Left,
            "right" => KeyCode::Right,
            "pgup" | "pageup" => KeyCode::PageUp,
            "pgdn" | "pagedown" => KeyCode::PageDown,
            "home" => KeyCode::Home,
            "end" => KeyCode::End,
            "delete" | "del" => KeyCode::Delete,
            "insert" | "ins" => KeyCode::Insert,
            "plus" => KeyCode::Char('+'),
            "minus" => KeyCode::Char('-'),
            f if f.len() > 1 && f.starts_with('f') && f[1..].parse::<u8>().is_ok() => KeyCode::F(f[1..].parse().unwrap()),
            _ if last.chars().count() == 1 => {
                let c = last.chars().next().unwrap();
                if mods.contains(KeyModifiers::SHIFT) && c.is_ascii_alphabetic() {
                    mods.remove(KeyModifiers::SHIFT);
                    KeyCode::Char(c.to_ascii_uppercase())
                } else {
                    KeyCode::Char(if mods.contains(KeyModifiers::CONTROL) { c.to_ascii_lowercase() } else { c })
                }
            }
            o => return Err(format!("unknown key '{o}'")),
        };
        if let KeyCode::Char(_) = code {
            mods.remove(KeyModifiers::SHIFT);
        }
        Ok(Key { code, mods })
    }

    pub fn label(&self) -> String {
        let mut s = String::new();
        if self.mods.contains(KeyModifiers::CONTROL) {
            s += "Ctrl-";
        }
        if self.mods.contains(KeyModifiers::ALT) {
            s += "Alt-";
        }
        if self.mods.contains(KeyModifiers::SHIFT) {
            s += "Shift-";
        }
        s += &match self.code {
            KeyCode::Char(' ') => "Space".to_string(),
            KeyCode::Char(c) => c.to_string(),
            KeyCode::Enter => "Enter".into(),
            KeyCode::Esc => "Esc".into(),
            KeyCode::Tab => "Tab".into(),
            KeyCode::BackTab => "Shift-Tab".into(),
            KeyCode::Backspace => "Backspace".into(),
            KeyCode::Up => "Up".into(),
            KeyCode::Down => "Down".into(),
            KeyCode::Left => "Left".into(),
            KeyCode::Right => "Right".into(),
            KeyCode::PageUp => "PgUp".into(),
            KeyCode::PageDown => "PgDn".into(),
            KeyCode::Home => "Home".into(),
            KeyCode::End => "End".into(),
            KeyCode::Delete => "Del".into(),
            KeyCode::F(n) => format!("F{n}"),
            o => format!("{o:?}"),
        };
        s
    }
}

/// Every bindable action. `Command` runs any palette command.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Up,
    Down,
    /// arrow left/right: previous/next card inside a carousel, else Back / Open
    Left,
    Right,
    Back,
    Open,
    Top,
    Bottom,
    HalfDown,
    HalfUp,
    PageDown,
    PageUp,
    Screen(usize),
    FocusNext,
    FocusPrev,
    ToggleLyrics,
    Browse,
    NowView,
    FilterNext,
    FilterPrev,
    Search,
    Palette,
    Help,
    Toggle,
    Next,
    Prev,
    SeekFwd,
    SeekBack,
    VolUp,
    VolDown,
    /// type the volume (0-100) in the player bar's percentage field
    VolEdit,
    Mute,
    Shuffle,
    Repeat,
    Like,
    Dislike,
    Radio,
    Enqueue,
    PlayNext,
    Remove,
    MoveDown,
    MoveUp,
    SkipAd,
    /// listen together: send the selected song to the room
    SendToRoom,
    /// "Salvar": the played part of the queue into a playlist
    SaveQueue,
    CopyLink,
    ToggleSidebar,
    Redraw,
    Quit,
    Command(String),
}

pub const SCREENS: [&str; 6] = ["home", "search", "library", "queue", "lyrics", "playing"];

impl Action {
    pub fn parse(s: &str) -> Result<Action, String> {
        let s = s.trim();
        if let Some(c) = s.strip_prefix("command:") {
            return Ok(Action::Command(c.trim().to_string()));
        }
        if let Some(sc) = s.strip_prefix("screen:") {
            return SCREENS.iter().position(|x| *x == sc).map(Action::Screen).ok_or(format!("unknown screen '{sc}'"));
        }
        Ok(match s {
            "up" => Action::Up,
            "down" => Action::Down,
            "left" => Action::Left,
            "right" => Action::Right,
            "back" => Action::Back,
            "open" => Action::Open,
            "top" => Action::Top,
            "bottom" => Action::Bottom,
            "half_down" => Action::HalfDown,
            "half_up" => Action::HalfUp,
            "page_down" => Action::PageDown,
            "page_up" => Action::PageUp,
            "focus" | "focus_next" => Action::FocusNext,
            "focus_prev" => Action::FocusPrev,
            "toggle_lyrics" => Action::ToggleLyrics,
            "browse" => Action::Browse,
            "now_playing" => Action::NowView,
            "filter_next" => Action::FilterNext,
            "filter_prev" => Action::FilterPrev,
            "search" => Action::Search,
            "palette" => Action::Palette,
            "help" => Action::Help,
            "toggle" => Action::Toggle,
            "next" => Action::Next,
            "prev" => Action::Prev,
            "seek_fwd" => Action::SeekFwd,
            "seek_back" => Action::SeekBack,
            "vol_up" => Action::VolUp,
            "vol_down" => Action::VolDown,
            "vol_edit" => Action::VolEdit,
            "mute" => Action::Mute,
            "shuffle" => Action::Shuffle,
            "repeat" => Action::Repeat,
            "like" => Action::Like,
            "dislike" => Action::Dislike,
            "radio" => Action::Radio,
            "enqueue" => Action::Enqueue,
            "play_next" => Action::PlayNext,
            "remove" => Action::Remove,
            "move_down" => Action::MoveDown,
            "move_up" => Action::MoveUp,
            "skip_ad" => Action::SkipAd,
            "send_to_room" => Action::SendToRoom,
            "save_queue" => Action::SaveQueue,
            "copy_link" => Action::CopyLink,
            "toggle_sidebar" => Action::ToggleSidebar,
            "redraw" => Action::Redraw,
            "quit" => Action::Quit,
            o => return Err(format!("unknown action '{o}'")),
        })
    }

    pub fn describe(&self) -> String {
        use ytune_core::i18n::tr;
        match self {
            Action::Up => tr("subir"),
            Action::Down => tr("descer (uma fileira de cards é um passo)"),
            Action::Left => tr("card anterior (fileira de cards), senão voltar"),
            Action::Right => tr("próximo card (fileira de cards), senão abrir"),
            Action::Back => tr("voltar"),
            Action::Open => tr("abrir / tocar"),
            Action::Top => tr("topo"),
            Action::Bottom => tr("fim"),
            Action::HalfDown => tr("meia página abaixo"),
            Action::HalfUp => tr("meia página acima"),
            Action::PageDown => tr("página abaixo"),
            Action::PageUp => tr("página acima"),
            Action::Screen(i) if *i < 3 => ytune_core::i18n::trf("ir para {}", &[&tr(["Início", "Buscar", "Biblioteca"][*i])]),
            Action::Screen(i) => ytune_core::i18n::trf("Tocando: {}", &[&tr(["Fila", "Letra", "Tocando"][(*i - 3).min(2)])]),
            Action::FocusNext => tr("próximo painel"),
            Action::FocusPrev => tr("painel anterior"),
            Action::ToggleLyrics => tr("Tocando: alternar Fila / Letra"),
            Action::Browse => tr("voltar a navegar (do Tocando)"),
            Action::NowView => tr("abrir / fechar o Tocando"),
            Action::FilterNext => tr("próximo filtro da busca / aba da biblioteca"),
            Action::FilterPrev => tr("filtro / aba anterior"),
            Action::Search => tr("buscar"),
            Action::Palette => tr("paleta de comandos"),
            Action::Help => tr("ajuda"),
            Action::Toggle => tr("tocar / pausar"),
            Action::Next => tr("próxima música"),
            Action::Prev => tr("música anterior"),
            Action::SeekFwd => tr("avançar 5 s"),
            Action::SeekBack => tr("voltar 5 s"),
            Action::VolUp => tr("aumentar volume"),
            Action::VolDown => tr("diminuir volume"),
            Action::VolEdit => tr("digitar o volume (0 a 100)"),
            Action::Mute => tr("silenciar / tirar o silêncio"),
            Action::Shuffle => tr("aleatório"),
            Action::Repeat => tr("repetir: não / todas / uma"),
            Action::Like => tr("curtir / descurtir"),
            Action::Dislike => tr("não curti"),
            Action::Radio => tr("rádio da seleção"),
            Action::Enqueue => tr("adicionar à fila"),
            Action::PlayNext => tr("tocar em seguida"),
            Action::Remove => tr("remover da fila"),
            Action::MoveDown => tr("mover item da fila para baixo"),
            Action::MoveUp => tr("mover item da fila para cima"),
            Action::SkipAd => tr("apertar o Pular do YouTube (quando houver)"),
            Action::SendToRoom => tr("ouvir junto: enviar a seleção para a sala"),
            Action::SaveQueue => tr("salvar a fila numa playlist (S no painel da fila)"),
            Action::CopyLink => tr("copiar o link da música tocando"),
            Action::ToggleSidebar => tr("mostrar / esconder o painel de navegação"),
            Action::Redraw => tr("redesenhar"),
            Action::Quit => tr("sair"),
            Action::Command(c) => format!(":{c}"),
        }
    }
}

pub const DEFAULTS: &[(&str, &str)] = &[
    ("j", "down"),
    ("down", "down"),
    ("k", "up"),
    ("up", "up"),
    ("h", "back"),
    ("left", "left"),
    ("backspace", "back"),
    ("esc", "back"),
    ("l", "open"),
    ("right", "right"),
    ("enter", "open"),
    ("g g", "top"),
    ("home", "top"),
    ("G", "bottom"),
    ("end", "bottom"),
    ("ctrl+d", "half_down"),
    ("ctrl+u", "half_up"),
    ("pgdn", "page_down"),
    ("pgup", "page_up"),
    ("1", "screen:home"),
    ("2", "screen:search"),
    ("3", "screen:library"),
    ("4", "screen:queue"),
    ("5", "screen:lyrics"),
    ("6", "screen:playing"),
    ("tab", "focus"),
    ("shift+tab", "focus_prev"),
    ("]", "filter_next"),
    ("[", "filter_prev"),
    ("L", "toggle_lyrics"),
    ("b", "browse"),
    ("o", "now_playing"),
    ("/", "search"),
    (":", "palette"),
    ("?", "help"),
    ("space", "toggle"),
    ("n", "next"),
    (">", "next"),
    ("p", "prev"),
    ("<", "prev"),
    (".", "seek_fwd"),
    (",", "seek_back"),
    ("+", "vol_up"),
    ("=", "vol_up"),
    ("-", "vol_down"),
    ("V", "vol_edit"),
    ("m", "mute"),
    ("s", "shuffle"),
    ("r", "repeat"),
    ("f", "like"),
    ("F", "dislike"),
    ("R", "radio"),
    ("a", "enqueue"),
    ("N", "play_next"),
    ("d", "remove"),
    ("delete", "remove"),
    ("J", "move_down"),
    ("K", "move_up"),
    ("S", "skip_ad"),
    ("t", "send_to_room"),
    ("y", "copy_link"),
    ("ctrl+b", "toggle_sidebar"),
    ("ctrl+l", "redraw"),
    ("q", "quit"),
    ("ctrl+c", "quit"),
];

pub fn parse_seq(s: &str) -> Result<Vec<Key>, String> {
    let s = s.trim();
    if s == " " {
        return Ok(vec![Key { code: KeyCode::Char(' '), mods: KeyModifiers::NONE }]);
    }
    s.split_whitespace().map(Key::parse).collect()
}

pub enum Lookup {
    Action(Action),
    Pending,
    None,
}

pub struct Keymap {
    pub binds: HashMap<Vec<Key>, Action>,
    pending: Vec<Key>,
    pending_at: Option<Instant>,
}

impl Keymap {
    /// Defaults plus overrides; errors are returned (shown as a toast), never fatal.
    pub fn new(overrides: &BTreeMap<String, String>) -> (Keymap, Vec<String>) {
        let mut binds = HashMap::new();
        for (k, a) in DEFAULTS {
            binds.insert(parse_seq(k).expect("default key"), Action::parse(a).expect("default action"));
        }
        let mut errors = Vec::new();
        for (k, a) in overrides {
            match (parse_seq(k), a.trim()) {
                (Ok(seq), "none" | "") => {
                    binds.remove(&seq);
                }
                (Ok(seq), a) => match Action::parse(a) {
                    Ok(act) => {
                        binds.insert(seq, act);
                    }
                    Err(e) => errors.push(format!("[keys] \"{k}\": {e}")),
                },
                (Err(e), _) => errors.push(format!("[keys] \"{k}\": {e}")),
            }
        }
        (Keymap { binds, pending: vec![], pending_at: None }, errors)
    }

    pub fn feed(&mut self, k: Key) -> Lookup {
        if self.pending_at.map(|t| t.elapsed() > Duration::from_secs(1)).unwrap_or(false) {
            self.pending.clear();
        }
        self.pending.push(k.clone());
        if let Some(a) = self.binds.get(&self.pending) {
            let a = a.clone();
            self.pending.clear();
            return Lookup::Action(a);
        }
        if self.binds.keys().any(|s| s.len() > self.pending.len() && s.starts_with(&self.pending)) {
            self.pending_at = Some(Instant::now());
            return Lookup::Pending;
        }
        let was_seq = self.pending.len() > 1;
        self.pending.clear();
        if was_seq {
            return self.feed(k);
        }
        Lookup::None
    }

    pub fn pending_label(&self) -> String {
        self.pending.iter().map(|k| k.label()).collect::<Vec<_>>().join(" ")
    }

    /// (keys, description) for the help overlay, grouped by action in definition order.
    /// Bindings grouped by area for Configurações > Atalhos: (area title (pt), [(keys, description)]).
    pub fn help_groups(&self) -> Vec<(&'static str, Vec<(Vec<String>, String)>)> {
        let area = |a: &Action| match a {
            Action::Up | Action::Down | Action::Left | Action::Right | Action::Back | Action::Open | Action::Top | Action::Bottom | Action::HalfDown | Action::HalfUp | Action::PageDown | Action::PageUp | Action::Screen(_) | Action::FocusNext | Action::FocusPrev | Action::ToggleSidebar => 0,
            Action::Toggle | Action::Next | Action::Prev | Action::SeekFwd | Action::SeekBack | Action::VolUp | Action::VolDown | Action::VolEdit | Action::Mute | Action::Shuffle | Action::Repeat | Action::Like | Action::Dislike | Action::Radio | Action::SkipAd => 1,
            Action::Enqueue | Action::PlayNext | Action::Remove | Action::MoveDown | Action::MoveUp | Action::SendToRoom => 2,
            Action::ToggleLyrics | Action::Browse | Action::NowView | Action::FilterNext | Action::FilterPrev | Action::Search | Action::Palette | Action::Help => 3,
            _ => 4,
        };
        let names = ["Navegação", "Reprodução", "Fila", "Telas", "Outros"];
        let mut out: Vec<(&'static str, Vec<(Vec<String>, String)>)> = names.iter().map(|n| (*n, vec![])).collect();
        let mut seen: Vec<Action> = Vec::new();
        for a in DEFAULTS.iter().map(|(_, a)| Action::parse(a).unwrap()).chain(self.binds.values().cloned()) {
            if seen.contains(&a) {
                continue;
            }
            let mut keys: Vec<String> = self.binds.iter().filter(|(_, b)| **b == a).map(|(s, _)| s.iter().map(|k| k.label()).collect::<Vec<_>>().join(" ")).collect();
            keys.sort_by_key(|k| (k.len(), k.clone()));
            if !keys.is_empty() {
                out[area(&a)].1.push((keys, a.describe()));
            }
            seen.push(a);
        }
        out.retain(|(_, v)| !v.is_empty());
        out
    }

    pub fn help_rows(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut seen: Vec<Action> = Vec::new();
        for (_, a) in DEFAULTS.iter().map(|(k, a)| (k, Action::parse(a).unwrap())).chain(self.binds.values().cloned().map(|a| (&"", a))) {
            if seen.contains(&a) {
                continue;
            }
            let mut keys: Vec<String> =
                self.binds.iter().filter(|(_, b)| **b == a).map(|(s, _)| s.iter().map(|k| k.label()).collect::<Vec<_>>().join(" ")).collect();
            keys.sort_by_key(|k| (k.len(), k.clone()));
            if !keys.is_empty() {
                out.push((keys.join(", "), a.describe()));
            }
            seen.push(a);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyEventKind;

    fn ev(code: KeyCode, mods: KeyModifiers) -> Key {
        Key::from_event(&KeyEvent { code, modifiers: mods, kind: KeyEventKind::Press, state: ratatui::crossterm::event::KeyEventState::NONE })
    }

    #[test]
    fn parses_keys() {
        assert_eq!(Key::parse("ctrl+n").unwrap(), Key { code: KeyCode::Char('n'), mods: KeyModifiers::CONTROL });
        assert_eq!(Key::parse("space").unwrap().code, KeyCode::Char(' '));
        assert_eq!(Key::parse("shift+tab").unwrap().code, KeyCode::BackTab);
        assert_eq!(Key::parse("shift+j").unwrap().code, KeyCode::Char('J'));
        assert_eq!(Key::parse("F5").unwrap().code, KeyCode::F(5));
        assert!(Key::parse("hyper+x").is_err());
    }

    #[test]
    fn shifted_chars_match() {
        let (mut km, errs) = Keymap::new(&BTreeMap::new());
        assert!(errs.is_empty());
        assert!(matches!(km.feed(ev(KeyCode::Char('J'), KeyModifiers::SHIFT)), Lookup::Action(Action::MoveDown)));
        assert!(matches!(km.feed(ev(KeyCode::Char('?'), KeyModifiers::SHIFT)), Lookup::Action(Action::Help)));
        assert!(matches!(km.feed(ev(KeyCode::BackTab, KeyModifiers::SHIFT)), Lookup::Action(Action::FocusPrev)));
    }

    #[test]
    fn sequences() {
        let (mut km, _) = Keymap::new(&BTreeMap::new());
        assert!(matches!(km.feed(ev(KeyCode::Char('g'), KeyModifiers::NONE)), Lookup::Pending));
        assert!(matches!(km.feed(ev(KeyCode::Char('g'), KeyModifiers::NONE)), Lookup::Action(Action::Top)));
        // broken sequence: the second key is looked up on its own
        assert!(matches!(km.feed(ev(KeyCode::Char('g'), KeyModifiers::NONE)), Lookup::Pending));
        assert!(matches!(km.feed(ev(KeyCode::Char('j'), KeyModifiers::NONE)), Lookup::Action(Action::Down)));
    }

    #[test]
    fn overrides_and_errors() {
        let mut o = BTreeMap::new();
        o.insert("x".to_string(), "command:vol 50".to_string());
        o.insert("q".to_string(), "none".to_string());
        o.insert("ctrl+n".to_string(), "next".to_string());
        o.insert("z".to_string(), "fly".to_string());
        let (mut km, errs) = Keymap::new(&o);
        assert_eq!(errs.len(), 1);
        assert!(matches!(km.feed(ev(KeyCode::Char('x'), KeyModifiers::NONE)), Lookup::Action(Action::Command(c)) if c == "vol 50"));
        assert!(matches!(km.feed(ev(KeyCode::Char('q'), KeyModifiers::NONE)), Lookup::None));
        assert!(matches!(km.feed(ev(KeyCode::Char('n'), KeyModifiers::CONTROL)), Lookup::Action(Action::Next)));
        assert!(km.help_rows().iter().any(|(k, d)| k.contains("Ctrl-n") && d == "próxima música"));
    }
}
