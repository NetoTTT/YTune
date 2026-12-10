// System tray icon (tray-icon/muda on the winit thread). Menu and click events are forwarded to the
// Slint event loop as `TrayCmd`s by the caller-provided `send`; no polling timer. As in YTune Lite, a
// left click toggles the mini player (anchored at the icon) and a double click shows the main window.
use crate::i18n::tr;
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Clone, Copy, Debug)]
pub enum TrayCmd {
    Show,
    /// Toggle the mini player; tray icon center in physical pixels (None from the menu).
    Mini(Option<(i32, i32)>),
    Toggle,
    Next,
    Prev,
    /// Show the window with the "Ouvir junto" panel open.
    Together,
    Quit,
}

pub struct Tray {
    icon: TrayIcon,
    toggle: MenuItem,
    /// show, mini, next, prev, together, quit: relabeled on a language change.
    items: [MenuItem; 6],
    playing: std::cell::Cell<bool>,
}

/// Simplified YTune mark (ring + play) in the current theme accents.
fn make_icon(acc: [u32; 3]) -> Icon {
    Icon::from_rgba(ytune_core::color::mark_rgba(acc, 32), 32, 32).expect("icon")
}

impl Tray {
    pub fn new(send: impl Fn(TrayCmd) + Send + Sync + Clone + 'static) -> Result<Tray, String> {
        let show = MenuItem::with_id("show", tr("Mostrar YTune"), true, None);
        let mini = MenuItem::with_id("mini", tr("Mini player"), true, None);
        let toggle = MenuItem::with_id("toggle", tr("Tocar"), true, None);
        let next = MenuItem::with_id("next", tr("Próxima"), true, None);
        let prev = MenuItem::with_id("prev", tr("Anterior"), true, None);
        let together = MenuItem::with_id("together", tr("Ouvir junto"), true, None);
        let quit = MenuItem::with_id("quit", tr("Sair"), true, None);
        let menu = Menu::new();
        menu.append_items(&[&show, &mini, &PredefinedMenuItem::separator(), &toggle, &next, &prev, &PredefinedMenuItem::separator(), &together, &PredefinedMenuItem::separator(), &quit])
            .map_err(|e| e.to_string())?;
        let s1 = send.clone();
        MenuEvent::set_event_handler(Some(std::sync::Arc::new(move |e: MenuEvent| {
            let cmd = match e.id().as_ref() {
                "show" => TrayCmd::Show,
                "mini" => TrayCmd::Mini(None),
                "toggle" => TrayCmd::Toggle,
                "next" => TrayCmd::Next,
                "prev" => TrayCmd::Prev,
                "together" => TrayCmd::Together,
                "quit" => TrayCmd::Quit,
                _ => return,
            };
            s1(cmd);
        })));
        TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
            match e {
                TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, rect, .. } => {
                    let (x, y) = (rect.position.x as i32 + rect.size.width as i32 / 2, rect.position.y as i32 + rect.size.height as i32 / 2);
                    send(TrayCmd::Mini(Some((x, y))));
                }
                TrayIconEvent::DoubleClick { button: MouseButton::Left, .. } => send(TrayCmd::Show),
                _ => {}
            }
        }));
        let icon = TrayIconBuilder::new()
            .with_tooltip("YTune")
            .with_menu(Box::new(menu))
            .with_menu_on_left_click(false)
            .with_icon(make_icon(ytune_core::color::PRESETS[0].1))
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Tray { icon, toggle, items: [show, mini, next, prev, together, quit], playing: std::cell::Cell::new(false) })
    }

    pub fn set_accents(&self, acc: [u32; 3]) {
        let _ = self.icon.set_icon(Some(make_icon(acc)));
    }

    pub fn set_playing(&self, playing: bool) {
        self.playing.set(playing);
        self.toggle.set_text(tr(if playing { "Pausar" } else { "Tocar" }));
    }

    /// Menu labels again in the current language.
    pub fn relabel(&self) {
        for (it, t) in self.items.iter().zip(["Mostrar YTune", "Mini player", "Próxima", "Anterior", "Ouvir junto", "Sair"]) {
            it.set_text(tr(t));
        }
        self.set_playing(self.playing.get());
    }

    pub fn set_tooltip(&self, text: &str) {
        let s: String = text.chars().take(120).collect();
        let _ = self.icon.set_tooltip(Some(if s.is_empty() { "YTune".to_string() } else { s }));
    }
}
