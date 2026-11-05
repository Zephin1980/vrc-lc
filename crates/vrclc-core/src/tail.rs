//! Reading a log file as VRChat writes it, one complete line at a time.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Follows one file, returning only lines added since the last poll.
#[derive(Debug)]
pub struct LogTail {
    path: PathBuf,
    offset: u64,
    /// Bytes after the last newline, kept until the line is finished.
    partial: Vec<u8>,
}

impl LogTail {
    /// Starts at the beginning of the file, so the first poll returns everything in it.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), offset: 0, partial: Vec::new() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Returns the complete lines written since the last call.
    pub fn poll(&mut self) -> io::Result<Vec<String>> {
        let mut file = File::open(&self.path)?;
        let len = file.metadata()?.len();
        if len < self.offset {
            // The file was truncated or replaced; start over.
            self.offset = 0;
            self.partial.clear();
        }
        if len == self.offset {
            return Ok(Vec::new());
        }
        file.seek(SeekFrom::Start(self.offset))?;
        let mut buf = std::mem::take(&mut self.partial);
        let read = file.take(len - self.offset).read_to_end(&mut buf)?;
        self.offset += read as u64;

        let mut lines = Vec::new();
        let mut start = 0;
        for (i, &b) in buf.iter().enumerate() {
            if b == b'\n' {
                let line = String::from_utf8_lossy(&buf[start..i]);
                lines.push(line.trim_end_matches('\r').to_string());
                start = i + 1;
            }
        }
        self.partial = buf[start..].to_vec();
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn returns_only_new_complete_lines() {
        let path = std::env::temp_dir().join(format!("vrclc-tail-test-{}.txt", std::process::id()));
        let mut f = File::create(&path).unwrap();
        write!(f, "one\ntwo\nthr").unwrap();
        f.flush().unwrap();

        let mut tail = LogTail::new(&path);
        assert_eq!(tail.poll().unwrap(), vec!["one", "two"]);
        assert!(tail.poll().unwrap().is_empty());

        write!(f, "ee\r\nfour\n").unwrap();
        f.flush().unwrap();
        assert_eq!(tail.poll().unwrap(), vec!["three", "four"]);

        std::fs::remove_file(&path).unwrap();
    }
}
