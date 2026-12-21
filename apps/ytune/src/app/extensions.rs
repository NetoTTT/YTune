// Settings > Extensões (alpha; Windows: WebView2 extensions, Linux: declarative tier): master switch ("extensions_enabled"), installed list,
// the YTune catalog, manual install. The players apply it when they start (see
// ytune_service::player::ext), so any change here asks for a restart, which this offers.
use super::*;
use crate::{ExtCat, ExtRow};
use ytune_core::ext::{self, Catalog, Registry};

thread_local! {
    static CATALOG: RefCell<Option<Catalog>> = const { RefCell::new(None) };
    static FETCHING: Cell<bool> = const { Cell::new(false) };
    /// Catalog ids being installed, and the last error per id.
    static BUSY: RefCell<HashSet<String>> = RefCell::new(HashSet::new());
    static ERRS: RefCell<HashMap<String, String>> = RefCell::new(HashMap::new());
    /// What the players were started with (master switch + installed/enabled set): anything else
    /// needs a restart.
    static AT_START: RefCell<Option<String>> = const { RefCell::new(None) };
    /// What the running player reported (ytune_core::ext::state_signature): Some(None) = asked, the
    /// player has not started; None = not known (an older service): the session check above is used.
    static EFFECTIVE: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
    static QUERYING: Cell<bool> = const { Cell::new(false) };
    /// A manual install picked in the file dialog, waiting for the confirmation.
    static PICK: RefCell<Option<std::path::PathBuf>> = const { RefCell::new(None) };
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder().timeout_global(Some(Duration::from_secs(120))).build().into()
}

/// The state the players apply at start, as a comparable string.
fn signature(master: bool) -> String {
    let reg = Registry::load();
    let mut v: Vec<String> = reg.extensions.iter().map(|e| format!("{}@{}:{}", e.id, e.version, e.enabled)).collect();
    v.sort();
    format!("{}|{}", master && reg.any_enabled(), if master { v.join(",") } else { String::new() })
}

fn supported() -> bool {
    cfg!(windows) || cfg!(target_os = "linux")
}

/// Linux has no extension runtime: only packages the declarative tier can read are applied.
fn platform_note() -> String {
    if cfg!(target_os = "linux") {
        tr("Linux: bloqueio declarativo (alpha) — regras de rede, scriptlets e CSS do pacote")
    } else {
        String::new()
    }
}

/// Error shown on an installed row the declarative tier cannot use (Linux).
fn row_unusable(path: &str) -> bool {
    #[cfg(target_os = "linux")]
    {
        !ytune_service::player::ext::usable(std::path::Path::new(path))
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = path;
        false
    }
}

impl App {
    pub(super) fn wire_extensions(self: &Rc<Self>) {
        let ui = &self.ui;
        macro_rules! cb {
            ($on:ident, |$a:ident $(, $x:ident : $t:ty)*| $body:expr) => {{
                let w = Rc::downgrade(self);
                ui.$on(move |$($x: $t),*| { if let Some($a) = w.upgrade() { $body } });
            }};
        }
        cb!(on_ext_set_on, |a, v: bool| a.ext_set_on(v));
        cb!(on_ext_toggle, |a, id: SharedString, v: bool| a.ext_toggle(&id, v));
        cb!(on_ext_remove, |a, id: SharedString| a.ext_remove(&id));
        cb!(on_ext_install, |a, id: SharedString| a.ext_install(&id));
        cb!(on_ext_add_manual, |a, f: bool| a.ext_add_manual(f));
        cb!(on_ext_reload_catalog, |a| a.ext_fetch_catalog());
        cb!(on_ext_restart_now, |a| a.ext_restart_now());
        cb!(on_ext_manual_confirm, |a, v: bool| a.ext_manual_confirm(v));
        let on = self.settings.borrow()["extensions_enabled"].as_bool().unwrap_or(false);
        AT_START.with(|s| *s.borrow_mut() = Some(signature(on)));
        ui.set_ext_supported(supported());
        ui.set_ext_note(platform_note().into());
        ui.set_ext_on(on);
        self.ext_refresh();
        if supported() && on {
            self.ext_fetch_catalog();
        }
    }

    fn ext_on(&self) -> bool {
        self.settings.borrow()["extensions_enabled"].as_bool().unwrap_or(false)
    }

