// `ytune://play?v=<videoId>` deep links (the share page's "Abrir no YTune" button). Only that exact
// shape is accepted; anything else is ignored, so a crafted link can never reach more than "play
// this 11-character id".

pub const SCHEME: &str = "ytune";

/// The video id of a `ytune://play?v=ID` link (also `ytune://play/?v=ID` and a trailing slash).
/// None for any other host, path, extra query parameter or malformed id.
pub fn parse(url: &str) -> Option<String> {
    let url = url.trim();
    let rest = url.get(..8).filter(|p| p.eq_ignore_ascii_case("ytune://")).map(|_| &url[8..])?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let (path, query) = rest.split_once('?')?;
    if path != "play" && path != "play/" {
        return None;
    }
    let id = query.strip_prefix("v=")?;
    valid_id(id).then(|| id.to_string())
}

/// The first deep link among the command-line arguments.
pub fn from_args<I: IntoIterator<Item = String>>(args: I) -> Option<String> {
    args.into_iter().find_map(|a| parse(&a))
}

/// A YouTube video id: exactly 11 of [A-Za-z0-9_-].
pub fn valid_id(id: &str) -> bool {
    id.len() == 11 && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_play_link() {
        assert_eq!(parse("ytune://play?v=dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(parse("ytune://play/?v=dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(parse("ytune://play?v=dQw4w9WgXcQ/").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(parse("ytune://play?v=a-b_c-d_e-F").as_deref(), Some("a-b_c-d_e-F"));
        assert_eq!(parse("YTUNE://play?v=dQw4w9WgXcQ").as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(parse("  ytune://play?v=dQw4w9WgXcQ  ").as_deref(), Some("dQw4w9WgXcQ"));
    }

    #[test]
    fn rejects_bad_ids() {
        for u in [
            "ytune://play?v=",
            "ytune://play?v=short",
            "ytune://play?v=dQw4w9WgXcQX",
            "ytune://play?v=dQw4w9WgX.Q",
            "ytune://play?v=dQw4w9WgX Q",
            "ytune://play?v=dQw4w9WgXçQ",
            "ytune://play?v=dQw4w9WgX%51",
        ] {
            assert_eq!(parse(u), None, "{u}");
        }
    }

    #[test]
    fn rejects_other_hosts_schemes_and_paths() {
        for u in [
            "ytune://open?v=dQw4w9WgXcQ",
            "ytune://playlist?v=dQw4w9WgXcQ",
            "ytune://play/x?v=dQw4w9WgXcQ",
            "ytune://evil/play?v=dQw4w9WgXcQ",
            "ytune:play?v=dQw4w9WgXcQ",
            "https://play?v=dQw4w9WgXcQ",
            "https://music.youtube.com/watch?v=dQw4w9WgXcQ",
            "ytune://play",
            "ytune://",
            "",
            "--minimized",
        ] {
            assert_eq!(parse(u), None, "{u}");
        }
    }

    #[test]
    fn rejects_injection_attempts() {
        for u in [
            "ytune://play?v=abc&x=",
            "ytune://play?v=dQw4w9WgXcQ&x=1",
            "ytune://play?x=1&v=dQw4w9WgXcQ",
            "ytune://play?v=dQw4w9WgXcQ#frag",
            "ytune://play?v=dQw4w9WgXcQ\n--service",
            "ytune://play?v=dQw4w9WgXcQ\" --script=quit",
            "ytune://play?v=dQw4w9WgXcQ/extra",
            "ytune://play?v=../../etc/pa",
            "ytune://play?vv=dQw4w9WgXcQ",
            "ytune://play??v=dQw4w9WgXcQ",
        ] {
            assert_eq!(parse(u), None, "{u:?}");
        }
    }

    #[test]
    fn finds_the_link_among_arguments() {
        let args = ["ytune-lite.exe", "--minimized", "ytune://play?v=dQw4w9WgXcQ"].map(String::from);
        assert_eq!(from_args(args).as_deref(), Some("dQw4w9WgXcQ"));
        assert_eq!(from_args(["ytune-lite.exe", "ytune://nope"].map(String::from)), None);
    }
}
