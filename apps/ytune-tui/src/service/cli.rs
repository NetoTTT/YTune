// Quick commands: `ytune next`, `ytune status --json`, `ytune on` / `off`... Each talks to the service,
// prints one short answer and exits.
use super::ipc;
use crate::model::fmt_t;
use serde_json::{json, Value};
use std::time::Duration;
use ytune_core::i18n::{tr, trf};

#[derive(Debug, PartialEq)]
pub enum Cli {
    On { at_login: bool },
    /// `save` (`off --save`, updaters and installers): the service hands its playback state to the
    /// next one, which resumes it (PROTOCOL.md "Hand-over")
    Off { save: bool },
    /// the service itself (started by `on`)
    Service,
    Status { json: bool },
    Queue { json: bool },
    /// a service command with its arguments
    Cmd(String, Value),
    /// the build version, printed without talking to the service
    Version,
    /// `ytune ext ...` (extensions, alpha): run by main, it may ask on the terminal
    Ext(super::ext_cli::ExtCmd),
    /// `ytune discord ...`: Discord bot history link, run here without the service
    Discord(DiscordCmd),
}

#[derive(Debug, PartialEq)]
pub enum DiscordCmd {
    Link(String),
    Status,
    Unlink,
}

pub const USAGE: &str = "ytune [--standalone]           terminal UI (client of the background service)
ytune on [--at-login] | off      start / stop the background service
ytune play [\"search\"] | pause | toggle | stop | next | prev
ytune like | dislike | login
ytune vol <0-100|+N|-N>  |  seek <sec|m:ss|+N|-N>
ytune status [--json]  |  queue [--json]
ytune discord link <código> | status | unlink           histórico no bot do Discord
ytune version  |  --version     print the version
ytune update [--check]           update YTune TUI (the way it was installed)
ytune ext [list|install|add|on|off|remove|update|restart]   extensions (alpha, Windows + Linux; see ytune ext --help)
ytune --check-icons              check the icon font in this terminal and every Windows Terminal profile
ytune --install-icons [--wt-all-profiles] | --uninstall-icons   install / remove the icon font";

fn secs(s: &str) -> Option<f64> {
    match s.split_once(':') {
        Some((m, s)) => Some(m.parse::<f64>().ok()? * 60.0 + s.parse::<f64>().ok()?),
        None => s.parse().ok(),
    }
}

/// `+N` / `-N` relative, else absolute.
fn amount(s: Option<&String>, abs_key: &str) -> Result<Value, String> {
    let s = s.ok_or_else(|| tr("Falta o valor"))?;
    let bad = || trf("Valor inválido: {}", &[s]);
    if let Some(r) = s.strip_prefix('+') {
        return secs(r).map(|v| json!({ "rel": v })).ok_or_else(bad);
    }
    if let Some(r) = s.strip_prefix('-') {
        return secs(r).map(|v| json!({ "rel": -v })).ok_or_else(bad);
    }
    secs(s).map(|v| json!({ abs_key: v })).ok_or_else(bad)
}

/// `Ok(None)`: no subcommand, the terminal UI runs.
const DISCORD_LINK: &[&str] = &["link", "vincular", "verknuepfen", "verknüpfen", "lier", "collega", "連携", "绑定"];
const DISCORD_UNLINK: &[&str] = &["unlink", "desvincular", "trennen", "delier", "délier", "scollega", "連携解除", "解绑"];
const DISCORD_STATUS: &[&str] = &["status", "estado", "statut", "stato", "状態", "状态"];

pub fn parse(args: &[String]) -> Result<Option<Cli>, String> {
    let words: Vec<&String> = args.iter().skip(1).filter(|a| !a.starts_with("--")).collect();
    let flag = |f: &str| args.iter().any(|a| a == f);
    let json_out = flag("--json");
    let Some(first) = words.first() else { return Ok(None) };
    let rest: Vec<String> = words[1..].iter().map(|s| s.to_string()).collect();
    let cmd = |c: &str| Ok(Some(Cli::Cmd(c.into(), json!({}))));
    match first.as_str() {
        "on" => Ok(Some(Cli::On { at_login: flag("--at-login") })),
        "off" => Ok(Some(Cli::Off { save: flag("--save") })),
        "service" => Ok(Some(Cli::Service)),
        "status" => Ok(Some(Cli::Status { json: json_out })),
        "queue" => Ok(Some(Cli::Queue { json: json_out })),
        "version" => Ok(Some(Cli::Version)),
        "ext" | "extensions" => {
            let yes = flag("--yes") || args.iter().any(|a| a == "-y");
            let words: Vec<String> = rest.into_iter().filter(|w| w != "-y").collect();
            match super::ext_cli::parse(&words, yes) {
                Ok(c) => Ok(Some(Cli::Ext(c))),
                // not available here: every `ext ...` only says so
                Err(_) if !super::ext_cli::supported() => Ok(Some(Cli::Ext(super::ext_cli::ExtCmd::List))),
                Err(e) => Err(e),
            }
        }
        "discord" => match rest.first().map(|s| s.as_str()) {
            // English base + aliases in the app's languages (same words as the bot's localized commands).
            Some(w) if DISCORD_LINK.contains(&w) && rest.len() > 1 => Ok(Some(Cli::Discord(DiscordCmd::Link(rest[1..].join(""))))),
            Some(w) if DISCORD_LINK.contains(&w) => Err(tr("Falta o valor")),
            None => Ok(Some(Cli::Discord(DiscordCmd::Status))),
            Some(w) if DISCORD_STATUS.contains(&w) => Ok(Some(Cli::Discord(DiscordCmd::Status))),
            Some(w) if DISCORD_UNLINK.contains(&w) => Ok(Some(Cli::Discord(DiscordCmd::Unlink))),
            Some(o) => Err(trf("Comando desconhecido: {}", &[o])),
        },
        // ytune://play?v=ID (the share page): the scheme runs `ytune open <url>`
        "open" => match rest.first().and_then(|u| ytune_core::deeplink::parse(u)) {
            Some(id) => Ok(Some(Cli::Cmd("radio".into(), json!({ "song": crate::app::bare_song(&id) })))),
            None => Err(tr("Link inválido")),
        },
        "play" if !rest.is_empty() => Ok(Some(Cli::Cmd("play_query".into(), json!({ "q": rest.join(" ") })))),
        c @ ("play" | "pause" | "toggle" | "stop" | "next" | "prev" | "like" | "dislike" | "login") => cmd(c),
        "vol" | "volume" => Ok(Some(Cli::Cmd("vol".into(), amount(rest.first(), "v")?))),
        "seek" => Ok(Some(Cli::Cmd("seek".into(), amount(rest.first(), "t")?))),
        o => Err(trf("Comando desconhecido: {}", &[o])),
    }
}

pub fn format_status(s: &Value) -> String {
    let now = &s["now"];
    if now["want"].as_str().unwrap_or("").is_empty() {
        return tr("Nada tocando.");
    }
    let time = &s["time"];
    let icon = if time["playing"] == true { "▶" } else { "⏸" };
    let artist = now["artist"].as_str().unwrap_or("");
    let mut out = format!("{icon} {}", now["title"].as_str().unwrap_or(now["want"].as_str().unwrap_or("")));
    if !artist.is_empty() {
        out.push_str(&format!(" — {artist}"));
    }
    let d = time["dur"].as_f64().unwrap_or(0.0);
    out.push_str(&format!("  {} / {}", fmt_t(time["t"].as_f64().unwrap_or(0.0)), if d > 0.0 { fmt_t(d) } else { "-:--".into() }));
    if now["ad"] == true {
        out.push_str(&format!("  [{}]", tr("Anúncio")));
    }
    if now["rating"] == "like" {
        out.push_str("  ♥");
    }
    out.push_str(&format!("  vol {}%", now["volume"].as_u64().unwrap_or(0)));
    out
}

pub fn format_queue(q: &Value) -> String {
    let items = q["items"].as_array().cloned().unwrap_or_default();
    if items.is_empty() {
        return tr("Fila vazia.");
    }
    let cur = q["idx"].as_u64().map(|i| i as usize);
    items
        .iter()
        .enumerate()
        .map(|(i, x)| {
            let mark = if Some(i) == cur { "▶" } else { " " };
            format!("{mark} {:>3}. {} — {}", i + 1, x["title"].as_str().unwrap_or("?"), crate::model::song_sub(x))
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Starts the service unless one answers; true once it does.
pub fn ensure_running(ep: &str, spawn: &dyn Fn() -> Result<(), String>) -> Result<bool, String> {
    if ipc::alive(ep).is_some() {
        return Ok(false);
    }
    spawn()?;
    if ipc::wait_until(|| ipc::alive(ep).is_some(), Duration::from_secs(15)) {
        Ok(true)
    } else {
        Err(trf("Não deu para iniciar o serviço (veja {})", &[&super::daemon::log_path().display().to_string()]))
    }
}

fn not_running(json: bool) -> (i32, String) {
    (3, if json { json!({ "running": false }).to_string() } else { tr("O YTune não está rodando. Use: ytune on") })
}

/// Runs a quick command: (exit code, what to print).
pub fn run(c: Cli, ep: &str, spawn: &dyn Fn() -> Result<(), String>) -> (i32, String) {
    match c {
        Cli::Service => (2, String::new()),
        // main runs these with the terminal (questions); without one, nothing is confirmed
        Cli::Ext(c) => super::ext_cli::run(c, ep, spawn, &mut |_: &str| false, &mut |l: &str| println!("{l}")),
        Cli::Discord(d) => run_discord(d),
        Cli::Version => (0, format!("ytune-tui {}", env!("CARGO_PKG_VERSION"))),
        Cli::On { at_login } => match ensure_running(ep, spawn) {
            Ok(_) if at_login => (0, String::new()),
            Ok(false) => (0, tr("O YTune já está rodando.")),
            Ok(true) => (0, tr("YTune ligado.")),
            Err(e) => (1, e),
        },
        Cli::Off { save } => {
            let Ok(mut cl) = ipc::Client::connect(ep) else { return (0, tr("O YTune não está rodando.")) };
            let args = if save { json!({ "save": true }) } else { json!({}) };
            if let Err(e) = cl.call("shutdown", args) {
                return (1, e);
            }
            drop(cl);
            if ipc::wait_until(|| ipc::alive(ep).is_none(), Duration::from_secs(10)) {
                (0, tr("YTune desligado."))
            } else {
                (1, tr("O serviço não parou a tempo"))
            }
        }
        Cli::Status { json } | Cli::Queue { json } => {
            let queue = matches!(c, Cli::Queue { .. });
            let Ok(mut cl) = ipc::Client::connect(ep) else { return not_running(json) };
            match cl.call(if queue { "queue" } else { "status" }, json!({})) {
                Ok(d) if json => (0, serde_json::to_string_pretty(&d).unwrap_or_default()),
                Ok(d) => (0, if queue { format_queue(&d) } else { format_status(&d) }),
                Err(e) => (1, e),
            }
        }
        Cli::Cmd(cmd, args) => {
            // these make sense with nothing running: start the service for them
            if matches!(cmd.as_str(), "play_query" | "radio" | "login") {
                if let Err(e) = ensure_running(ep, spawn) {
                    return (1, e);
                }
            }
            let Ok(mut cl) = ipc::Client::connect(ep) else { return not_running(false) };
            match cl.call(&cmd, args.clone()) {
                Ok(d) => (
                    0,
                    match cmd.as_str() {
                        "play_query" => trf("Procurando: {}", &[args["q"].as_str().unwrap_or("")]),
                        "login" => tr("Entre na janela que abriu"),
                        "radio" => format!("ytune://play?v={}", args["song"]["videoId"].as_str().unwrap_or("")),
                        "vol" => format!("vol {}%", d["now"]["volume"]),
                        _ => format_status(&d),
                    },
                ),
                Err(e) => (1, e),
            }
        }
    }
}

/// `ytune discord ...`: talks only to the YTune bot Worker (never to Discord itself).
fn run_discord(d: DiscordCmd) -> (i32, String) {
    use ytune_core::discord_sync::{self, LinkError};
    match d {
        DiscordCmd::Link(code) => match discord_sync::link(&code) {
            Ok(l) => {
                let mut out = if l.name.is_empty() { tr("Discord vinculado") } else { trf("Discord vinculado: {}", &[&l.name]) };
                if let Some(rc) = l.recovery_code {
                    out.push('\n');
                    out.push_str(&trf("Código de recuperação (guarde num lugar seguro): {}", &[&rc]));
                }
                (0, out)
            }
            Err(e) => (
                1,
                match e {
                    LinkError::BadCode => tr("Código inválido ou expirado. Gere outro com /vincular"),
                    LinkError::Conflict => tr("Essa conta do Discord já tem outro histórico"),
                    LinkError::Network => tr("Sem conexão com o serviço; tentaremos de novo"),
                    LinkError::Other => tr("Algo deu errado no envio"),
                },
            ),
        },
        DiscordCmd::Status => {
            let s = discord_sync::status();
            if !s.linked {
                return (0, tr("Não vinculado. Use /vincular no bot e depois: ytune discord vincular <código>"));
            }
            let who = if s.name.is_empty() { tr("Vinculado") } else { trf("Vinculado: {}", &[&s.name]) };
            let mut out = format!("{who} • {}", trf("{} músicas na fila", &[&s.pending.to_string()]));
            if let Some(rc) = s.recovery {
                out.push('\n');
                out.push_str(&trf("Código de recuperação (guarde num lugar seguro): {}", &[&rc]));
            }
            (0, out)
        }
        DiscordCmd::Unlink => {
            discord_sync::unlink();
            (0, tr("Discord desvinculado. Para apagar o histórico, use /apagar no bot"))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn a(s: &str) -> Vec<String> {
        std::iter::once("ytune").chain(s.split(' ').filter(|w| !w.is_empty())).map(String::from).collect()
    }

    #[test]
    fn parses_commands() {
        assert_eq!(parse(&a("")).unwrap(), None);
        assert_eq!(parse(&a("--standalone --log=x")).unwrap(), None);
        assert_eq!(parse(&a("on --at-login")).unwrap(), Some(Cli::On { at_login: true }));
        assert_eq!(parse(&a("status --json")).unwrap(), Some(Cli::Status { json: true }));
        assert_eq!(parse(&a("version")).unwrap(), Some(Cli::Version));
        assert_eq!(parse(&a("off")).unwrap(), Some(Cli::Off { save: false }));
        assert_eq!(parse(&a("off --save")).unwrap(), Some(Cli::Off { save: true }));
        assert_eq!(parse(&a("play daft punk")).unwrap(), Some(Cli::Cmd("play_query".into(), json!({ "q": "daft punk" }))));
        assert_eq!(parse(&a("play")).unwrap(), Some(Cli::Cmd("play".into(), json!({}))));
        assert_eq!(parse(&a("open ytune://play?v=dQw4w9WgXcQ")).unwrap(), Some(Cli::Cmd("radio".into(), json!({ "song": crate::app::bare_song("dQw4w9WgXcQ") }))));
        assert!(parse(&a("open ytune://evil?v=dQw4w9WgXcQ")).is_err());
        assert!(parse(&a("open")).is_err());
        assert_eq!(parse(&a("seek +10")).unwrap(), Some(Cli::Cmd("seek".into(), json!({ "rel": 10.0 }))));
        assert_eq!(parse(&a("seek -5")).unwrap(), Some(Cli::Cmd("seek".into(), json!({ "rel": -5.0 }))));
        assert_eq!(parse(&a("seek 1:30")).unwrap(), Some(Cli::Cmd("seek".into(), json!({ "t": 90.0 }))));
        assert_eq!(parse(&a("vol 40")).unwrap(), Some(Cli::Cmd("vol".into(), json!({ "v": 40.0 }))));
        assert!(parse(&a("vol")).is_err());
        assert!(parse(&a("vol x")).is_err());
        assert!(parse(&a("dance")).is_err());
        assert_eq!(parse(&a("discord vincular K7P-29Q")).unwrap(), Some(Cli::Discord(DiscordCmd::Link("K7P-29Q".into()))));
        assert_eq!(parse(&a("discord status")).unwrap(), Some(Cli::Discord(DiscordCmd::Status)));
        assert_eq!(parse(&a("discord desvincular")).unwrap(), Some(Cli::Discord(DiscordCmd::Unlink)));
        assert!(parse(&a("discord vincular")).is_err());
        assert_eq!(parse(&a("discord link K7P-29Q")).unwrap(), Some(Cli::Discord(DiscordCmd::Link("K7P-29Q".into()))));
        assert_eq!(parse(&a("discord trennen")).unwrap(), Some(Cli::Discord(DiscordCmd::Unlink)));
        assert_eq!(parse(&a("discord 状態")).unwrap(), Some(Cli::Discord(DiscordCmd::Status)));
        assert_eq!(parse(&a("ext")).unwrap(), Some(Cli::Ext(super::super::ext_cli::ExtCmd::List)));
        assert_eq!(parse(&a("ext install ublock --yes")).unwrap(), Some(Cli::Ext(super::super::ext_cli::ExtCmd::Install { id: "ublock".into(), yes: true })));
        assert_eq!(parse(&a("ext on ublock")).unwrap(), Some(Cli::Ext(super::super::ext_cli::ExtCmd::One("ublock".into(), true))));
        if super::super::ext_cli::supported() {
            assert!(parse(&a("ext dance")).is_err());
        } else {
            assert_eq!(parse(&a("ext dance")).unwrap(), Some(Cli::Ext(super::super::ext_cli::ExtCmd::List)));
        }
        // the version never needs the service
        let spawn = || Ok(());
        assert_eq!(run(Cli::Version, "unused", &spawn), (0, format!("ytune-tui {}", env!("CARGO_PKG_VERSION"))));
    }

    #[test]
    fn formats_status_and_queue() {
        let s = json!({ "now": { "want": "abc", "title": "One More Time", "artist": "Daft Punk", "rating": "like", "volume": 70, "ad": false }, "time": { "t": 65.0, "dur": 320.0, "playing": true } });
        let out = format_status(&s);
        assert!(out.starts_with("▶ One More Time — Daft Punk  1:05 / 5:20"), "{out}");
        assert!(out.contains("vol 70%"));
        assert!(!format_status(&json!({ "now": { "want": "" } })).contains('▶'));
        let q = json!({ "items": [{ "title": "A", "artist": "X" }, { "title": "B", "artist": "Y" }], "idx": 1 });
        let out = format_queue(&q);
        assert!(out.lines().nth(1).unwrap().starts_with("▶   2. B"), "{out}");
    }

    #[test]
    fn on_off_lifecycle() {
        let ep = ipc::test_endpoint("cli");
        let handle: std::sync::Mutex<Option<std::thread::JoinHandle<Result<(), super::super::server::StartError>>>> = Default::default();
        let spawn = || -> Result<(), String> {
            let ep2 = ep.clone();
            *handle.lock().unwrap() = Some(std::thread::spawn(move || super::super::server::run(ep2, true)));
            Ok(())
        };
        assert_eq!(run(Cli::Status { json: true }, &ep, &spawn).0, 3);
        assert_eq!(run(Cli::Cmd("next".into(), json!({})), &ep, &spawn).0, 3);
        assert_eq!(run(Cli::Off { save: false }, &ep, &spawn), (0, tr("O YTune não está rodando.")));
        assert_eq!(run(Cli::On { at_login: false }, &ep, &spawn), (0, tr("YTune ligado.")));
        assert_eq!(run(Cli::On { at_login: false }, &ep, &spawn), (0, tr("O YTune já está rodando.")));
        assert_eq!(run(Cli::On { at_login: true }, &ep, &spawn), (0, String::new()));
        let (code, out) = run(Cli::Status { json: true }, &ep, &spawn);
        assert_eq!(code, 0);
        assert!(serde_json::from_str::<Value>(&out).unwrap()["session"].is_object());
        assert_eq!(run(Cli::Status { json: false }, &ep, &spawn).1, tr("Nada tocando."));
        assert_eq!(run(Cli::Queue { json: false }, &ep, &spawn).1, tr("Fila vazia."));
        assert_eq!(run(Cli::Cmd("vol".into(), json!({ "v": 33 })), &ep, &spawn), (0, "vol 33%".into()));
        assert_eq!(run(Cli::Off { save: false }, &ep, &spawn), (0, tr("YTune desligado.")));
        handle.lock().unwrap().take().unwrap().join().unwrap().unwrap();
        assert_eq!(run(Cli::Status { json: false }, &ep, &spawn).0, 3);
    }
}