    /// Rebuilds the installed list, the catalog rows and the restart note.
    fn ext_refresh(&self) {
        let reg = Registry::load();
        let rows: Vec<ExtRow> = reg
            .extensions
            .iter()
            .map(|e| {
                let update = e.source != "manual"
                    && CATALOG.with(|c| {
                        c.borrow().as_ref().and_then(|c| c.extensions.iter().find(|x| x.id == e.id).map(|x| ext::version_cmp(&x.version, &e.version) == std::cmp::Ordering::Greater)).unwrap_or(false)
                    });
                ExtRow {
                    id: e.id.clone().into(),
                    name: e.name.clone().into(),
                    version: e.version.clone().into(),
                    manual: e.source == "manual",
                    enabled: e.enabled,
                    update,
                    busy: BUSY.with(|b| b.borrow().contains(&e.id)),
                    err: ERRS
                        .with(|x| x.borrow().get(&e.id).cloned())
                        .or_else(|| row_unusable(&e.path).then(|| tr("Linux: pacote não suportado (só bloqueio declarativo)")))
                        .unwrap_or_default()
                        .into(),
                }
            })
            .collect();
        self.ui.set_ext_rows(ModelRc::from(Rc::new(VecModel::from(rows))));
        let lang = crate::i18n::current();
        let cat: Vec<ExtCat> = CATALOG.with(|c| {
            let c = c.borrow();
            let Some(c) = c.as_ref() else { return vec![] };
            // installed ones are listed above (an update shows there)
            c.visible(ext::os_name(), crate::updater::VERSION)
                .into_iter()
                .filter(|x| reg.get(&x.id).is_none())
                .map(|x| {
                    let busy = BUSY.with(|b| b.borrow().contains(&x.id));
                    let state = if busy { 3 } else { 0 };
                    let mut meta = vec![format!("v{}", x.version)];
                    if !x.author.is_empty() {
                        meta.push(trf("por {}", &[&x.author]));
                    }
                    if !x.license.is_empty() {
                        meta.push(x.license.clone());
                    }
                    let mut perms = vec![];
                    if !x.permissions.is_empty() {
                        perms.push(trf("Permissões: {}", &[&x.permissions.join(", ")]));
                    }
                    if !x.host_permissions.is_empty() {
                        perms.push(trf("Sites: {}", &[&x.host_permissions.join(", ")]));
                    }
                    ExtCat {
                        id: x.id.clone().into(),
                        name: x.name.clone().into(),
                        desc: x.description_for(lang).into(),
                        meta: meta.join(" · ").into(),
                        perms: perms.join(" · ").into(),
                        state,
                        err: ERRS.with(|e| e.borrow().get(&x.id).cloned().unwrap_or_default()).into(),
                    }
                })
                .collect()
        });
        let empty = cat.is_empty();
        self.ui.set_ext_catalog(ModelRc::from(Rc::new(VecModel::from(cat))));
        if FETCHING.with(|f| f.get()) {
            self.ui.set_ext_catalog_text(tr("Carregando o catálogo…").into());
        } else if CATALOG.with(|c| c.borrow().is_some()) && empty {
            self.ui.set_ext_catalog_text(tr("Nada novo no catálogo").into());
        } else if CATALOG.with(|c| c.borrow().is_none()) && self.ui.get_ext_catalog_text().is_empty() {
            self.ui.set_ext_catalog_text(tr("Catálogo não carregado").into());
        } else if !empty {
            self.ui.set_ext_catalog_text("".into());
        }
        self.ext_update_restart();
        self.ext_query_effective();
    }

    /// The restart banner: the running player's state (when known) against the saved one; else
    /// whether this session changed anything.
    fn ext_update_restart(&self) {
        let reg = Registry::load();
        let changed = AT_START.with(|s| s.borrow().as_ref().map(|s0| *s0 != signature(self.ext_on())).unwrap_or(false));
        let eff = EFFECTIVE.with(|e| e.borrow().clone());
        // Some(Some(_)): a player is running with known options; Some(None): the service has no
        // player now (not started yet / hibernated); None: unknown (no service / old service).
        let running = matches!(eff, Some(Some(_)));
        let need = match &eff {
            Some(e) => ext::needs_restart(e.as_deref(), self.ext_on(), &reg),
            None => changed,
        };
        // changed while no player runs: nothing to restart, but say when it applies
        let pending = !need && changed && !running;
        self.ui.set_ext_restart(supported() && need);
        self.ui.set_ext_pending(supported() && pending);
    }

    /// Asks the player for its effective state: the service over ipc (`ext_state`), or this
    /// process's own player.
    fn ext_query_effective(&self) {
        if !supported() {
            return;
        }
        if !service::client() {
            #[cfg(any(windows, target_os = "linux"))]
            EFFECTIVE.with(|e| *e.borrow_mut() = Some(ytune_service::player::ext::effective()));
            return self.ext_update_restart();
        }
        if QUERYING.with(|q| q.replace(true)) {
            return;
        }
        std::thread::spawn(|| {
            let r = ytune_service::ipc::Client::connect(&ytune_service::ipc::endpoint()).and_then(|mut c| c.call("ext_state", json!({})));
            let _ = slint::invoke_from_event_loop(move || {
                QUERYING.with(|q| q.set(false));
                let eff = match r {
                    Ok(v) => Some(v["effective"].as_str().map(String::from)),
                    Err(_) => None,
                };
                EFFECTIVE.with(|e| *e.borrow_mut() = eff);
                with_app(|a| a.ext_update_restart());
            });
        });
    }

