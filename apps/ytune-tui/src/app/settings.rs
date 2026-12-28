// Configurações: the settings page in the center panel. Each row is a choice (pills), a toggle, a
// button or a note; ←/→ (or a click) change it, Enter toggles / presses, j/k move. Every change is
// applied live where the app can and saved to tui.toml.
use super::*;
use crate::input::commands::Command;
use ytune_core::i18n::tr;

#[derive(Debug, Default)]
pub struct SettingsState {
    /// cursor: index into the selectable rows
    pub sel: usize,
    pub update_note: String,
    /// diag build: where the last export was saved (or why it failed)
    pub diag_note: String,
}

/// diagnostic.json "enabled" as last read or set here: 0 not read yet, 1 off, 2 on (rows() runs on
/// every draw, so the file is read once).
static DIAG_ON: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

fn diag_on() -> bool {
    use std::sync::atomic::Ordering;
    let v = DIAG_ON.load(Ordering::Relaxed);
    if v != 0 {
        return v == 2;
    }
    let on = ytune_core::diag::flag::read().is_some_and(|f| f.enabled);
    DIAG_ON.store(if on { 2 } else { 1 }, Ordering::Relaxed);
    on
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// (value, label) options; the current one is highlighted
    Choice(Vec<(String, String)>),
    Toggle(bool),
    Button(String),
    /// colour swatches: the first is "follow the music", then the badge gradients
    Swatch(Vec<[u32; 2]>),
    /// text only, no control (Extensões where they are not available yet)
    Note,
}

#[derive(Clone, Debug)]
pub struct Row {
    pub id: &'static str,
    pub section: String,
    pub label: String,
    pub kind: Kind,
    /// greyed out (not available yet)
    pub enabled: bool,
    pub note: String,
    /// what the row is about when the id repeats (Extensões: the extension id)
    pub arg: String,
    /// dim text after the options, on the row itself
    pub inline: String,
    /// shown muted but still usable (Extensões while the master switch is off)
    pub dim: bool,
}

fn opts(v: &[(&str, &str)]) -> Vec<(String, String)> {
    v.iter().map(|(a, b)| (a.to_string(), tr(b))).collect()
}

/// The page's rows, in order (section headers come from `section`).
pub fn rows(st: &State) -> Vec<Row> {
    let mut v = all_rows(st);
    if !st.cfg.discord_presence {
        v.retain(|r| !r.id.starts_with("badge_") && r.id != "discord_bar");
    }
    if !st.cfg.ai_scan {
        v.retain(|r| r.id != "skip_ai");
    }
    v
}

