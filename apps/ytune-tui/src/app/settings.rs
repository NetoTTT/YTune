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
}

#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    /// (value, label) options; the current one is highlighted
    Choice(Vec<(String, String)>),
    Toggle(bool),
    Button(String),
    /// colour swatches: the first is "follow the music", then the badge gradients
    Swatch(Vec<[u32; 2]>),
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
    let row = |id, section: &str, label: &str, kind, enabled, note: String| Row { id, section: tr(section), label: tr(label), kind, enabled, note };
    let mut langs = vec![("auto".to_string(), tr("Automático"))];
    langs.extend(ytune_core::i18n::LANGS.iter().map(|l| (l.to_string(), l.to_uppercase().replace('_', "-"))));
    let theme_value = if c.theme == "cover" { "cover".to_string() } else { c.preset.clone() };
    let _ = theme_value;
    vec![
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
    ]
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
                    "skip_ai" => self.cfg.skip_ai = on,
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
                "listenbrainz" => self.listenbrainz_button(),
                "account" => self.run_command(if self.logged { Command::Logout } else { Command::Login }),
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
                        let cur = current(self, rs[sel].id) as isize;
                        let i = (cur + d).clamp(0, o.len() as isize - 1) as usize;
                        self.settings_set(sel, Some(i))
                    }
                    Kind::Toggle(_) => self.settings_set(sel, Some(if d < 0 { 0 } else { 1 })),
                    Kind::Swatch(g) => {
                        let i = (current(self, rs[sel].id) as isize + d).clamp(0, g.len() as isize) as usize;
                        self.settings_set(sel, Some(i))
                    }
                    Kind::Button(_) => vec![],
                });
            }
            Action::Open => {
                return Some(match &rs[sel].kind {
                    Kind::Choice(o) => {
                        let i = (current(self, rs[sel].id) + 1) % o.len();
                        self.settings_set(sel, Some(i))
                    }
                    Kind::Swatch(_) => vec![],
                    _ => self.settings_set(sel, None),
                })
            }
            _ => return None,
        }
        Some(vec![])
    }
}
