// Command palette: parser, names with argument hints and fuzzy matching.
use crate::model::{parse_t, SEARCH_FILTERS};

#[derive(Clone, Debug, PartialEq)]
pub enum Rel {
    Abs(f64),
    Rel(f64),
}

#[derive(Clone, Debug, PartialEq)]
pub enum PlayTarget {
    Video(String),
    Playlist(String),
    Query(String),
}

/// `:together` arguments ("Ouvir junto").
#[derive(Clone, Debug, PartialEq)]
pub enum TogetherArg {
    /// no argument: the panel
    Show,
    Create,
    /// the code as typed (upper-cased and checked when run)
    Join(String),
    Leave,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Command {
    Play(PlayTarget),
    Search(usize, String),
    Radio(Option<String>),
    Like,
    Unlike,
    Dislike,
    Vol(Rel),
    Seek(Rel),
    Next,
    Prev,
    Pause,
    Resume,
    Shuffle,
    Repeat(Option<u8>),
    QueueClear,
    Theme(String),
    Lang(String),
    Login,
    Settings,
    Logout,
    Skip,
    /// "Salvar": the played part of the queue into a playlist
    Save,
    /// "O que há de novo": the release announcements
    News,
    Covers(String),
    Reload,
    /// ListenBrainz user token (Configurações > ListenBrainz)
    LbToken(String),
    /// install the newer release, then start again
    Update,
    /// listen together: panel, create, join, leave
    Together(TogetherArg),
    /// sends the selected song (or this id) to the listen-together room
    Send(Option<String>),
    Icons,
    Help,
    Quit,
}

/// (name, argument hint, description)
pub const COMMANDS: &[(&str, &str, &str)] = &[
    ("play", "<query|url|id>", "tocar uma música, link ou o primeiro resultado da busca"),
    ("search", "[songs|videos|albums|artists|playlists] <query>", "buscar"),
    ("radio", "[id]", "rádio da seleção ou de um id"),
    ("like", "", "curtir a música tocando"),
    ("unlike", "", "tirar a curtida"),
    ("dislike", "", "não curti a música tocando"),
    ("vol", "<0-100|+n|-n>", "volume"),
    ("seek", "<1:23|+10|-10>", "ir para um tempo"),
    ("next", "", "próxima música"),
    ("prev", "", "música anterior"),
    ("pause", "", "pausar"),
    ("update", "", "instalar a versão nova e reabrir"),
    ("resume", "", "continuar"),
    ("shuffle", "", "aleatório liga/desliga"),
    ("repeat", "[off|all|one]", "modo de repetição"),
    ("queue clear", "", "limpar a fila (mantém a que está tocando)"),
    ("theme", "cover|fixed|dark|light|mono", "tema"),
    ("lang", "auto|pt|en|es|de|fr|it", "idioma"),
    ("login", "", "entrar (abre a janela de login do Google)"),
    ("settings", "", "abrir Configurações"),
    ("logout", "", "sair (também sai do app de desktop)"),
    ("skip", "", "apertar o Pular do YouTube (só quando houver)"),
    ("save", "", "salvar a fila (até a música tocando) numa playlist"),
    ("news", "", "o que há de novo nesta versão"),
    ("covers", "auto|halfblocks|off", "capas"),
    ("reload", "", "recarregar o player"),
    ("together", "[create|join CÓDIGO|leave]", "ouvir junto: criar sala, entrar com código ou sair"),
    ("send", "[id]", "enviar a música selecionada para a sala de ouvir junto"),
    ("listenbrainz", "<token>", "conectar ao ListenBrainz com o seu token"),
    ("icons", "", "conferir a fonte de ícones (ytune --check-icons)"),
    ("help", "", "ajuda das teclas"),
    ("quit", "", "sair"),
];

fn video_id(s: &str) -> Option<String> {
    let ok = |id: &str| id.len() == 11 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_');
    if let Some(p) = s.find("v=") {
        let id: String = s[p + 2..].chars().take_while(|c| *c != '&' && *c != '#').collect();
        if ok(&id) {
            return Some(id);
        }
    }
    if let Some(p) = s.find("youtu.be/") {
        let id: String = s[p + 9..].chars().take_while(|c| *c != '?' && *c != '&').collect();
        if ok(&id) {
            return Some(id);
        }
    }
    ok(s).then(|| s.to_string())
}

fn playlist_id(s: &str) -> Option<String> {
    let p = s.find("list=")?;
    let id: String = s[p + 5..].chars().take_while(|c| *c != '&' && *c != '#').collect();
    (!id.is_empty()).then_some(id)
}

fn rel(arg: &str, time: bool) -> Result<Rel, String> {
    let a = arg.trim();
    let num = |s: &str| if time { parse_t(s) } else { s.parse::<f64>().ok() };
    if let Some(r) = a.strip_prefix('+') {
        return num(r).map(Rel::Rel).ok_or(format!("bad value '{a}'"));
    }
    if let Some(r) = a.strip_prefix('-') {
        return num(r).map(|v| Rel::Rel(-v)).ok_or(format!("bad value '{a}'"));
    }
    num(a).map(Rel::Abs).ok_or(format!("bad value '{a}'"))
}

pub fn parse(line: &str) -> Result<Command, String> {
    let line = line.trim().trim_start_matches(':').trim();
    let (name, arg) = line.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((line, ""));
    let need = |what: &str| if arg.is_empty() { Err(format!("{name}: missing {what}")) } else { Ok(()) };
    Ok(match name {
        "play" | "p" => {
            need("query, link or id")?;
            if let Some(pl) = playlist_id(arg).filter(|_| !arg.contains("v=")) {
                Command::Play(PlayTarget::Playlist(pl))
            } else if let Some(id) = video_id(arg) {
                Command::Play(PlayTarget::Video(id))
            } else {
                Command::Play(PlayTarget::Query(arg.to_string()))
            }
        }
        "search" | "s" => {
            need("query")?;
            let (first, rest) = arg.split_once(char::is_whitespace).unwrap_or((arg, ""));
            match SEARCH_FILTERS.iter().position(|(k, _)| !k.is_empty() && *k == first) {
                Some(f) if !rest.trim().is_empty() => Command::Search(f, rest.trim().to_string()),
                _ => Command::Search(0, arg.to_string()),
            }
        }
        "radio" => Command::Radio((!arg.is_empty()).then(|| video_id(arg).unwrap_or_else(|| arg.to_string()))),
        "like" => Command::Like,
        "unlike" => Command::Unlike,
        "dislike" => Command::Dislike,
        "vol" | "volume" => {
            need("value")?;
            Command::Vol(rel(arg, false)?)
        }
        "seek" => {
            need("time")?;
            Command::Seek(rel(arg, true)?)
        }
        "next" => Command::Next,
        "prev" | "previous" => Command::Prev,
        "pause" => Command::Pause,
        "resume" | "unpause" => Command::Resume,
        "shuffle" => Command::Shuffle,
        "repeat" => Command::Repeat(match arg {
            "" => None,
            "off" => Some(0),
            "all" => Some(1),
            "one" => Some(2),
            o => return Err(format!("repeat: unknown mode '{o}'")),
        }),
        "queue" if arg == "clear" => Command::QueueClear,
        "theme" => {
            need("cover|fixed|<preset>")?;
            Command::Theme(arg.to_string())
        }
        "lang" => {
            need("code")?;
            Command::Lang(arg.to_string())
        }
        "login" => Command::Login,
        "settings" => Command::Settings,
        "logout" => Command::Logout,
        "skip" => Command::Skip,
        "save" => Command::Save,
        "news" => Command::News,
        "covers" => match arg {
            "auto" | "halfblocks" | "off" => Command::Covers(arg.to_string()),
            _ => return Err("covers: auto|halfblocks|off".into()),
        },
        "reload" => Command::Reload,
        "listenbrainz" | "lb" => {
            need("token")?;
            Command::LbToken(arg.to_string())
        }
        "update" => Command::Update,
        "together" | "junto" => {
            let (sub, code) = arg.split_once(char::is_whitespace).map(|(a, b)| (a, b.trim())).unwrap_or((arg, ""));
            Command::Together(match sub {
                "" => TogetherArg::Show,
                "create" | "criar" => TogetherArg::Create,
                "join" | "entrar" if !code.is_empty() => TogetherArg::Join(code.to_string()),
                "join" | "entrar" => return Err("together join: missing code".into()),
                "leave" | "sair" => TogetherArg::Leave,
                o => return Err(format!("together: unknown '{o}' (create|join CODE|leave)")),
            })
        }
        // "suggest" is the v1 name
        "send" | "enviar" | "suggest" | "sugerir" => Command::Send(if arg.is_empty() {
            None
        } else {
            Some(video_id(arg).ok_or(format!("send: bad id '{arg}'"))?)
        }),
        "icons" | "icones" => Command::Icons,
        "help" => Command::Help,
        "quit" | "q" => Command::Quit,
        "" => return Err("empty command".into()),
        o => return Err(format!("unknown command '{o}'")),
    })
}

/// Subsequence match score (higher is better), None when `pat` is not a subsequence of `s`.
pub fn fuzzy(pat: &str, s: &str) -> Option<i32> {
    if pat.is_empty() {
        return Some(0);
    }
    let mut score = 0;
    let mut last: Option<usize> = None;
    let sc: Vec<char> = s.chars().collect();
    let mut i = 0;
    for p in pat.chars() {
        let p = p.to_ascii_lowercase();
        while i < sc.len() && sc[i].to_ascii_lowercase() != p {
            i += 1;
        }
        if i == sc.len() {
            return None;
        }
        score += if last.map(|l| l + 1 == i).unwrap_or(i == 0) { 3 } else { 1 };
        last = Some(i);
        i += 1;
    }
    Some(score - s.len() as i32 / 8)
}

/// Commands matching the first word of what is typed, best first.
pub fn matches(typed: &str) -> Vec<&'static (&'static str, &'static str, &'static str)> {
    let word = typed.trim_start_matches(':').trim_start();
    let head = word.split_whitespace().next().unwrap_or("");
    let has_arg = word.contains(char::is_whitespace) && !word.trim_end().eq(head);
    let mut v: Vec<(i32, &(&str, &str, &str))> = COMMANDS
        .iter()
        .filter_map(|c| {
            if has_arg {
                (c.0.split_whitespace().next() == Some(head)).then_some((100, c))
            } else {
                fuzzy(head, c.0).map(|s| (s, c))
            }
        })
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().map(|x| x.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse(":vol 50").unwrap(), Command::Vol(Rel::Abs(50.0)));
        assert_eq!(parse("vol -10").unwrap(), Command::Vol(Rel::Rel(-10.0)));
        assert_eq!(parse("seek 1:23").unwrap(), Command::Seek(Rel::Abs(83.0)));
        assert_eq!(parse("seek +10").unwrap(), Command::Seek(Rel::Rel(10.0)));
        assert_eq!(parse("search albums daft punk").unwrap(), Command::Search(3, "daft punk".into()));
        assert_eq!(parse("search daft punk").unwrap(), Command::Search(0, "daft punk".into()));
        assert_eq!(parse("play https://music.youtube.com/watch?v=dQw4w9WgXcQ&list=RD").unwrap(), Command::Play(PlayTarget::Video("dQw4w9WgXcQ".into())));
        assert_eq!(parse("play https://music.youtube.com/playlist?list=PLabc").unwrap(), Command::Play(PlayTarget::Playlist("PLabc".into())));
        assert_eq!(parse("play get lucky").unwrap(), Command::Play(PlayTarget::Query("get lucky".into())));
        assert_eq!(parse("repeat one").unwrap(), Command::Repeat(Some(2)));
        assert_eq!(parse("queue clear").unwrap(), Command::QueueClear);
        assert_eq!(parse("listenbrainz  abc-123 ").unwrap(), Command::LbToken("abc-123".into()));
        assert_eq!(parse("lb abc").unwrap(), Command::LbToken("abc".into()));
        assert!(parse("listenbrainz").is_err());
        assert_eq!(parse("together").unwrap(), Command::Together(TogetherArg::Show));
        assert_eq!(parse(":together create").unwrap(), Command::Together(TogetherArg::Create));
        assert_eq!(parse("together join ab23xy").unwrap(), Command::Together(TogetherArg::Join("ab23xy".into())));
        assert_eq!(parse("together leave").unwrap(), Command::Together(TogetherArg::Leave));
        assert!(parse("together join").is_err() && parse("together dance").is_err());
        assert_eq!(parse("send").unwrap(), Command::Send(None));
        assert_eq!(parse("suggest https://youtu.be/dQw4w9WgXcQ").unwrap(), Command::Send(Some("dQw4w9WgXcQ".into())));
        assert!(parse("suggest nope").is_err());
        assert!(parse("vol").is_err());
        assert!(parse("fly").is_err());
    }

    #[test]
    fn fuzzy_ranks() {
        let m = matches("sh");
        assert_eq!(m[0].0, "shuffle");
        let m = matches("vol 3");
        assert_eq!(m.len(), 1);
        assert!(fuzzy("xyz", "play").is_none());
    }
}