fn all_rows(st: &State) -> Vec<Row> {
    let c = &st.cfg;
    let row = |id, section: &str, label: &str, kind, enabled, note: String| Row { id, section: tr(section), label: tr(label), kind, enabled, note, arg: String::new(), inline: String::new(), dim: false };
    let mut langs = vec![("auto".to_string(), tr("Automático"))];
    langs.extend(ytune_core::i18n::LANGS.iter().map(|l| (l.to_string(), l.to_uppercase().replace('_', "-"))));
    let theme_value = if c.theme == "cover" { "cover".to_string() } else { c.preset.clone() };
    let _ = theme_value;
    let mut v = vec![
        row("theme", "Aparência", "Tema", Kind::Choice(opts(&[("cover", "Da capa"), ("mono", "Mono")])), true, String::new()),
        row("background", "Aparência", "Fundo", Kind::Choice(opts(&[("theme", "Do tema"), ("terminal", "Do terminal")])), true, String::new()),
        // ascii stays available through tui.toml only
        row("icons", "Aparência", "Ícones", Kind::Choice(opts(&[("auto", "Automático"), ("lite", "YTune"), ("unicode", "Unicode")])), true, String::new()),
        row("covers", "Aparência", "Capas", Kind::Choice(opts(&[("auto", "Automático"), ("halfblocks", "Meio-bloco"), ("off", "Desligadas")])), true, String::new()),
        row("prefer_video", "Reprodução", "Tocar como", Kind::Choice(opts(&[("music", "Música"), ("video", "Vídeo")])), true, String::new()),
        row("auto_skip_ads", "Reprodução", "Pular anúncios", Kind::Toggle(c.auto_skip_ads), true, tr("aperta o Pular do YouTube quando ele aparece")),
        row("ad_notice", "Reprodução", "Aviso de anúncio", Kind::Toggle(c.ad_notice), true, String::new()),
        row("lyrics_fallback", "Reprodução", "Buscar letras em outras fontes", Kind::Toggle(c.lyrics_fallback), true, tr("usa o LRCLIB quando o YouTube Music não tem a letra")),
        // the background service frees the hidden player after this long with nothing playing
        row("idle_minutes", "Reprodução", "Suspender o player", Kind::Choice(idle_opts(c.idle_minutes)), true, tr("parado por esse tempo, libera a memória; volta ao dar play")),
        row("discord_presence", "Integrações", "Discord", Kind::Toggle(c.discord_presence), true, tr("mostra a música no seu perfil")),
        // the Discord liked badge (only with Discord on), as the desktop app
        row("discord_bar", "Integrações", "Barra de tempo no Discord", Kind::Choice(opts(&[("full", "Completa"), ("elapsed", "Tempo decorrido"), ("none", "Nenhuma")])), true, String::new()),
        row("badge_style", "Integrações", "Estilo do curtido", Kind::Choice(opts(&[("0", "♥ Coração"), ("1", "★ Estrela")])), true, String::new()),
        row("badge_color", "Integrações", "Cor do curtido", Kind::Swatch(ytune_core::discord::BADGE_GRADIENTS.to_vec()), true, String::new()),
        row("media_controls", "Integrações", "Controles de mídia do sistema", Kind::Toggle(c.media_controls), true, tr("teclas de mídia e o painel de mídia do sistema")),
        row("local_share", "Integrações", "Enviar músicas locais para as integrações", Kind::Toggle(c.local_share), true, tr("Discord, ListenBrainz e o histórico do bot recebem só título, artista e álbum das tags")),
        row("local_art", "Integrações", "Buscar capas de músicas locais na internet", Kind::Toggle(c.local_art), true, tr("no MusicBrainz e no Cover Art Archive; envia só artista, álbum e título")),
        row("room_likes", "Integrações", "Mostrar minhas curtidas na sala", Kind::Toggle(c.room_likes), true, tr("no Ouvir junto, a sala vê quais músicas das listas dela você curtiu")),
        row("scrobble", "Integrações", "Scrobbling", Kind::Toggle(c.scrobble), true, scrobble_note(st)),
        row(
            "listenbrainz",
            "Integrações",
            "ListenBrainz",
            Kind::Button(if st.scrobble.lb.is_some() { tr("Desconectar") } else { tr("Colar token") }),
            true,
            match &st.scrobble.lb {
                Some(u) => ytune_core::i18n::trf("conectado como {}", &[u]),
                None => tr("Crie uma conta grátis em listenbrainz.org e copie o token em listenbrainz.org/settings"),
            },
        ),
        row("autostart", "Integrações", "Iniciar com o sistema", Kind::Toggle(false), false, tr("em breve")),
        row("language", "Idioma", "Idioma", Kind::Choice(langs), true, String::new()),
        row("update", "Atualizações", &format!("{} {}", tr("Versão"), if cfg!(test) { "0.0.0" } else { env!("CARGO_PKG_VERSION") }), Kind::Button(match &st.update_ready {
            Some(v) => ytune_core::i18n::trf("Instalar {}", &[v]),
            None => tr("Verificar"),
        }), true, st.settings.update_note.clone()),
        row("news", "Atualizações", "Novidades", Kind::Button(tr("Ver novidades")), true, tr("O que mudou e o que chegou em cada versão")),
        row(
            "account",
            "Conta",
            if st.logged { "Conectado" } else { "Não conectado" },
            Kind::Button(if st.logged { tr("Sair") } else { tr("Entrar") }),
            // with the background service, sign-in goes to the service (it starts its own player)
            st.remote || st.player == PlayerState::Ready,
            if st.remote || st.player == PlayerState::Ready { String::new() } else { tr("precisa do player") },
        ),
        row("ai_scan", "Opções avançadas", "Detectar músicas feitas com IA (alpha)", Kind::Toggle(c.ai_scan), true, tr("Marca músicas com o selo IA e permite pulá-las. Consulta o YouTube a cada música (≈350 KB) e pode errar.")),
        row("skip_ai", "Opções avançadas", "Pular músicas feitas com IA", Kind::Toggle(c.skip_ai), true, tr("quando a fila ou o rádio chega numa música marcada como feita com IA")),
    ];
    // diagnostic build only: the switch (with the DIAG badge) and the export
    if ytune_core::diag::is_diag_build() {
        let on = diag_on();
        let mut r = row("diag", "Opções avançadas", "Log de diagnóstico", Kind::Toggle(on), true, if on { tr("Ligado. Grava detalhes técnicos para o desenvolvedor, sem senhas nem cookies.") } else { tr("Desligado. Vale a partir da próxima abertura do YTune.") });
        if on {
            r.inline = "DIAG".into();
        }
        v.push(r);
        let note = if st.settings.diag_note.is_empty() { tr("Cria um arquivo .zip na pasta Downloads para enviar ao desenvolvedor") } else { st.settings.diag_note.clone() };
        v.push(row("diag_export", "Opções avançadas", "Exportar log de diagnóstico", Kind::Button(tr("Exportar")), true, note));
    }
    v.extend(ext_rows(st));
    v
}

