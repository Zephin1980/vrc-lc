//! Checking whether VRChat is running.

/// True if a process whose command line names `VRChat.exe` is running. Under Proton the
/// game shows up as a Wine process with the Windows executable in its arguments.
pub fn vrchat_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else { return false };
    entries.filter_map(|e| e.ok()).any(|e| {
        let is_pid = e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()));
        is_pid
            && std::fs::read(e.path().join("cmdline")).is_ok_and(|cmd| {
                cmd.split(|&b| b == 0).any(|arg| arg.ends_with(b"VRChat.exe"))
            })
    })
}

/// True if SteamVR is running (its server or compositor process is up).
pub fn steamvr_running() -> bool {
    let Ok(entries) = std::fs::read_dir("/proc") else { return false };
    entries.filter_map(|e| e.ok()).any(|e| {
        std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| matches!(c.trim(), "vrserver" | "vrcompositor"))
    })
}
