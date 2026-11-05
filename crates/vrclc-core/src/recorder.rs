//! Keeps the history database in step with VRChat's log files.

use std::fmt;
use std::path::Path;

use crate::history::History;
use crate::log::parse_line;
use crate::steam::VrchatInstall;
use crate::tail::LogTail;

#[derive(Debug)]
pub enum RecordError {
    Io(std::io::Error),
    Db(rusqlite::Error),
}

impl fmt::Display for RecordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RecordError::Io(e) => write!(f, "can't read the log: {e}"),
            RecordError::Db(e) => write!(f, "can't save history: {e}"),
        }
    }
}

impl std::error::Error for RecordError {}

impl From<std::io::Error> for RecordError {
    fn from(e: std::io::Error) -> Self {
        RecordError::Io(e)
    }
}

impl From<rusqlite::Error> for RecordError {
    fn from(e: rusqlite::Error) -> Self {
        RecordError::Db(e)
    }
}

/// Imports finished logs once and follows the newest one as VRChat writes it.
pub struct Recorder {
    pub history: History,
    install: VrchatInstall,
    tail: Option<LogTail>,
    /// Write VRC-LC's metadata into new screenshots (they're indexed either way).
    pub annotate_screenshots: bool,
}

/// Tries before giving up on a screenshot file that's missing or unreadable.
const SCREENSHOT_ATTEMPTS: u32 = 10;

impl Recorder {
    pub fn new(history: History, install: VrchatInstall) -> Self {
        Self { history, install, tail: None, annotate_screenshots: true }
    }

    pub fn install(&self) -> &VrchatInstall {
        &self.install
    }

    /// The log being followed, once [`Recorder::sync`] has run.
    pub fn current_log(&self) -> Option<&Path> {
        self.tail.as_ref().map(|t| t.path())
    }

    /// The key the history database uses for the followed log.
    pub fn current_log_key(&self) -> Option<String> {
        self.current_log().map(|p| p.to_string_lossy().into_owned())
    }

    /// Stores anything new. Returns how many events were recorded.
    pub fn sync(&mut self) -> Result<usize, RecordError> {
        let mut files = self.install.log_files();
        let Some(latest) = files.pop() else { return Ok(0) };
        let mut recorded = 0;

        // Older logs belong to sessions that are over: import what's left, then close them.
        for file in &files {
            let key = file.to_string_lossy();
            if self.history.is_ended(&key)? {
                continue;
            }
            let mut tail = LogTail::from_offset(file, self.history.imported_offset(&key)?);
            recorded += self.import(&mut tail)?;
            self.history.end_log(&key)?;
        }

        if self.tail.as_ref().map(|t| t.path()) != Some(latest.as_path()) {
            let key = latest.to_string_lossy().into_owned();
            self.tail = Some(LogTail::from_offset(&latest, self.history.imported_offset(&key)?));
        }
        let mut tail = self.tail.take().expect("tail set above");
        let result = self.import(&mut tail);
        self.tail = Some(tail);
        let recorded = recorded + result?;
        self.process_screenshots()?;
        Ok(recorded)
    }

    /// Indexes new screenshots and writes VRC-LC's metadata into them.
    fn process_screenshots(&mut self) -> Result<(), RecordError> {
        for shot in self.history.pending_screenshots()? {
            let real = self.install.real_path(&shot.windows_path);
            let last_try = shot.attempts + 1 >= SCREENSHOT_ATTEMPTS;
            let state = match &real {
                None => "missing",
                Some(path) if !path.is_file() => {
                    if last_try { "missing" } else { "pending" }
                }
                Some(_) if !self.annotate_screenshots => "done",
                Some(path) => match crate::screenshots::annotate_file(path, &shot.info) {
                    Ok(_) => "done",
                    // Most likely VRChat is still writing it; try again shortly.
                    Err(_) if !last_try => "pending",
                    Err(e) => {
                        crate::applog::warn(&format!("couldn't add metadata to {}: {e}", path.display()));
                        "failed"
                    }
                },
            };
            self.history.screenshot_result(&shot, real.as_deref(), state)?;
        }
        Ok(())
    }