/// Extensões (alpha): the master switch, the restart line when the running player differs, the
/// installed ones (on / off / update / remove), the catalog's new ones (install) and the catalog
/// state. Where extensions do not work yet: only a muted note.
fn ext_rows(st: &State) -> Vec<Row> {
    let x = &st.ext;
    let row = |id, label: String, kind, enabled, note: String, arg: String, inline: String| Row { id, section: tr("Extensões"), label, kind, enabled, note, arg, inline, dim: false };
    if !x.supported {
        return vec![row("ext_soon", tr("Extensões"), Kind::Note, false, String::new(), String::new(), tr("Em breve (ainda não disponível neste sistema)"))];
    }
    let alpha = tr("Alpha: as extensões também rodam na janela de login do Google. Ligar, desligar, instalar ou remover vale quando o player reinicia.");
    let mut v = vec![row("ext_master", format!("{} · Alpha", tr("Ativar extensões")), Kind::Toggle(x.master), true, alpha, String::new(), String::new())];
    if !x.platform_note.is_empty() {
        v.push(row("ext_platform", tr("Plataforma"), Kind::Note, true, String::new(), String::new(), x.platform_note.clone()));
    }
    // one status line once the store was read: restart needed / not running / in use / unknown
    if x.loaded {
        use super::extensions::Status;
        match x.status() {
            Status::Restart => v.push(row("ext_restart", tr("Reinício necessário"), Kind::Button(tr("Reiniciar agora")), true, tr("Reinicie o player para aplicar as mudanças"), String::new(), String::new())),
            // an older service (no `ext_state`) or no answer: a restart applies it anyway
            Status::Unknown => v.push(row("ext_restart", tr("Estado do player"), Kind::Button(tr("Reiniciar agora")), true, String::new(), String::new(), tr("Não foi possível verificar o player (serviço antigo?)"))),
            s => v.push(row("ext_status", tr("Estado do player"), Kind::Note, true, String::new(), String::new(), crate::service::ext_cli::status_text(s))),
        }
    }
    let off = !x.master;
    for e in &x.reg.extensions {
        let mut o = opts(&[("on", "Ligado"), ("off", "Desligado")]);
        let update = x.update_for(&e.id).map(|u| u.version.clone());
        if update.is_some() {
            o.push(("update".into(), tr("Atualizar")));
        }
        o.push(("remove".into(), tr("Remover")));
        let mut inline = format!("v{}", e.version);
        if let Some(u) = &update {
            inline.push_str(&format!(" → v{u}"));
        }
        if e.source == "manual" {
            inline.push_str(&format!(" · {}", tr("Extensão não validada pelo YTune")));
        }
        let note = if x.busy.as_deref() == Some(e.id.as_str()) { tr("Instalando…") } else { inline.clone() };
        if off {
            inline = format!("{} · {inline}", tr("extensões desligadas"));
        }
        let mut r = row("ext_item", e.name.clone(), Kind::Choice(o), true, note, e.id.clone(), inline);
        r.dim = off;
        v.push(r);
    }
    let lang = ytune_core::i18n::lang();
    for c in x.catalog_new() {
        let busy = x.busy.as_deref() == Some(c.id.as_str());
        let desc = c.description_for(lang).lines().next().unwrap_or("").to_string();
        let mut perms = vec![];
        if !c.permissions.is_empty() {
            perms.push(ytune_core::i18n::trf("Permissões: {}", &[&c.permissions.join(", ")]));
        }
        if !c.host_permissions.is_empty() {
            perms.push(ytune_core::i18n::trf("Sites: {}", &[&c.host_permissions.join(", ")]));
        }
        let note = if perms.is_empty() { desc.clone() } else { perms.join(" · ") };
        v.push(row("ext_cat", c.name.clone(), Kind::Button(if busy { tr("Instalando…") } else { tr("Instalar") }), !busy, note, c.id.clone(), desc));
    }
    v.push(row("ext_catalog", tr("Catálogo"), Kind::Button(tr("Atualizar lista")), !x.fetching, String::new(), String::new(), x.catalog_text()));
    v
}

