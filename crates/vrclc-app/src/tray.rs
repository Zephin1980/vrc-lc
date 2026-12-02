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
        let _ = self.window.upgrade_in_event_loop(|ui| crate::instance::bring_forward(&ui));
    }
}

impl Tray for AppTray {
    fn id(&self) -> String {
        "vrc-lc".into()
    }

    fn title(&self) -> String {
        "VRC-LC".into()
    }

    // No theme icon name: hosts would prefer it, and it may not be installed (AppImage).
    // The pixmaps are drawn from the same SVG as the app and window icon.
    fn icon_pixmap(&self) -> Vec<ksni::Icon> {
        [16, 22, 24, 32, 48, 64]
            .into_iter()
            .filter_map(|size| {
                let rgba = crate::brand::rgba(size)?;
                // The tray wants ARGB32 in network byte order.
                let data = rgba.chunks_exact(4).flat_map(|p| [p[3], p[0], p[1], p[2]]).collect();
                Some(ksni::Icon { width: size as i32, height: size as i32, data })
            })
            .collect()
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
