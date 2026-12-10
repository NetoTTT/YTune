// Linux tray icon: a StatusNotifierItem (ksni, D-Bus) so a left click reaches us (AppIndicator only
// opens the menu). Same API and behaviour as the Windows tray: a left click toggles the mini player
// anchored at the click, the menu has show / mini / play / next / prev / quit. Menu and click events
// run on ksni's thread and are forwarded with the caller's `send`.
use crate::i18n::tr;
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub enum TrayCmd {
    Show,
    /// Toggle the mini player; click point in physical pixels (None from the menu).
    Mini(Option<(i32, i32)>),
    Toggle,
    Next,
    Prev,
    /// Show the window with the "Ouvir junto" panel open.
    Together,
    Quit,
}

struct Sni {
    send: Arc<dyn Fn(TrayCmd) + Send + Sync>,
    icon: ksni::Icon,
    tip: String,
    playing: bool,
}

/// Simplified YTune mark (ring + play) in the current theme accents, as ARGB32 (network order).
fn make_icon(acc: [u32; 3]) -> ksni::Icon {
    let rgba = ytune_core::color::mark_rgba(acc, 32);
    let data = rgba.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
    ksni::Icon { width: 32, height: 32, data }
}

impl ksni::Tray for Sni {
    fn id(&self) -> String {
        "ytune".into()
    }
    fn title(&self) -> String {
        "YTune".into()
    }
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        vec![self.icon.clone()]
    }
    fn tool_tip(&self) -> ksni::ToolTip {
        ksni::ToolTip { title: if self.tip.is_empty() { "YTune".into() } else { self.tip.clone() }, ..Default::default() }
    }
    fn activate(&mut self, x: i32, y: i32) {
        (self.send)(TrayCmd::Mini((x > 0 || y > 0).then_some((x, y))));
    }
    fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
        use ksni::menu::{MenuItem, StandardItem};
        let item = |label: &str, c: TrayCmd| -> MenuItem<Self> {
            StandardItem { label: tr(label), activate: Box::new(move |t: &mut Self| (t.send)(c)), ..Default::default() }.into()
        };
        vec![
            item("Mostrar YTune", TrayCmd::Show),
            item("Mini player", TrayCmd::Mini(None)),
            MenuItem::Separator,
            item(if self.playing { "Pausar" } else { "Tocar" }, TrayCmd::Toggle),
            item("Próxima", TrayCmd::Next),
            item("Anterior", TrayCmd::Prev),
            MenuItem::Separator,
            item("Ouvir junto", TrayCmd::Together),
            MenuItem::Separator,
            item("Sair", TrayCmd::Quit),
        ]
    }
}

pub struct Tray {
    handle: ksni::Handle<Sni>,
}

impl Tray {
    pub fn new(send: impl Fn(TrayCmd) + Send + Sync + Clone + 'static) -> Result<Tray, String> {
        let svc = ksni::TrayService::new(Sni { send: Arc::new(send), icon: make_icon(ytune_core::color::PRESETS[0].1), tip: String::new(), playing: false });
        let handle = svc.handle();
        svc.spawn();
        Ok(Tray { handle })
    }

    pub fn set_accents(&self, acc: [u32; 3]) {
        let icon = make_icon(acc);
        self.handle.update(move |t| t.icon = icon);
    }

    pub fn set_playing(&self, playing: bool) {
        self.handle.update(move |t| t.playing = playing);
    }

    /// Menu labels again in the current language (the menu is rebuilt from `tr` on every update).
    pub fn relabel(&self) {
        self.handle.update(|_| {});
    }

    pub fn set_tooltip(&self, text: &str) {
        let s: String = text.chars().take(120).collect();
        self.handle.update(move |t| t.tip = s);
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.handle.shutdown();
    }
}