/// Minutes before the idle player sleeps (0 = never); a value set by hand in tui.toml stays listed.
pub const IDLE_CHOICES: [u32; 5] = [0, 5, 10, 30, 60];

fn idle_label(m: u32) -> String {
    match m {
        0 => tr("Nunca"),
        m if m % 60 == 0 => format!("{} h", m / 60),
        m => format!("{m} min"),
    }
}

fn idle_opts(cur: u32) -> Vec<(String, String)> {
    let mut v: Vec<u32> = IDLE_CHOICES.to_vec();
    if !v.contains(&cur) {
        v.push(cur);
        v.sort();
    }
    v.into_iter().map(|m| (m.to_string(), idle_label(m))).collect()
}

fn scrobble_note(st: &State) -> String {
    match st.scrobble.pending {
        0 => tr("envia o que você ouve ao ListenBrainz"),
        n => ytune_core::i18n::trf("{} envios esperando para tentar de novo", &[&n.to_string()]),
    }
}

/// Index of the current option of a row (rows whose id repeats look at their `arg`).
pub fn current_row(st: &State, r: &Row) -> usize {
    match r.id {
        "ext_item" => st.ext.reg.get(&r.arg).map(|e| usize::from(!e.enabled)).unwrap_or(0),
        id => current(st, id),
    }
}

/// Index of the current option of a choice row.
pub fn current(st: &State, id: &str) -> usize {
    let c = &st.cfg;
    let v = match id {
        // two themes: the cover's (its fallback is the dark default) and Mono
        "theme" => if c.theme == "fixed" && c.preset == "mono" { "mono" } else { "cover" }.to_string(),
        "background" => c.background.clone(),
        "icons" => c.icons.clone(),
        "covers" => c.covers.clone(),
        "badge_style" => c.discord_badge[0].to_string(),
        "discord_bar" => c.discord_bar.clone(),
        "badge_color" => return c.discord_badge[1].min(ytune_core::discord::BADGE_GRADIENTS.len()),
        "language" => c.language.clone(),
        "prefer_video" => (if c.prefer_video { "video" } else { "music" }).to_string(),
        "idle_minutes" => c.idle_minutes.to_string(),
        _ => return 0,
    };
    match rows(st).into_iter().find(|r| r.id == id).map(|r| r.kind) {
        Some(Kind::Choice(o)) => o.iter().position(|(k, _)| *k == v).unwrap_or(0),
        _ => 0,
    }
}