    fn ext_set_on(self: &Rc<Self>, on: bool) {
        self.ui.set_ext_on(on);
        self.set_setting("extensions_enabled", json!(on));
        log("ext", json!({ "step": "master", "enabled": on }));
        if on && CATALOG.with(|c| c.borrow().is_none()) {
            self.ext_fetch_catalog();
        }
        self.ext_refresh();
    }

    fn ext_toggle(&self, id: &str, on: bool) {
        if let Err(e) = ext::set_enabled(&ext::root(), id, on) {
            self.ui.set_ext_msg(trf("Falhou: {}", &[&e]).into());
        }
        self.ext_refresh();
    }

    fn ext_remove(&self, id: &str) {
        match ext::uninstall(&ext::root(), id) {
            Ok(()) => self.ui.set_ext_msg("".into()),
            Err(e) => self.ui.set_ext_msg(trf("Falhou: {}", &[&e]).into()),
        }
        self.ext_refresh();
    }

    fn ext_fetch_catalog(self: &Rc<Self>) {
        if FETCHING.with(|f| f.replace(true)) {
            return;
        }
        self.ext_refresh();
        std::thread::spawn(move || {
            let r = ext::fetch_catalog(&agent());
            let _ = slint::invoke_from_event_loop(move || {
                FETCHING.with(|f| f.set(false));
                with_app(|a| {
                    match r {
                        Ok(c) => {
                            CATALOG.with(|x| *x.borrow_mut() = Some(c));
                            a.ui.set_ext_catalog_text("".into());
                        }
                        Err(e) => a.ui.set_ext_catalog_text(trf("Não foi possível carregar o catálogo: {}", &[&e]).into()),
                    }
                    a.ext_refresh();
                });
            });
        });
    }

    fn ext_install(self: &Rc<Self>, id: &str) {
        let Some(c) = CATALOG.with(|c| c.borrow().as_ref().and_then(|c| c.extensions.iter().find(|x| x.id == id).cloned())) else { return };
        if !BUSY.with(|b| b.borrow_mut().insert(c.id.clone())) {
            return;
        }
        ERRS.with(|e| e.borrow_mut().remove(&c.id));
        self.ext_refresh();
        std::thread::spawn(move || {
            let r = ext::install_from_catalog(&agent(), &c);
            let _ = slint::invoke_from_event_loop(move || {
                BUSY.with(|b| b.borrow_mut().remove(&c.id));
                if let Err(e) = r {
                    ERRS.with(|x| x.borrow_mut().insert(c.id.clone(), trf("Falhou: {}", &[&e])));
                }
                with_app(|a| a.ext_refresh());
            });
        });
    }

    /// Opens the picker; the picked folder/.zip waits for the confirmation (with the warning).
    fn ext_add_manual(self: &Rc<Self>, folder: bool) {
        std::thread::spawn(move || {
            let Some(p) = crate::os::pick_path(folder) else { return };
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    let name = p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string());
                    PICK.with(|x| *x.borrow_mut() = Some(p));
                    a.ui.set_ext_msg("".into());
                    a.ui.set_ext_manual_pick(name.into());
                })
            });
        });
    }

    fn ext_manual_confirm(self: &Rc<Self>, go: bool) {
        self.ui.set_ext_manual_pick("".into());
        let Some(p) = PICK.with(|x| x.borrow_mut().take()) else { return };
        if !go {
            return;
        }
        self.ui.set_ext_msg(tr("Instalando…").into());
        std::thread::spawn(move || {
            let r = ext::install_manual(&ext::root(), &p);
            let _ = slint::invoke_from_event_loop(move || {
                with_app(|a| {
                    let m = match r {
                        Ok(e) => trf("{} instalada", &[&e.name]),
                        Err(e) => trf("Falhou: {}", &[&e]),
                    };
                    a.ui.set_ext_msg(m.into());
                    a.ext_refresh();
                });
            });
        });
    }

    /// Restarts the app and its player: the service (client mode) saves its state and stops, a new
    /// copy is started (it waits for this one to let go of the single-instance endpoint), this quits.
    fn ext_restart_now(&self) {
        log("ext", json!({ "step": "restart" }));
        self.ui.set_ext_msg(tr("Reiniciando…").into());
        let client = service::client();
        std::thread::spawn(move || {
            if client {
                let st = ytune_service::client::stop_for_update(&ytune_service::ipc::endpoint());
                log("ext", json!({ "step": "restart-service", "stopped": st }));
            }
            let r = std::env::current_exe().and_then(|exe| std::process::Command::new(exe).env("YTUNE_RESTARTED", "1").spawn());
            let _ = slint::invoke_from_event_loop(move || match r {
                Ok(_) => quit_as(true),
                Err(e) => with_app(|a| a.ui.set_ext_msg(trf("Falhou: {}", &[&e.to_string()]).into())),
            });
        });
    }
}
