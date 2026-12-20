//! Checking whether VRChat (and SteamVR, an OpenXR runtime, and Wine) is running.
//!
//! A full look through `/proc` reads every process's details (hundreds of files), and
//! these are asked every second or so. So a process once found is remembered by its ID
//! and only that one is checked again; while it isn't running, the full look happens at
//! most every `RESCAN`.

use std::sync::Mutex;
use std::time::{Duration, Instant};

/// How long "not running" is believed before looking through every process again.
const RESCAN: Duration = Duration::from_secs(3);

struct Seen {
    pid: Option<u32>,
    scanned: Option<Instant>,
}

impl Seen {
    const fn new() -> Self {
        Self { pid: None, scanned: None }
    }
}

static VRCHAT: Mutex<Seen> = Mutex::new(Seen::new());
static STEAMVR: Mutex<Seen> = Mutex::new(Seen::new());
static WINESERVER: Mutex<Seen> = Mutex::new(Seen::new());
static XR_RUNTIME: Mutex<Seen> = Mutex::new(Seen::new());

fn cached(seen: &Mutex<Seen>, matches: fn(u32) -> bool) -> bool {
    let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(pid) = s.pid {
        // Still there and still the same program (IDs get reused).
        if matches(pid) {
            return true;
        }
        s.pid = None;
        s.scanned = None;
    }
    if s.scanned.is_some_and(|t| t.elapsed() < RESCAN) {
        return false;
    }
    s.scanned = Some(Instant::now());
    s.pid = find(matches);
    s.pid.is_some()
}

fn find(matches: fn(u32) -> bool) -> Option<u32> {
    let entries = std::fs::read_dir("/proc").ok()?;
    entries.filter_map(|e| e.ok()).filter_map(|e| e.file_name().to_str()?.parse::<u32>().ok()).find(|&pid| matches(pid))
}

/// Under Proton the game shows up as a Wine process with the Windows executable in its
/// arguments.
fn is_vrchat(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline")).is_ok_and(|cmd| cmd.split(|&b| b == 0).any(|arg| arg.ends_with(b"VRChat.exe")))
}

fn comm_is(pid: u32, names: &[&str]) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|c| names.contains(&c.trim()))
}

fn is_steamvr(pid: u32) -> bool {
    comm_is(pid, &["vrserver", "vrcompositor"])
}

/// Monado's service (also what Envision runs) and WiVRn's server.
fn is_xr_runtime(pid: u32) -> bool {
    comm_is(pid, &["monado-service", "wivrn-server"])
}

fn is_wineserver(pid: u32) -> bool {
    comm_is(pid, &["wineserver", "wineserver64"])
}

/// True if a process whose command line names `VRChat.exe` is running. May be up to
/// `RESCAN` late noticing a start; a stop is noticed at once.
pub fn vrchat_running() -> bool {
    cached(&VRCHAT, is_vrchat)
}

/// Like `vrchat_running`, but always looks right now (before writing VRChat's files).
pub fn vrchat_running_now() -> bool {
    find(is_vrchat).is_some()
}

/// True if SteamVR is running (its server or compositor process is up).
pub fn steamvr_running() -> bool {
    cached(&STEAMVR, is_steamvr)
}

/// True if a stand-alone OpenXR runtime (Monado, WiVRn) is running.
pub fn openxr_runtime_running() -> bool {
    cached(&XR_RUNTIME, is_xr_runtime)
}

/// True if a Wine server is running (cached like `vrchat_running`).
pub fn wineserver_running() -> bool {
    cached(&WINESERVER, is_wineserver)
}

/// Like `wineserver_running`, but always looks right now.
pub fn wineserver_running_now() -> bool {
    find(is_wineserver).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remembers_a_found_process_and_waits_before_looking_again() {
        static ME: Mutex<Seen> = Mutex::new(Seen::new());
        assert!(cached(&ME, |pid| pid == std::process::id()));
        assert_eq!(ME.lock().unwrap().pid, Some(std::process::id()), "found by a full look, then remembered");

        static NOBODY: Mutex<Seen> = Mutex::new(Seen::new());
        assert!(!cached(&NOBODY, |_| false));
        let first = NOBODY.lock().unwrap().scanned;
        assert!(!cached(&NOBODY, |_| false));
        assert_eq!(NOBODY.lock().unwrap().scanned, first, "no second full look within RESCAN");
    }
}