impl State {
    /// Sets a choice row to option `i` (or toggles / presses the row), applies and saves.
    pub fn settings_set(&mut self, row: usize, i: Option<usize>) -> Vec<Effect> {
        let Some(r) = rows(self).into_iter().nth(row) else { return vec![] };
        if !r.enabled {
            return vec![];
        }
        self.settings.sel = row;
        match r.kind {
            Kind::Note => vec![],
            Kind::Choice(o) if r.id == "ext_item" => {
                let Some((v, _)) = o.get(i.unwrap_or(0).min(o.len() - 1)).cloned() else { return vec![] };
                self.ext_item(&r.arg, &v)
            }
            Kind::Choice(o) => {
                let Some((v, _)) = o.get(i.unwrap_or(0).min(o.len() - 1)).cloned() else { return vec![] };
                match r.id {
                    "theme" => return self.run_command(Command::Theme(v)),
                    "background" => {
                        self.cfg.background = v;
                        self.apply_theme();
                    }
                    "icons" => self.cfg.icons = v,
                    "covers" => self.cfg.covers = v,
                    "discord_bar" => {
                        self.cfg.discord_bar = v.clone();
                        return vec![self.save_cfg(), Effect::DiscordConfig(self.cfg.discord_presence, v)];
                    }
                    "badge_style" => {
                        self.cfg.discord_badge[0] = v.parse().unwrap_or(0);
                        let mut fx = vec![self.save_cfg()];
                        fx.extend(self.presence_fx(None));
                        return fx;
                    }
                    "language" => return self.run_command(Command::Lang(v)),
                    "idle_minutes" => self.cfg.idle_minutes = v.parse().unwrap_or(self.cfg.idle_minutes),
                    "prefer_video" => {
                        self.cfg.prefer_video = v == "video";
                        self.queue.prefer_video = self.cfg.prefer_video;
                    }
                    _ => {}
                }
                vec![self.save_cfg()]
            }
            Kind::Toggle(on) => {
                let on = i.map(|i| i == 0).unwrap_or(!on);
                match r.id {
                    // skipping and the ad notice exclude each other
                    "auto_skip_ads" => {
                        self.cfg.auto_skip_ads = on;
                        if on {
                            self.cfg.ad_notice = false;
                        }
                    }
                    "ad_notice" => {
                        self.cfg.ad_notice = on;
                        if on {
                            self.cfg.auto_skip_ads = false;
                        }
                    }
                    "room_likes" => self.cfg.room_likes = on,
                    "diag" => {
                        if ytune_core::diag::flag::set_enabled(on).is_ok() {
                            DIAG_ON.store(if on { 2 } else { 1 }, std::sync::atomic::Ordering::Relaxed);
                            self.settings.diag_note = tr("Vale a partir da próxima abertura do YTune.");
                        } else {
                            self.toast(tr("Não deu para salvar a configuração"));
                        }
                        ytune_core::log::log("diag-switch", serde_json::json!({ "on": on }));
                        return vec![];
                    }
                    "skip_ai" => self.cfg.skip_ai = on,
                    "local_share" => self.cfg.local_share = on,
                    "local_art" => {
                        self.cfg.local_art = on;
                        ytune_service::local::set_online_art(on);
                    }
                    "ai_scan" => {
                        self.cfg.ai_scan = on;
                        crate::model::set_ai_scan(on);
                        if !on {
                            crate::model::set_ai_ids(&serde_json::json!([]));
                            self.now.ai = false;
                        }
                    }
                    "lyrics_fallback" => {
                        self.cfg.lyrics_fallback = on;
                        // fetch again with the new choice next time the tab opens
                        self.lyrics.vid.clear();
                    }
                    "media_controls" => {
                        self.cfg.media_controls = on;
                        return vec![self.save_cfg(), Effect::MediaConfig(on)];
                    }
                    "discord_presence" => {
                        self.cfg.discord_presence = on;
                        let mut fx = vec![self.save_cfg(), Effect::DiscordConfig(on, self.cfg.discord_bar.clone())];
                        self.now.presence = None;
                        if on {
                            fx.extend(self.presence_fx(None));
                        }
                        return fx;
                    }
                    "ext_master" => {
                        self.ext.master = on;
                        return vec![Effect::Ext(super::extensions::ExtOp::Master(on))];
                    }
                    "scrobble" => {
                        let mut fx = vec![self.save_cfg()];
                        fx.extend(self.scrobble_enable(on));
                        return fx;
                    }
                    _ => return vec![],
                }
                vec![self.save_cfg()]
            }
            Kind::Swatch(g) => {
                self.cfg.discord_badge[1] = i.unwrap_or(0).min(g.len());
                let mut fx = vec![self.save_cfg()];
                fx.extend(self.presence_fx(None));
                fx
            }
            Kind::Button(_) => match r.id {
                "update" if self.update_ready.is_some() => self.run_command(Command::Update),
                "update" => {
                    self.settings.update_note = tr("Verificando…");
                    vec![Effect::CheckUpdate]
                }
                "news" => self.open_news(),
                // written on a background thread; Msg::DiagExported puts the result in the note
                "diag_export" => {
                    self.settings.diag_note.clear();
                    vec![Effect::DiagExport]
                }
                "listenbrainz" => self.listenbrainz_button(),
                "account" => self.run_command(if self.logged { Command::Logout } else { Command::Login }),
                "ext_restart" => self.ext_restart(),
                "ext_catalog" => {
                    self.ext.note.clear();
                    self.ext.fetching = true;
                    vec![Effect::Ext(super::extensions::ExtOp::FetchCatalog)]
                }
                "ext_cat" => {
                    if let Some(c) = self.ext.catalog.as_ref().and_then(|c| c.iter().find(|x| x.id == r.arg)).cloned() {
                        self.overlay = Overlay::ExtConfirm(super::extensions::ExtAsk::Install(c));
                    }
                    vec![]
                }
                _ => vec![],
            },
        }
    }

