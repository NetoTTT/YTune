// `ytune ext ...`: browser extensions (alpha, Windows and Linux). The store, the catalog and installing
// live in ytune_core::ext; the player (the background service, or --standalone / the desktop app)
// applies them when it starts, so every change ends with how to restart it (never done silently).
// Elsewhere every subcommand only says "coming soon".
use super::ipc;
use serde_json::json;
use std::cmp::Ordering;
use std::path::PathBuf;
use std::time::Duration;
use ytune_core::ext::{self, CatalogExt, Registry};
use ytune_core::i18n::{tr, trf};

#[derive(Debug, PartialEq)]
pub enum ExtCmd {
    List,
    Install { id: String, yes: bool },
    Add { path: String, yes: bool },
    /// the master switch
    Master(bool),
    /// one extension on / off
    One(String, bool),
    Remove(String),
    Update(Option<String>),
    Restart,
}

pub const USAGE: &str = "ytune ext [list]                 extensions (alpha; Linux: declarative): state, installed, catalog
ytune ext install <id> [--yes]   install from the YTune catalog  |  ext add <folder|zip> [--yes]
ytune ext on|off [id]            master switch, or one extension  |  ext remove <id>
ytune ext update [id]  |  ext restart   update from the catalog / restart the player to apply";

/// Extensions work here: Windows (WebView2 players, the full runtime) and Linux (WebKitGTK players,
/// the declarative tier: the package's network rules, scriptlets and CSS).
pub fn supported() -> bool {
    cfg!(windows) || cfg!(target_os = "linux")
}

/// The platform's limit, shown with the section / list ("" where extensions run in full).
pub fn platform_note() -> String {
    if cfg!(target_os = "linux") { tr("Linux: bloqueio declarativo (alpha)") } else { String::new() }
}

pub fn soon() -> String {
    tr("Extensões: em breve (ainda não disponível neste sistema)")
}

/// `words`: what follows `ext` (no `--` flags); `yes`: --yes / -y.
pub fn parse(words: &[String], yes: bool) -> Result<ExtCmd, String> {
    let usage = || trf("Uso: {}", &[USAGE]);
    let arg = |i: usize| words.get(i).cloned().ok_or_else(usage);
    let sub = words.first().map(String::as_str).unwrap_or("list");
    let c = match sub {
        "list" | "ls" => ExtCmd::List,
        "install" => ExtCmd::Install { id: arg(1)?, yes },
        // a path may hold spaces when the shell split it (unquoted)
        "add" => ExtCmd::Add { path: if words.len() > 1 { words[1..].join(" ") } else { arg(1)? }, yes },
        "on" | "off" => match words.get(1) {
            Some(id) => ExtCmd::One(id.clone(), sub == "on"),
            None => ExtCmd::Master(sub == "on"),
        },
        "remove" | "rm" | "uninstall" => ExtCmd::Remove(arg(1)?),
        "update" => ExtCmd::Update(words.get(1).cloned()),
        "restart" => ExtCmd::Restart,
        _ => return Err(usage()),
    };
    if !matches!(c, ExtCmd::Add { .. }) && words.len() > 2 {
        return Err(usage());
    }
    Ok(c)
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).build().into()
}

fn catalog() -> Result<Vec<CatalogExt>, String> {
    let c = ext::fetch_catalog(&agent())?;
    Ok(c.visible(ext::os_name(), env!("CARGO_PKG_VERSION")).into_iter().cloned().collect())
}

/// What the player runs with, as far as this front end can tell.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Player {
    /// the state could not be read (an older service without `ext_state`, a timeout...)
    #[default]
    Unknown,
    /// no service answers, or it has not started its player yet
    NotRunning,
    /// the running player's ytune_core::ext::state_signature
    Running(String),
}

