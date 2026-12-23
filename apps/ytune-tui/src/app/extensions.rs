// Configurações > Extensões (alpha, Windows and Linux): the master switch (settings.json
// "extensions_enabled", shared with the desktop app), the installed list (on/off, remove, update),
// the YTune catalog (install, after a confirmation with the permissions) and, when the running
// player differs from the saved state, a restart. The player applies all of it when it starts
// (ytune_service::player::ext). Elsewhere the section only says "coming soon".
// No I/O here: the runner does it (effects.rs) and answers with Msg::Ext.
use super::*;
pub use crate::service::ext_cli::{Player, Status};
use ytune_core::ext::{self, CatalogExt, Registry};
use ytune_core::i18n::{tr, trf};

#[derive(Debug)]
pub struct ExtState {
    /// extensions work on this OS (an injectable flag: tests render both)
    pub supported: bool,
    /// the platform note under the master switch (Linux: declarative tier); injectable like `supported`
    pub platform_note: String,
    pub master: bool,
    pub reg: Registry,
    /// the catalog entries for this OS and version (None: not loaded)
    pub catalog: Option<Vec<CatalogExt>>,
    pub fetching: bool,
    /// catalog error, or the last result of an action
    pub note: String,
    /// what the running player runs with (unknown until the store was read)
    pub player: Player,
    /// catalog id being installed / updated
    pub busy: Option<String>,
    /// the registry was read once (the page asks again each time it opens)
    pub loaded: bool,
}

impl Default for ExtState {
    fn default() -> Self {
        // the tests render the Windows section unless they say otherwise
        ExtState { supported: crate::service::ext_cli::supported() || cfg!(test), platform_note: if cfg!(test) { String::new() } else { crate::service::ext_cli::platform_note() }, master: false, reg: Registry::default(), catalog: None, fetching: false, note: String::new(), player: Player::Unknown, busy: None, loaded: false }
    }
}

impl ExtState {
    pub fn restart_needed(&self) -> bool {
        self.supported && self.status() == Status::Restart
    }

    /// Restart needed / not running / already in use / unknown.
    pub fn status(&self) -> Status {
        crate::service::ext_cli::status(&self.player, self.master, &self.reg)
    }

    /// The catalog's newer version of an installed extension.
    pub fn update_for(&self, id: &str) -> Option<&CatalogExt> {
        let e = self.reg.get(id).filter(|e| e.source != "manual")?;
        self.catalog.as_ref()?.iter().find(|x| x.id == id && ext::version_cmp(&x.version, &e.version) == std::cmp::Ordering::Greater)
    }

    pub fn catalog_new(&self) -> Vec<&CatalogExt> {
        self.catalog.as_ref().map(|c| c.iter().filter(|x| self.reg.get(&x.id).is_none()).collect()).unwrap_or_default()
    }

    /// Line under the catalog row: the last action, the error, or the catalog state.
    pub fn catalog_text(&self) -> String {
        if !self.note.is_empty() {
            return self.note.clone();
        }
        if self.fetching {
            return tr("Carregando o catálogo…");
        }
        match &self.catalog {
            None => tr("Catálogo não carregado"),
            Some(_) if self.catalog_new().is_empty() => tr("Nada novo no catálogo"),
            Some(_) => String::new(),
        }
    }
}

/// I/O for the section (effects.rs).
#[derive(Clone, Debug, PartialEq)]
pub enum ExtOp {
    /// read the master switch, the registry and the player's state
    Load,
    FetchCatalog,
    Master(bool),
    Toggle(String, bool),
    Remove(String),
    /// install or update from the catalog (and turn the master switch on)
    Install(CatalogExt),
    /// restart the background service's player (it saves and resumes what was playing)
    Restart,
}

#[derive(Debug)]
pub enum ExtMsg {
    State { master: bool, reg: Registry, player: Player },
    Catalog(Result<Vec<CatalogExt>, String>),
    /// an action finished: the line to show
    Done(String),
}

/// What a confirmation is about.
#[derive(Debug)]
pub enum ExtAsk {
    Install(CatalogExt),
    Remove(String, String),
    Restart,
}

impl ExtAsk {
    /// The confirmation's lines (the last one is the question).
    pub fn lines(&self) -> Vec<String> {
        match self {
            ExtAsk::Install(x) => {
                let mut v = vec![format!("{} v{}", x.name, x.version)];
                let mut meta = vec![];
                if !x.author.is_empty() {
                    meta.push(trf("por {}", &[&x.author]));
                }
                if !x.license.is_empty() {
                    meta.push(x.license.clone());
                }
                if !meta.is_empty() {
                    v.push(meta.join(" · "));
                }
                let none = tr("nenhuma");
                v.push(trf("Permissões: {}", &[&if x.permissions.is_empty() { none.clone() } else { x.permissions.join(", ") }]));
                v.push(trf("Sites: {}", &[&if x.host_permissions.is_empty() { none } else { x.host_permissions.join(", ") }]));
                v.push(String::new());
                v.push(tr("Instalar? (y/n)"));
                v
            }
            ExtAsk::Remove(_, name) => vec![trf("Remover {}? (y/n)", &[name])],
            ExtAsk::Restart => vec![tr("Reiniciar o player agora? A música para por alguns segundos. (y/n)")],
        }
    }
}

impl State {
    /// The settings page opened: read the store again (and the catalog once).
    pub fn ext_open(&mut self) -> Vec<Effect> {
        if !self.ext.supported {
            return vec![];
        }
        let mut fx = vec![Effect::Ext(ExtOp::Load)];
        if self.ext.catalog.is_none() && !self.ext.fetching {
            self.ext.fetching = true;
            fx.push(Effect::Ext(ExtOp::FetchCatalog));
        }
        fx
    }

    pub fn on_ext(&mut self, m: ExtMsg) -> Vec<Effect> {
        match m {
            ExtMsg::State { master, reg, player } => {
                self.ext.master = master;
                self.ext.reg = reg;
                self.ext.player = player;
                self.ext.loaded = true;
            }
            ExtMsg::Catalog(r) => {
                self.ext.fetching = false;
                match r {
                    Ok(c) => {
                        self.ext.catalog = Some(c);
                        self.ext.note.clear();
                    }
                    Err(e) => self.ext.note = trf("Não foi possível carregar o catálogo: {}", &[&e]),
                }
            }
            ExtMsg::Done(line) => {
                self.ext.busy = None;
                self.ext.note = line;
            }
        }
        vec![]
    }

    /// Answer to the confirmation.
    pub fn ext_confirmed(&mut self, ask: ExtAsk) -> Vec<Effect> {
        match ask {
            ExtAsk::Install(x) => {
                self.ext.busy = Some(x.id.clone());
                self.ext.note = tr("Instalando…");
                vec![Effect::Ext(ExtOp::Install(x))]
            }
            ExtAsk::Remove(id, _) => vec![Effect::Ext(ExtOp::Remove(id))],
            ExtAsk::Restart => {
                self.ext.note = tr("Reiniciando…");
                vec![Effect::Ext(ExtOp::Restart)]
            }
        }
    }

    /// The restart button: the service restarts its player; a standalone TUI plays in this
    /// process, so it has to be opened again.
    pub fn ext_restart(&mut self) -> Vec<Effect> {
        if self.remote {
            self.overlay = Overlay::ExtConfirm(ExtAsk::Restart);
        } else {
            self.toast(tr("Feche e abra o YTune TUI de novo para aplicar as extensões"));
        }
        vec![]
    }
}
