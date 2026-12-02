//! Windows tray icon: colour follows the protection state; menu offers open,
//! quick scan, pause/resume (UAC) and quit. Menu events are forwarded through
//! a channel and wake the UI with `request_repaint`.

use crate::client::Snapshot;
use crate::model::{self, State};
use eframe::egui;
use std::sync::mpsc::{self, Receiver};
use tray_icon::menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, TrayIcon, TrayIconBuilder};

/// Tray menu actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// Show the window.
    Open,
    /// Quick scan.
    QuickScan,
    /// Pause 15 min (UAC).
    Pause,
    /// Resume (UAC).
    Resume,
    /// Exit the dashboard (protection keeps running in the service).
    Quit,
}

/// The tray icon and its menu.
pub struct Tray {
    icon: TrayIcon,
    ids: Vec<(MenuId, Action)>,
    rx: Receiver<MenuId>,
    shown: Option<State>,
}

fn icon(state: State) -> Option<Icon> {
    let rgb = match state {
        State::Protected => [0x12, 0x80, 0x5C],
        State::Paused | State::Attention => [0xA8, 0x62, 0x00],
        State::NoSignatures | State::ServiceDown => [0xC4, 0x2B, 0x32],
    };
    Icon::from_rgba(crate::icon::shield_rgba(32, rgb), 32, 32).ok()
}

impl Tray {
    /// Create the tray icon.
    ///
    /// # Errors
    /// When the shell refuses to create the icon.
    pub fn new(ctx: &egui::Context) -> Result<Self, String> {
        let open = MenuItem::new("Open SecureShield", true, None);
        let scan = MenuItem::new("Quick scan", true, None);
        let pause = MenuItem::new("Pause protection 15 min…", true, None);
        let resume = MenuItem::new("Resume protection…", true, None);
        let quit = MenuItem::new("Exit dashboard", true, None);
        let menu = Menu::new();
        menu.append_items(&[
            &open,
            &PredefinedMenuItem::separator(),
            &scan,
            &pause,
            &resume,
            &PredefinedMenuItem::separator(),
            &quit,
        ])
        .map_err(|e| e.to_string())?;
        let ids = vec![
            (open.id().clone(), Action::Open),
            (scan.id().clone(), Action::QuickScan),
            (pause.id().clone(), Action::Pause),
            (resume.id().clone(), Action::Resume),
            (quit.id().clone(), Action::Quit),
        ];
        let (tx, rx) = mpsc::channel();
        let c = ctx.clone();
        MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
            let _ = tx.send(e.id);
            c.request_repaint();
        }));
        let icon = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("SecureShield")
            .with_icon(icon(State::ServiceDown).ok_or("icon")?)
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            icon,
            ids,
            rx,
            shown: None,
        })
    }

    /// Update the icon for `snap` and return a pending menu action.
    pub fn poll(&mut self, _ctx: &egui::Context, snap: &Snapshot) -> Option<Action> {
        let now = jiff::Timestamp::now().as_second();
        let state = model::overview(
            snap.status.as_ref(),
            &snap.threats,
            &snap.quarantined_paths(),
            snap.last_scan_end(),
            now,
        )
        .state;
        if self.shown != Some(state) {
            self.shown = Some(state);
            let _ = self.icon.set_icon(icon(state));
            let _ = self.icon.set_tooltip(Some(format!(
                "SecureShield — {}",
                crate::i18n::t(crate::i18n::Lang::En, state.key())
            )));
        }
        let id = self.rx.try_recv().ok()?;
        self.ids.iter().find(|(i, _)| *i == id).map(|(_, a)| *a)
    }
}
