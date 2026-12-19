//! Settings > VRChat's settings: back up and restore the game's own settings.

use std::path::PathBuf;

use chrono::Local;
use slint::{ComponentHandle, ModelRc, VecModel};
use vrclc_core::playerprefs::{self, backup_dir, list_backups, wine_running};
use vrclc_core::process::vrchat_running;

use crate::{MainWindow, ResultRow};

fn user_reg() -> Option<PathBuf> {
    vrclc_core::find_vrchat().into_iter().next().map(|i| i.user_reg())
}

pub fn start(ui: &MainWindow) {
    let weak = ui.as_weak();
    ui.on_backup_vrchat_settings(move || {
        let Some(ui) = weak.upgrade() else { return };
        let result = (|| -> Result<String, String> {
            let reg = user_reg().ok_or("VRChat's Proton prefix wasn't found")?;
            let text = std::fs::read_to_string(&reg).map_err(|e| format!("can't read {}: {e}", reg.display()))?;
            let now = Local::now();
            let b = playerprefs::backup(&text, &now.format("%Y-%m-%d %H:%M:%S").to_string()).ok_or("VRChat hasn't saved any settings yet")?;
            let dir = backup_dir().ok_or("no home folder")?;
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let path = dir.join(format!("{}.json", now.format("%Y-%m-%d_%H-%M-%S")));
            std::fs::write(&path, serde_json::to_vec_pretty(&b).unwrap_or_default()).map_err(|e| e.to_string())?;
            Ok(format!("Backed up {} VRChat settings.", b.entries.len()))
        })();
        crate::account_ui::toast(&ui, &result.unwrap_or_else(|e| format!("Backup failed: {e}")));
        refresh(&ui);
    });
    let weak = ui.as_weak();
    ui.on_restore_vrchat_settings(move |i| {
        let Some(ui) = weak.upgrade() else { return };
        let result = (|| -> Result<String, String> {
            // Wine writes user.reg when it exits, which would undo the restore.
            if vrclc_core::process::vrchat_running_now() || wine_running() {
                return Err("close VRChat first (and wait a few seconds for Wine to finish)".into());
            }
            let dir = backup_dir().ok_or("no home folder")?;
            let (_, saved) = list_backups(&dir).into_iter().nth(i.max(0) as usize).ok_or("that backup is gone")?;
            let reg = user_reg().ok_or("VRChat's Proton prefix wasn't found")?;
            let text = std::fs::read_to_string(&reg).map_err(|e| e.to_string())?;
            let restored = playerprefs::restore(&text, &saved).ok_or("VRChat's settings section is missing from the registry")?;
            // Keep the file as it was, then swap the new one in.
            let keep = reg.with_file_name(format!("user.reg.vrclc-before-restore-{}", Local::now().format("%Y-%m-%d_%H-%M-%S")));
            std::fs::copy(&reg, &keep).map_err(|e| e.to_string())?;
            let tmp = reg.with_file_name("user.reg.vrclc-tmp");
            std::fs::write(&tmp, restored).map_err(|e| e.to_string())?;
            std::fs::rename(&tmp, &reg).map_err(|e| e.to_string())?;
            vrclc_core::applog::info(&format!("restored VRChat settings from {}; previous user.reg kept as {}", saved.saved_at, keep.display()));
            Ok(format!("Restored VRChat's settings from {}. The previous registry is kept next to it.", saved.saved_at))
        })();
        crate::account_ui::toast(&ui, &result.unwrap_or_else(|e| format!("Restore failed: {e}")));
    });
    refresh(ui);
}

pub fn refresh(ui: &MainWindow) {
    let rows: Vec<ResultRow> = backup_dir()
        .map(|d| list_backups(&d))
        .unwrap_or_default()
        .iter()
        .map(|(_, b)| ResultRow { title: format!("Saved {}", b.saved_at).into(), detail: format!("{} settings", b.entries.len()).into() })
        .collect();
    ui.set_vrchat_backups(ModelRc::new(VecModel::from(rows)));
    // Only a hint for the buttons; the save itself checks again with a fresh look.
    ui.set_vrchat_closed(!vrchat_running() && !vrclc_core::process::wineserver_running());
}
