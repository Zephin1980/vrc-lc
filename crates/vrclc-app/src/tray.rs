//! The optional tray icon (StatusNotifierItem). Plasma, Xfce, Cinnamon, MATE and most
//! panels show it; GNOME needs the AppIndicator extension. The app works fully without it.

use ksni::menu::StandardItem;
use ksni::{MenuItem, Tray};

use crate::MainWindow;

pub struct AppTray {
    pub window: slint::Weak<MainWindow>,
}

impl AppTray {
    fn show_window(&self) {
        let _ = self.window.upgrade_in_event_loop(|ui| {
            let _ = slint::ComponentHandle::show(&ui);
        });
    }
}

impl Tray for AppTray {
    fn id(&self) -> String {
        "vrc-lc".into()
    }

    fn title(&self) -> String {
        "VRC-LC".into()
    }

    fn icon_name(&self) -> String {
        // A themed icon every desktop has, until VRC-LC ships its own.
        "applications-games".into()
    }

    fn activate(&mut self, _x: i32, _y: i32) {
        self.show_window();
    }

    fn menu(&self) -> Vec<MenuItem<Self>> {
        vec![
            StandardItem { label: "Show VRC-LC".into(), activate: Box::new(|t: &mut Self| t.show_window()), ..Default::default() }.into(),
            MenuItem::Separator,
            StandardItem {
                label: "Quit".into(),
                icon_name: "application-exit".into(),
                activate: Box::new(|_| {
                    vrclc_core::applog::info("Quit chosen from the tray");
                    let _ = slint::quit_event_loop();
                }),
                ..Default::default()
            }
            .into(),
        ]
    }
}