    /// Keys on the settings page; None leaves the key to the usual handling (Tab, screens, …).
    pub fn settings_key(&mut self, a: &Action) -> Option<Vec<Effect>> {
        let rs = rows(self);
        let n = rs.len();
        let sel = self.settings.sel.min(n - 1);
        let step = |d: isize| ((sel as isize + d).clamp(0, n as isize - 1)) as usize;
        match a {
            Action::Up | Action::HalfUp | Action::PageUp => self.settings.sel = step(-1),
            Action::Down | Action::HalfDown | Action::PageDown => self.settings.sel = step(1),
            Action::Top => self.settings.sel = 0,
            Action::Bottom => self.settings.sel = n - 1,
            Action::Left | Action::Right => {
                let d: isize = if *a == Action::Left { -1 } else { 1 };
                return Some(match &rs[sel].kind {
                    Kind::Choice(o) => {
                        let cur = current_row(self, &rs[sel]) as isize;
                        // (an extension's row: past Desligado come Atualizar and Remover, which asks first)
                        let i = (cur + d).clamp(0, o.len() as isize - 1) as usize;
                        self.settings_set(sel, Some(i))
                    }
                    Kind::Toggle(_) => self.settings_set(sel, Some(if d < 0 { 0 } else { 1 })),
                    Kind::Swatch(g) => {
                        let i = (current_row(self, &rs[sel]) as isize + d).clamp(0, g.len() as isize) as usize;
                        self.settings_set(sel, Some(i))
                    }
                    Kind::Button(_) | Kind::Note => vec![],
                });
            }
            Action::Open => {
                return Some(match &rs[sel].kind {
                    // Enter on an extension switches it on / off
                    Kind::Choice(_) if rs[sel].id == "ext_item" => self.settings_set(sel, Some(1 - current_row(self, &rs[sel]).min(1))),
                    Kind::Choice(o) => {
                        let i = (current_row(self, &rs[sel]) + 1) % o.len();
                        self.settings_set(sel, Some(i))
                    }
                    Kind::Swatch(_) | Kind::Note => vec![],
                    _ => self.settings_set(sel, None),
                })
            }
            _ => return None,
        }
        Some(vec![])
    }

    /// An installed extension's row: on / off, update, remove (asks first).
    fn ext_item(&mut self, id: &str, v: &str) -> Vec<Effect> {
        use super::extensions::{ExtAsk, ExtOp};
        let Some(e) = self.ext.reg.get(id).cloned() else { return vec![] };
        match v {
            "on" | "off" => {
                let on = v == "on";
                if on == e.enabled {
                    return vec![];
                }
                if let Some(x) = self.ext.reg.get_mut(id) {
                    x.enabled = on;
                }
                vec![Effect::Ext(ExtOp::Toggle(e.id, on))]
            }
            "update" => match self.ext.update_for(id).cloned() {
                Some(c) => {
                    self.ext.busy = Some(c.id.clone());
                    self.ext.note = ytune_core::i18n::tr("Instalando…");
                    vec![Effect::Ext(ExtOp::Install(c))]
                }
                None => vec![],
            },
            "remove" => {
                self.overlay = Overlay::ExtConfirm(ExtAsk::Remove(e.id, e.name));
                vec![]
            }
            _ => vec![],
        }
    }
}