/// Asks the background service (`ext_state`).
pub fn player_state(ep: &str) -> Player {
    let Ok(mut c) = ipc::Client::connect(ep) else { return Player::NotRunning };
    match c.call("ext_state", json!({})) {
        Ok(v) => match v["effective"].as_str() {
            Some(e) => Player::Running(e.to_string()),
            None => Player::NotRunning,
        },
        Err(_) => Player::Unknown,
    }
}

/// The four outcomes of a change.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Restart,
    NotRunning,
    Matches,
    Unknown,
}

pub fn status(p: &Player, master: bool, reg: &Registry) -> Status {
    match p {
        Player::Unknown => Status::Unknown,
        Player::NotRunning => Status::NotRunning,
        Player::Running(e) if ext::needs_restart(Some(e), master, reg) => Status::Restart,
        Player::Running(_) => Status::Matches,
    }
}

pub fn status_text(s: Status) -> String {
    match s {
        Status::Restart => trf("Reinicie o player para aplicar as mudanças: {}", &["ytune ext restart"]),
        Status::NotRunning => tr("As mudanças valem quando o player iniciar."),
        Status::Matches => tr("O player já está usando esta configuração"),
        Status::Unknown => trf("Não foi possível verificar o player (serviço antigo?) — para aplicar: {}", &["ytune ext restart"]),
    }
}

/// The one status line after a change (never empty).
pub fn after_change(p: &Player, master: bool, reg: &Registry) -> String {
    status_text(status(p, master, reg))
}

/// Shown when an extension is switched on while the master switch is off.
pub fn master_off_hint() -> String {
    trf("As extensões estão desligadas — ative com {} (ou em Configurações > Extensões)", &["ytune ext on"])
}

/// The `ytune ext` / `ytune ext list` text.
pub fn format_list(master: bool, reg: &Registry, cat: &Result<Vec<CatalogExt>, String>, restart: &str, lang: &str) -> String {
    let mut out = vec![if master { tr("Extensões (alpha): ligadas") } else { tr("Extensões (alpha): desligadas") }];
    let note = platform_note();
    if !note.is_empty() {
        out.push(note);
    }
    out.push(String::new());
    if reg.extensions.is_empty() {
        out.push(tr("Nenhuma extensão instalada"));
    } else {
        out.push(tr("Instaladas:"));
        for e in &reg.extensions {
            let state = if e.enabled { tr("ligada") } else { tr("desligada") };
            let src = if e.source == "manual" { tr("manual") } else { tr("catálogo") };
            let mut line = format!("  {}  {}  v{}  [{state}]  {src}", e.id, e.name, e.version);
            if let Ok(c) = cat {
                if let Some(x) = c.iter().find(|x| x.id == e.id && e.source != "manual" && ext::version_cmp(&x.version, &e.version) == Ordering::Greater) {
                    line.push_str(&format!("  ({})", trf("atualização: {}", &[&x.version])));
                }
            }
            out.push(line);
        }
    }
    out.push(String::new());
    match cat {
        Ok(c) => {
            let new: Vec<&CatalogExt> = c.iter().filter(|x| reg.get(&x.id).is_none()).collect();
            if new.is_empty() {
                out.push(tr("Nada novo no catálogo"));
            } else {
                out.push(tr("Disponíveis no catálogo:"));
                for x in new {
                    let d = x.description_for(lang).lines().next().unwrap_or("");
                    out.push(format!("  {}  {}  — {d}", x.id, x.name));
                }
            }
        }
        Err(e) => out.push(trf("Não foi possível carregar o catálogo: {}", &[e])),
    }
    if !restart.is_empty() {
        out.push(String::new());
        out.push(restart.to_string());
    }
    out.join("\n")
}

/// What `install` shows before asking.
pub fn describe(x: &CatalogExt, lang: &str) -> String {
    let mut out = vec![format!("{} v{}", x.name, x.version)];
    let d = x.description_for(lang);
    if !d.is_empty() {
        out.push(d.to_string());
    }
    if !x.author.is_empty() {
        out.push(trf("Autor: {}", &[&x.author]));
    }
    if !x.license.is_empty() {
        out.push(trf("Licença: {}", &[&x.license]));
    }
    let none = tr("nenhuma");
    out.push(trf("Permissões: {}", &[&if x.permissions.is_empty() { none.clone() } else { x.permissions.join(", ") }]));
    out.push(trf("Sites: {}", &[&if x.host_permissions.is_empty() { none } else { x.host_permissions.join(", ") }]));
    out.join("\n")
}

