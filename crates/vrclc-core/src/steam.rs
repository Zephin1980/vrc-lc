//! Finding VRChat's Proton prefix on Linux.
//!
//! VRChat (Steam app 438100) runs under Proton, so everything it writes lives in a Wine
//! prefix at `<steam library>/steamapps/compatdata/438100/pfx`. Steam can be installed in
//! several places (distro package, `~/.local/share/Steam`, Flatpak), and each install can
//! have extra library folders listed in `steamapps/libraryfolders.vdf`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

pub const VRCHAT_APP_ID: u32 = 438100;

/// Places a Steam install commonly lives, relative to the home folder.
const STEAM_ROOTS: &[&str] = &[
    ".steam/steam",
    ".steam/root",
    ".steam/debian-installation",
    ".local/share/Steam",
    ".var/app/com.valvesoftware.Steam/.local/share/Steam",
    ".var/app/com.valvesoftware.Steam/data/Steam",
];

/// One VRChat install, identified by its Proton prefix.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VrchatInstall {
    /// The Wine prefix (`.../compatdata/438100/pfx`).
    pub prefix: PathBuf,
}

impl VrchatInstall {
    fn user_dir(&self) -> PathBuf {
        self.prefix.join("drive_c/users/steamuser")
    }

    /// Folder holding `output_log_*.txt`.
    pub fn log_dir(&self) -> PathBuf {
        self.user_dir().join("AppData/LocalLow/VRChat/VRChat")
    }

    /// Default screenshot folder. It only exists after the first in-game screenshot,
    /// and players can point VRChat somewhere else.
    pub fn default_pictures_dir(&self) -> PathBuf {
        self.user_dir().join("Pictures/VRChat")
    }

    /// The prefix's registry file, where VRChat keeps its settings (PlayerPrefs).
    pub fn user_reg(&self) -> PathBuf {
        self.prefix.join("user.reg")
    }

    /// Turns a path as the game sees it (`C:\users\steamuser\…`, any drive letter) into
    /// the real path, through the prefix's drive links.
    pub fn real_path(&self, windows_path: &str) -> Option<PathBuf> {
        let (drive, rest) = windows_path.split_once(':')?;
        let drive = drive.trim();
        if drive.len() != 1 || !drive.chars().all(|c| c.is_ascii_alphabetic()) {
            return None;
        }
        let mut path = self.prefix.join("dosdevices").join(format!("{}:", drive.to_ascii_lowercase()));
        for part in rest.split(['\\', '/']).filter(|p| !p.is_empty()) {
            path.push(part);
        }
        Some(path)
    }

    /// Log files, oldest first. VRChat names them `output_log_YYYY-MM-DD_HH-MM-SS.txt`,
    /// so sorting by name sorts by start time.
    pub fn log_files(&self) -> Vec<PathBuf> {
        log_files_in(&self.log_dir())
    }

    /// The newest log file, if any.
    pub fn latest_log(&self) -> Option<PathBuf> {
        self.log_files().pop()
    }
}

pub fn log_files_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("output_log_") && n.ends_with(".txt"))
        })
        .collect();
    files.sort();
    files
}

/// Every VRChat install found under the current user's home folder.
pub fn find_vrchat() -> Vec<VrchatInstall> {
    match std::env::var_os("HOME") {
        Some(home) => find_vrchat_in_home(Path::new(&home)),
        None => Vec::new(),
    }
}

pub fn find_vrchat_in_home(home: &Path) -> Vec<VrchatInstall> {
    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for root in STEAM_ROOTS.iter().map(|r| home.join(r)) {
        for library in library_paths(&root) {
            let prefix = library
                .join("steamapps/compatdata")
                .join(VRCHAT_APP_ID.to_string())
                .join("pfx");
            // Several roots are often symlinks to the same install; compare real paths.
            let Ok(real) = prefix.canonicalize() else { continue };
            if real.is_dir() && seen.insert(real.clone()) {
                found.push(VrchatInstall { prefix: real });
            }
        }
    }
    found
}

/// The Steam root itself plus every library folder listed in its `libraryfolders.vdf`.
fn library_paths(root: &Path) -> Vec<PathBuf> {
    let mut paths = vec![root.to_path_buf()];
    if let Ok(text) = std::fs::read_to_string(root.join("steamapps/libraryfolders.vdf")) {
        paths.extend(parse_library_folders(&text));
    }
    paths
}

/// Pulls the `"path"` values out of a `libraryfolders.vdf` file.
///
/// The file is Valve's KeyValues text format; we only need lines shaped like
/// `"path"		"/home/me/games/SteamLibrary"`.
pub fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| {
            let rest = line.trim().strip_prefix("\"path\"")?;
            let value = rest.trim().strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(value.replace("\\\\", "\\")))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_library_paths() {
        let vdf = r#"
"libraryfolders"
{
	"0"
	{
		"path"		"/home/someone/.steam/debian-installation"
		"label"		""
	}
	"1"
	{
		"path"		"/mnt/games/SteamLibrary"
	}
}"#;
        assert_eq!(
            parse_library_folders(vdf),
            vec![
                PathBuf::from("/home/someone/.steam/debian-installation"),
                PathBuf::from("/mnt/games/SteamLibrary"),
            ]
        );
    }

    #[test]
    fn maps_windows_paths_into_the_prefix() {
        let install = VrchatInstall { prefix: PathBuf::from("/games/pfx") };
        assert_eq!(
            install.real_path(r"C:\users\steamuser\Pictures\VRChat\a.png"),
            Some(PathBuf::from("/games/pfx/dosdevices/c:/users/steamuser/Pictures/VRChat/a.png"))
        );
        assert_eq!(install.real_path(r"Z:\home\me\shots\b.png"), Some(PathBuf::from("/games/pfx/dosdevices/z:/home/me/shots/b.png")));
        assert_eq!(install.real_path("no drive"), None);
    }

    #[test]
    fn finds_prefix_and_dedupes_symlinked_roots() {
        let home = std::env::temp_dir().join(format!("vrclc-steam-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let real_root = home.join(".local/share/Steam");
        let logs = real_root.join("steamapps/compatdata/438100/pfx/drive_c/users/steamuser/AppData/LocalLow/VRChat/VRChat");
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(logs.join("output_log_2026-01-02_10-00-00.txt"), "").unwrap();
        std::fs::write(logs.join("output_log_2026-01-01_10-00-00.txt"), "").unwrap();
        std::fs::write(logs.join("notes.txt"), "").unwrap();
        std::fs::create_dir_all(home.join(".steam")).unwrap();
        std::os::unix::fs::symlink(&real_root, home.join(".steam/steam")).unwrap();

        let found = find_vrchat_in_home(&home);
        assert_eq!(found.len(), 1);
        let latest = found[0].latest_log().unwrap();
        assert!(latest.ends_with("output_log_2026-01-02_10-00-00.txt"));
        assert_eq!(found[0].log_files().len(), 2);

        std::fs::remove_dir_all(&home).unwrap();
    }
}