    fn import(&mut self, tail: &mut LogTail) -> Result<usize, RecordError> {
        let lines = tail.poll()?;
        let events: Vec<_> = lines.iter().filter_map(|l| parse_line(l)).collect();
        let key = tail.path().to_string_lossy().into_owned();
        if !lines.is_empty() {
            self.history.record(&key, tail.consumed(), &events)?;
        }
        Ok(events.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn imports_old_logs_once_and_follows_the_newest() {
        let home = std::env::temp_dir().join(format!("vrclc-recorder-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let prefix = home.join("pfx");
        let logs = VrchatInstall { prefix: prefix.clone() }.log_dir();
        std::fs::create_dir_all(&logs).unwrap();
        std::fs::write(
            logs.join("output_log_2026-11-01_10-00-00.txt"),
            "2026.11.01 10:00:00 Debug      -  [Behaviour] Joining wrld_a:1\n\
             2026.11.01 10:00:01 Debug      -  [Behaviour] Joining or Creating Room: Old World\n\
             2026.11.01 10:05:00 Debug      -  [Behaviour] OnPlayerJoined Me (usr_me)\n",
        )
        .unwrap();
        let newest = logs.join("output_log_2026-11-02_10-00-00.txt");
        let mut f = std::fs::File::create(&newest).unwrap();
        writeln!(f, "2026.11.02 10:00:00 Debug      -  [Behaviour] Joining wrld_b:2").unwrap();
        f.flush().unwrap();

        let mut rec = Recorder::new(History::open_in_memory().unwrap(), VrchatInstall { prefix });
        assert_eq!(rec.sync().unwrap(), 4);
        assert_eq!(rec.sync().unwrap(), 0, "nothing new, nothing re-imported");

        let visits = rec.history.recent_instances(10).unwrap();
        assert_eq!(visits.len(), 2);
        assert_eq!(visits[1].world_name.as_deref(), Some("Old World"));
        assert!(visits[1].left_at.is_some(), "the old log's session is over");
        assert!(visits[0].left_at.is_none(), "the newest log is still being followed");

        writeln!(f, "2026.11.02 10:01:00 Debug      -  [Behaviour] OnPlayerJoined Me (usr_me)").unwrap();
        f.flush().unwrap();
        assert_eq!(rec.sync().unwrap(), 1);
        let key = rec.current_log_key().unwrap();
        let cur = rec.history.current_instance(&key).unwrap().unwrap();
        assert_eq!(rec.history.players(cur.id, true).unwrap().len(), 1);

        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn annotates_screenshots_from_the_log() {
        let home = std::env::temp_dir().join(format!("vrclc-recorder-shot-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        let prefix = home.join("pfx");
        let install = VrchatInstall { prefix: prefix.clone() };
        std::fs::create_dir_all(install.log_dir()).unwrap();
        // The prefix's drive link, as Wine makes it.
        std::fs::create_dir_all(prefix.join("drive_c/shots")).unwrap();
        std::fs::create_dir_all(prefix.join("dosdevices")).unwrap();
        std::os::unix::fs::symlink("../drive_c", prefix.join("dosdevices/c:")).unwrap();
        let mut png_bytes = Vec::new();
        {
            let mut enc = png::Encoder::new(&mut png_bytes, 1, 1);
            enc.set_color(png::ColorType::Rgba);
            enc.write_header().unwrap().write_image_data(&[0, 0, 0, 255]).unwrap();
        }
        let shot = prefix.join("drive_c/shots/a.png");
        std::fs::write(&shot, &png_bytes).unwrap();
        std::fs::write(
            install.log_dir().join("output_log_2026-11-02_10-00-00.txt"),
            "2026.11.02 10:00:00 Debug      -  [Behaviour] Joining wrld_b:2\n\
             2026.11.02 10:00:01 Debug      -  [Behaviour] Joining or Creating Room: Shot World\n\
             2026.11.02 10:00:05 Debug      -  [Behaviour] OnPlayerJoined Me (usr_me)\n\
             2026.11.02 10:01:00 Debug      -  [VRC Camera] Took screenshot to: C:\\shots\\a.png\n",
        )
        .unwrap();

        let mut rec = Recorder::new(History::open_in_memory().unwrap(), install);
        rec.sync().unwrap();
        let info = crate::screenshots::read_info(&std::fs::read(&shot).unwrap()).expect("metadata written");
        assert_eq!(info.world_name, "Shot World");
        assert_eq!(info.players.len(), 1);
        assert_eq!(rec.history.screenshots("shot", 10).unwrap().len(), 1);
        std::fs::remove_dir_all(&home).unwrap();
    }
}