/// Runs one subcommand. `ask` shows a question and answers yes / no; `say` prints a line as it
/// goes (long downloads). Returns (exit code, the last text).
pub fn run(c: ExtCmd, ep: &str, spawn: &dyn Fn() -> Result<(), String>, ask: &mut dyn FnMut(&str) -> bool, say: &mut dyn FnMut(&str)) -> (i32, String) {
    run_on(c, supported(), ep, spawn, ask, say)
}

pub fn run_on(c: ExtCmd, supported: bool, ep: &str, spawn: &dyn Fn() -> Result<(), String>, ask: &mut dyn FnMut(&str) -> bool, say: &mut dyn FnMut(&str)) -> (i32, String) {
    if !supported {
        return (0, soon());
    }
    let lang = ytune_core::i18n::lang();
    let root = ext::root();
    let done = |msg: String| -> (i32, String) {
        let reg = Registry::load();
        let tail = after_change(&player_state(ep), ext::master_on(), &reg);
        (0, format!("{msg}\n{tail}"))
    };
    let master_on_note = || -> Option<String> {
        if ext::master_on() {
            return None;
        }
        ext::set_master(true).ok().map(|_| tr("Extensões ligadas (estavam desligadas)."))
    };
    match c {
        ExtCmd::List => {
            let reg = Registry::load();
            let master = ext::master_on();
            // only what needs doing: "applies at the next start" / "already in use" are noise here
            let p = player_state(ep);
            let restart = match status(&p, master, &reg) {
                Status::Restart | Status::Unknown => after_change(&p, master, &reg),
                _ => String::new(),
            };
            (0, format_list(master, &reg, &catalog(), &restart, lang))
        }
        ExtCmd::Install { id, yes } => {
            let cat = match catalog() {
                Ok(c) => c,
                Err(e) => return (1, trf("Não foi possível carregar o catálogo: {}", &[&e])),
            };
            let Some(x) = cat.into_iter().find(|x| x.id == id) else { return (1, trf("Extensão desconhecida: {}", &[&id])) };
            say(&describe(&x, lang));
            if !yes && !ask(&tr("Instalar? [y/N] ")) {
                return (1, tr("Cancelado."));
            }
            say(&trf("Baixando e verificando {}…", &[&x.name]));
            match ext::install_from_catalog(&agent(), &x) {
                Ok(e) => {
                    let _ = ext::set_enabled(&root, &e.id, true);
                    let mut msg = trf("{} instalada", &[&e.name]);
                    if let Some(n) = master_on_note() {
                        msg = format!("{msg}\n{n}");
                    }
                    done(msg)
                }
                Err(e) => (1, trf("Falhou: {}", &[&e])),
            }
        }
        ExtCmd::Add { path, yes } => {
            let p = PathBuf::from(&path);
            if !p.exists() {
                return (1, trf("Não encontrado: {}", &[&path]));
            }
            say(&tr("Extensão não validada pelo YTune: instale só o que você confia"));
            if !yes && !ask(&tr("Instalar? [y/N] ")) {
                return (1, tr("Cancelado."));
            }
            match ext::install_manual(&root, &p) {
                Ok(e) => {
                    let mut msg = format!("{} ({})", trf("{} instalada", &[&e.name]), e.id);
                    if let Some(n) = master_on_note() {
                        msg = format!("{msg}\n{n}");
                    }
                    done(msg)
                }
                Err(e) => (1, trf("Falhou: {}", &[&e])),
            }
        }
        ExtCmd::Master(on) => match ext::set_master(on) {
            Ok(()) => done(if on { tr("Extensões ligadas.") } else { tr("Extensões desligadas.") }),
            Err(e) => (1, trf("Falhou: {}", &[&e])),
        },
        ExtCmd::One(id, on) => {
            let name = Registry::load().get(&id).map(|e| e.name.clone());
            let Some(name) = name else { return (1, trf("Não está instalada: {}", &[&id])) };
            match ext::set_enabled(&root, &id, on) {
                Ok(()) => {
                    let mut msg = if on { trf("{} ligada.", &[&name]) } else { trf("{} desligada.", &[&name]) };
                    if on && !ext::master_on() {
                        msg = format!("{msg}\n{}", master_off_hint());
                    }
                    done(msg)
                }
                Err(e) => (1, trf("Falhou: {}", &[&e])),
            }
        }
        ExtCmd::Remove(id) => {
            let Some(name) = Registry::load().get(&id).map(|e| e.name.clone()) else { return (1, trf("Não está instalada: {}", &[&id])) };
            match ext::uninstall(&root, &id) {
                Ok(()) => done(trf("{} removida.", &[&name])),
                Err(e) => (1, trf("Falhou: {}", &[&e])),
            }
        }
        ExtCmd::Update(id) => {
            let reg = Registry::load();
            if let Some(id) = &id {
                if reg.get(id).is_none() {
                    return (1, trf("Não está instalada: {}", &[id]));
                }
            }
            let cat = match catalog() {
                Ok(c) => c,
                Err(e) => return (1, trf("Não foi possível carregar o catálogo: {}", &[&e])),
            };
            let todo: Vec<CatalogExt> = reg
                .extensions
                .iter()
                .filter(|e| e.source != "manual" && id.as_ref().is_none_or(|i| *i == e.id))
                .filter_map(|e| cat.iter().find(|x| x.id == e.id && ext::version_cmp(&x.version, &e.version) == Ordering::Greater).cloned())
                .collect();
            if todo.is_empty() {
                return (0, tr("Tudo atualizado."));
            }
            let mut failed = false;
            let mut lines = vec![];
            for x in todo {
                say(&trf("Baixando e verificando {}…", &[&x.name]));
                match ext::install_from_catalog(&agent(), &x) {
                    Ok(e) => lines.push(trf("{} atualizada para {}", &[&e.name, &e.version])),
                    Err(e) => {
                        failed = true;
                        lines.push(format!("{}: {}", x.name, trf("Falhou: {}", &[&e])));
                    }
                }
            }
            let (_, out) = done(lines.join("\n"));
            (if failed { 1 } else { 0 }, out)
        }
        ExtCmd::Restart => {
            if ipc::alive(ep).is_none() {
                return (0, tr("O YTune não está rodando: as mudanças valem quando ele ligar."));
            }
            say(&tr("Reiniciando…"));
            // the service saves what is playing and the next one resumes it (PROTOCOL.md "Hand-over")
            if let Err(e) = ytune_service::client::stop_for_update(ep) {
                return (1, trf("Falhou: {}", &[&e]));
            }
            match super::cli::ensure_running(ep, spawn) {
                Ok(_) => (0, tr("Player reiniciado.")),
                Err(e) => (1, e),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(s: &str) -> Vec<String> {
        s.split(' ').filter(|w| !w.is_empty()).map(String::from).collect()
    }

    #[test]
    fn parses_ext_subcommands() {
        assert_eq!(parse(&w(""), false).unwrap(), ExtCmd::List);
        assert_eq!(parse(&w("list"), false).unwrap(), ExtCmd::List);
        assert_eq!(parse(&w("install ublock"), true).unwrap(), ExtCmd::Install { id: "ublock".into(), yes: true });
        assert_eq!(parse(&w("add C:/x/my ext.zip"), false).unwrap(), ExtCmd::Add { path: "C:/x/my ext.zip".into(), yes: false });
        assert_eq!(parse(&w("on"), false).unwrap(), ExtCmd::Master(true));
        assert_eq!(parse(&w("off"), false).unwrap(), ExtCmd::Master(false));
        assert_eq!(parse(&w("off ublock"), false).unwrap(), ExtCmd::One("ublock".into(), false));
        assert_eq!(parse(&w("remove ublock"), false).unwrap(), ExtCmd::Remove("ublock".into()));
        assert_eq!(parse(&w("update"), false).unwrap(), ExtCmd::Update(None));
        assert_eq!(parse(&w("update ublock"), false).unwrap(), ExtCmd::Update(Some("ublock".into())));
        assert_eq!(parse(&w("restart"), false).unwrap(), ExtCmd::Restart);
        assert!(parse(&w("install"), false).is_err());
        assert!(parse(&w("remove"), false).is_err());
        assert!(parse(&w("dance"), false).is_err());
        assert!(parse(&w("on a b"), false).is_err());
    }

    #[test]
    fn coming_soon_where_not_supported() {
        let spawn = || Ok(());
        let mut ask = |_: &str| -> bool { panic!("must not ask") };
        let mut say = |l: &str| assert!(l.is_empty(), "must not print");
        for c in [ExtCmd::List, ExtCmd::Master(true), ExtCmd::Install { id: "x".into(), yes: true }, ExtCmd::Restart] {
            assert_eq!(run_on(c, false, "unused", &spawn, &mut ask, &mut say), (0, soon()));
        }
        ytune_core::i18n::load(&crate::ui::CATALOGS);
        ytune_core::i18n::set_thread(Some("en"));
        assert_eq!(soon(), "Extensions: coming soon (not yet available on this system)");
        ytune_core::i18n::set_thread(None);
    }

    #[test]
    fn lists_state_installed_and_catalog() {
        use ytune_core::ext::Entry;
        let reg = Registry {
            schema: 1,
            extensions: vec![Entry { id: "ublock".into(), name: "uBlock Origin Lite".into(), version: "1.0".into(), source: "catalog".into(), enabled: true, ..Default::default() }],
            pending_remove: vec![],
        };
        let cat = vec![
            CatalogExt { id: "ublock".into(), name: "uBlock Origin Lite".into(), version: "1.1".into(), ..Default::default() },
            CatalogExt { id: "sb".into(), name: "SponsorBlock".into(), version: "5".into(), description: "Skips sponsor segments\nsecond line".into(), ..Default::default() },
        ];
        let out = format_list(true, &reg, &Ok(cat), "", "en");
        assert!(out.starts_with(&tr("Extensões (alpha): ligadas")), "{out}");
        assert!(out.contains("ublock  uBlock Origin Lite  v1.0"), "{out}");
        assert!(out.contains("1.1"), "update shown: {out}");
        assert!(out.contains("sb  SponsorBlock  — Skips sponsor segments") && !out.contains("second line"), "{out}");
        let out = format_list(false, &Registry::default(), &Err("offline".into()), "restart!", "en");
        assert!(out.contains(&tr("Nenhuma extensão instalada")) && out.contains("offline") && out.ends_with("restart!"), "{out}");
        // always one status line: restart / not running / already in use / unknown
        let sig = ext::state_signature(ext::desired_env(true, &reg), &reg);
        assert_eq!(status(&Player::Running(sig.clone()), true, &reg), Status::Matches);
        assert_eq!(after_change(&Player::Running(sig), true, &reg), tr("O player já está usando esta configuração"));
        assert_eq!(status(&Player::Running("off".into()), true, &reg), Status::Restart);
        assert!(after_change(&Player::Running("off".into()), true, &reg).contains("ytune ext restart"));
        assert_eq!(after_change(&Player::NotRunning, true, &reg), tr("As mudanças valem quando o player iniciar."));
        assert_eq!(status(&Player::Unknown, true, &reg), Status::Unknown);
        assert!(after_change(&Player::Unknown, true, &reg).contains("ytune ext restart"));
        assert!(master_off_hint().contains("ytune ext on"));
    }
}
