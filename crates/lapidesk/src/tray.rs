use crate::APP_ICON_PNG;
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Open,
    CopyQuickLink,
    Quit,
}

pub struct AppTray {
    _tray: TrayIcon,
    id_open: MenuId,
    id_copy: MenuId,
    id_quit: MenuId,
}

impl AppTray {
    pub fn try_new() -> Option<Self> {
        let img = image::load_from_memory(APP_ICON_PNG).ok()?.into_rgba8();
        let (w, h) = img.dimensions();
        let icon = tray_icon::Icon::from_rgba(img.into_raw(), w, h).ok()?;

        let item_open = MenuItem::new("Abrir LapiDesk", true, None);
        let item_copy = MenuItem::new("Copiar enlace Quick Connect", true, None);
        let sep = PredefinedMenuItem::separator();
        let item_quit = MenuItem::new("Salir", true, None);

        let id_open = item_open.id().clone();
        let id_copy = item_copy.id().clone();
        let id_quit = item_quit.id().clone();

        let menu = Menu::new();
        let _ = menu.append(&item_open);
        let _ = menu.append(&item_copy);
        let _ = menu.append(&sep);
        let _ = menu.append(&item_quit);

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("LapiDesk")
            .with_icon(icon)
            .build()
            .ok()?;

        Some(Self {
            _tray: tray,
            id_open,
            id_copy,
            id_quit,
        })
    }

    pub fn poll_action(&self) -> Option<TrayAction> {
        if let Ok(ev) = MenuEvent::receiver().try_recv() {
            if ev.id == self.id_open {
                return Some(TrayAction::Open);
            }
            if ev.id == self.id_copy {
                return Some(TrayAction::CopyQuickLink);
            }
            if ev.id == self.id_quit {
                return Some(TrayAction::Quit);
            }
        }
        if let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = ev
            {
                return Some(TrayAction::Open);
            }
        }
        None
    }
}
