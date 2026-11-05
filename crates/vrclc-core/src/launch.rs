//! Starting VRChat through Steam, optionally straight into an instance.
//!
//! VRChat accepts a `vrchat://launch?id=<location>` link as a launch argument, and Steam
//! passes arguments after `-applaunch <appid>` on to the game, Proton included.

use std::path::Path;
use std::process::{Command, Stdio};

use crate::steam::VRCHAT_APP_ID;

/// The link VRChat understands for "start in this instance".
pub fn launch_link(location: &str) -> String {
    format!("vrchat://launch?ref=vrc-lc&id={location}")
}

/// How to run Steam on this machine: the native client if it's on PATH, else Flatpak Steam.
pub fn steam_program(path_var: Option<&str>, home: &Path) -> Option<Vec<String>> {
    let on_path = path_var.unwrap_or("").split(':').filter(|d| !d.is_empty()).any(|d| Path::new(d).join("steam").is_file());
    if on_path {
        return Some(vec!["steam".into()]);
    }
    if home.join(".var/app/com.valvesoftware.Steam").is_dir() {
        return Some(vec!["flatpak".into(), "run".into(), "com.valvesoftware.Steam".into()]);
    }
    None
}

/// The full command line that starts VRChat, optionally into `location`.
pub fn launch_command(steam: &[String], location: Option<&str>) -> Vec<String> {
    let mut cmd = steam.to_vec();
    cmd.push("-applaunch".into());
    cmd.push(VRCHAT_APP_ID.to_string());
    if let Some(loc) = location {
        cmd.push(launch_link(loc));
    }
    cmd
}

/// Starts VRChat. Returns quickly: Steam does the rest in the background.
pub fn launch_vrchat(location: Option<&str>) -> std::io::Result<()> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from).unwrap_or_default();
    let path = std::env::var("PATH").ok();
    let Some(steam) = steam_program(path.as_deref(), &home) else {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "Steam isn't installed (neither `steam` nor Flatpak Steam was found)"));
    };
    let cmd = launch_command(&steam, location);
    Command::new(&cmd[0]).args(&cmd[1..]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_launch_commands() {
        let steam = vec!["steam".to_string()];
        assert_eq!(launch_command(&steam, None), ["steam", "-applaunch", "438100"]);
        assert_eq!(
            launch_command(&steam, Some("wrld_a:1~private(usr_b)~region(eu)")),
            ["steam", "-applaunch", "438100", "vrchat://launch?ref=vrc-lc&id=wrld_a:1~private(usr_b)~region(eu)"]
        );
    }

    #[test]
    fn finds_native_or_flatpak_steam() {
        let dir = std::env::temp_dir().join(format!("vrclc-launch-test-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        assert_eq!(steam_program(Some(bin.to_str().unwrap()), &dir), None);
        std::fs::create_dir_all(dir.join(".var/app/com.valvesoftware.Steam")).unwrap();
        assert_eq!(steam_program(Some(bin.to_str().unwrap()), &dir).unwrap()[0], "flatpak");
        std::fs::write(bin.join("steam"), "").unwrap();
        assert_eq!(steam_program(Some(bin.to_str().unwrap()), &dir).unwrap(), ["steam"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
