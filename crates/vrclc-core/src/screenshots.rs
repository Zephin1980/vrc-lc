//! Adding VRC-LC's metadata to VRChat screenshots.
//!
//! VRChat already stores the world and photographer in an XMP chunk. VRC-LC adds an
//! `iTXt` chunk with the keyword `VRC-LC` holding JSON: the exact instance and everyone
//! who was in it when the picture was taken. The image data isn't touched: the chunk is
//! inserted after the header and the file keeps its modification time.

use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const KEYWORD: &str = "VRC-LC";
const SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', b'\r', b'\n', 0x1a, b'\n'];

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScreenshotPlayer {
    pub id: String,
    pub name: String,
}

/// What VRC-LC writes into a screenshot.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ScreenshotInfo {
    pub application: String,
    pub version: String,
    /// Local time, `YYYY-MM-DD HH:MM:SS`.
    pub taken_at: String,
    pub world_id: String,
    pub world_name: String,
    /// The full instance location, `wrld_…:…`.
    pub instance: String,
    pub players: Vec<ScreenshotPlayer>,
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xedb8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// The chunks of a PNG file, as (type, start offset of the chunk, total chunk length).
fn chunks(data: &[u8]) -> io::Result<Vec<([u8; 4], usize, usize)>> {
    if data.len() < 8 || data[..8] != SIGNATURE {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a PNG file"));
    }
    let mut out = Vec::new();
    let mut i = 8;
    while i + 12 <= data.len() {
        let len = u32::from_be_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        let kind: [u8; 4] = data[i + 4..i + 8].try_into().unwrap();
        let total = 12 + len;
        if i + total > data.len() {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "PNG chunk runs past the end of the file"));
        }
        out.push((kind, i, total));
        i += total;
        if &kind == b"IEND" {
            break;
        }
    }
    Ok(out)
}

/// An uncompressed `iTXt` chunk: keyword, flags, empty language and translated keyword, text.
fn itxt_chunk(keyword: &str, text: &str) -> Vec<u8> {
    let mut body = Vec::new();
    body.extend_from_slice(keyword.as_bytes());
    body.extend_from_slice(&[0, 0, 0, 0, 0]);
    body.extend_from_slice(text.as_bytes());
    let mut chunk = Vec::with_capacity(body.len() + 12);
    chunk.extend_from_slice(&(body.len() as u32).to_be_bytes());
    let mut typed = b"iTXt".to_vec();
    typed.extend_from_slice(&body);
    chunk.extend_from_slice(&typed);
    chunk.extend_from_slice(&crc32(&typed).to_be_bytes());
    chunk
}

/// Reads VRC-LC's metadata from PNG bytes, if present.
pub fn read_info(data: &[u8]) -> Option<ScreenshotInfo> {
    for (kind, start, total) in chunks(data).ok()? {
        if &kind != b"iTXt" {
            continue;
        }
        let body = &data[start + 8..start + total - 4];
        let rest = body.strip_prefix(KEYWORD.as_bytes())?.strip_prefix(&[0u8])?;
        // Not compressed (flag 0), method 0, then two empty NUL-terminated strings.
        let text = rest.strip_prefix(&[0u8, 0, 0, 0])?;
        return serde_json::from_slice(text).ok();
    }
    None
}

/// Adds VRC-LC's metadata to a PNG in memory. Returns `None` if it's already there.
pub fn with_info(data: &[u8], info: &ScreenshotInfo) -> io::Result<Option<Vec<u8>>> {
    let list = chunks(data)?;
    if read_info(data).is_some() {
        return Ok(None);
    }
    let Some(&(_, ihdr_start, ihdr_len)) = list.first().filter(|(k, _, _)| k == b"IHDR") else {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "PNG doesn't start with a header chunk"));
    };
    let json = serde_json::to_string(info).expect("info serializes");
    let insert_at = ihdr_start + ihdr_len;
    let chunk = itxt_chunk(KEYWORD, &json);
    let mut out = Vec::with_capacity(data.len() + chunk.len());
    out.extend_from_slice(&data[..insert_at]);
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&data[insert_at..]);
    Ok(Some(out))
}

/// Adds the metadata to a screenshot file in place, keeping its modification time.
/// Returns false if the file already had it.
pub fn annotate_file(path: &Path, info: &ScreenshotInfo) -> io::Result<bool> {
    let data = std::fs::read(path)?;
    let Some(updated) = with_info(&data, info)? else { return Ok(false) };
    let modified = std::fs::metadata(path)?.modified()?;
    // Write a sibling file and rename it over the original, so a crash can't leave half a picture.
    let tmp = path.with_extension("png.vrclc-tmp");
    std::fs::write(&tmp, &updated)?;
    let f = std::fs::File::options().write(true).open(&tmp)?;
    f.set_modified(modified)?;
    f.sync_all()?;
    drop(f);
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A valid 1x1 PNG.
    fn tiny_png() -> Vec<u8> {
        let mut out = Vec::new();
        let mut enc = png::Encoder::new(&mut out, 1, 1);
        enc.set_color(png::ColorType::Rgba);
        enc.write_header().unwrap().write_image_data(&[255, 0, 0, 255]).unwrap();
        out
    }

    fn info() -> ScreenshotInfo {
        ScreenshotInfo {
            application: "VRC-LC".into(),
            world_name: "Cozy Cabin".into(),
            instance: "wrld_c:1~region(eu)".into(),
            players: vec![ScreenshotPlayer { id: "usr_a".into(), name: "Ann".into() }],
            ..Default::default()
        }
    }

    #[test]
    fn crc_matches_png_spec() {
        // The IEND chunk's CRC is fixed by the spec.
        assert_eq!(crc32(b"IEND"), 0xae42_6082);
    }

    #[test]
    fn adds_reads_and_keeps_the_image() {
        let original = tiny_png();
        let updated = with_info(&original, &info()).unwrap().unwrap();
        assert_eq!(read_info(&updated), Some(info()));
        assert_eq!(with_info(&updated, &info()).unwrap(), None, "added only once");
        // Still decodes to the same pixel.
        let mut dec = png::Decoder::new(std::io::Cursor::new(updated)).read_info().unwrap();
        let mut buf = vec![0; dec.output_buffer_size().unwrap()];
        dec.next_frame(&mut buf).unwrap();
        assert_eq!(&buf[..4], &[255, 0, 0, 255]);
    }

    #[test]
    fn annotates_files_in_place_and_keeps_the_date() {
        let path = std::env::temp_dir().join(format!("vrclc-shot-test-{}.png", std::process::id()));
        std::fs::write(&path, tiny_png()).unwrap();
        let old = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(old).unwrap();

        assert!(annotate_file(&path, &info()).unwrap());
        assert!(!annotate_file(&path, &info()).unwrap());
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), old);
        assert_eq!(read_info(&std::fs::read(&path).unwrap()).unwrap().world_name, "Cozy Cabin");
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn rejects_non_png() {
        assert!(with_info(b"not a png", &info()).is_err());
    }
}

// ------------------------------------------------------------------ folder sync

/// What a folder check changed.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SyncReport {
    pub added: usize,
    pub moved: usize,
    pub missing: usize,
}

fn is_picture(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref(), Some("png" | "jpg" | "jpeg" | "webp"))
}

/// Pictures in `dir` and its subfolders (VRChat makes one per month), a few levels deep.
fn pictures_in(dir: &Path, depth: u32, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth > 0 {
                pictures_in(&p, depth - 1, out);
            }
        } else if is_picture(&p) {
            out.push(p);
        }
    }
}

/// When a picture was taken: from VRChat's file name
/// (`VRChat_2026-11-30_21-03-53.123_1920x1080.png`), else the file's modified time.
pub fn taken_at(path: &Path) -> Option<chrono::NaiveDateTime> {
    let name = path.file_name()?.to_str()?;
    let from_name = name.strip_prefix("VRChat_").and_then(|rest| {
        let stamp: String = rest.chars().take(19).collect();
        chrono::NaiveDateTime::parse_from_str(&stamp, "%Y-%m-%d_%H-%M-%S").ok()
    });
    from_name.or_else(|| {
        let modified = std::fs::metadata(path).ok()?.modified().ok()?;
        Some(chrono::DateTime::<chrono::Local>::from(modified).naive_local())
    })
}

/// VRC-LC's details saved in a picture, reading only its start (they sit before the image data).
fn info_from_file(path: &Path) -> Option<ScreenshotInfo> {
    use std::io::Read;
    let mut head = Vec::new();
    std::fs::File::open(path).ok()?.take(512 * 1024).read_to_end(&mut head).ok()?;
    read_info(&head)
}

/// Matches the screenshot list against the folders on disk: pictures the log never
/// mentioned are added, moved ones are followed by file name, gone ones are marked
/// missing (and come back if they reappear). Pictures you removed from the list stay off.
pub fn sync_folders(history: &mut crate::History, folders: &[std::path::PathBuf]) -> SyncReport {
    let mut report = SyncReport::default();
    let mut found = Vec::new();
    for dir in folders {
        pictures_in(dir, 3, &mut found);
    }
    found.sort();
    found.dedup();
    let by_name: std::collections::HashMap<String, &std::path::PathBuf> =
        found.iter().filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), p))).collect();
    let known = history.screenshot_files().unwrap_or_default();
    let known_paths: std::collections::HashSet<&str> = known.iter().map(|(p, _)| p.as_str()).collect();
    let known_names: std::collections::HashSet<String> =
        known.iter().filter_map(|(p, _)| Some(Path::new(p).file_name()?.to_string_lossy().into_owned())).collect();
    // Listed pictures whose file is gone: follow a move, or mark missing.
    for (path, state) in &known {
        if state == "removed" {
            continue;
        }
        if Path::new(path).exists() {
            // Back where it was.
            if state == "missing" {
                let _ = history.move_screenshot(path, path);
            }
            continue;
        }
        let name = Path::new(path).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match by_name.get(&name) {
            Some(new_path) if !known_paths.contains(new_path.to_string_lossy().as_ref()) => {
                if history.move_screenshot(path, &new_path.to_string_lossy()).is_ok() {
                    report.moved += 1;
                }
            }
            _ if state != "missing" => {
                if history.screenshot_missing(path).is_ok() {
                    report.missing += 1;
                }
            }
            _ => {}
        }
    }
    // Pictures nobody listed yet.
    for p in &found {
        let s = p.to_string_lossy();
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if known_paths.contains(s.as_ref()) || known_names.contains(&name) {
            continue;
        }
        let Some(when) = taken_at(p) else { continue };
        let info = info_from_file(p);
        let world = info.as_ref().map(|i| i.world_name.clone()).unwrap_or_default();
        let players = info.map(|i| serde_json::to_string(&i.players).unwrap_or_else(|_| "[]".into())).unwrap_or_else(|| "[]".into());
        if history.add_found_screenshot(&s, when, &world, &players).is_ok() {
            report.added += 1;
        }
    }
    report
}

#[cfg(test)]
mod sync_tests {
    use super::*;

    #[test]
    fn folders_and_list_stay_in_step() {
        let dir = std::env::temp_dir().join(format!("vrclc-sync-{}", std::process::id()));
        let month = dir.join("2026-11");
        std::fs::create_dir_all(&month).unwrap();
        let a = month.join("VRChat_2026-11-30_21-03-53.123_1920x1080.png");
        std::fs::write(&a, b"not really a png").unwrap();
        let mut h = crate::History::open_in_memory().unwrap();

        // Found in the folder although the log never mentioned it.
        assert_eq!(sync_folders(&mut h, &[dir.clone()]).added, 1);
        let rows = h.screenshots("", 10).unwrap();
        assert_eq!(rows[0].taken_at.format("%Y-%m-%d %H:%M:%S").to_string(), "2026-11-30 21:03:53");
        assert_eq!(sync_folders(&mut h, &[dir.clone()]), SyncReport::default());

        // Moved to another folder: followed by name.
        let other = dir.join("kept");
        std::fs::create_dir_all(&other).unwrap();
        let b = other.join(a.file_name().unwrap());
        std::fs::rename(&a, &b).unwrap();
        assert_eq!(sync_folders(&mut h, &[dir.clone()]).moved, 1);
        assert_eq!(h.screenshots("", 10).unwrap()[0].path, b.to_string_lossy());

        // Deleted: off the list; back when it reappears.
        std::fs::remove_file(&b).unwrap();
        assert_eq!(sync_folders(&mut h, &[dir.clone()]).missing, 1);
        assert!(h.screenshots("", 10).unwrap().is_empty());
        std::fs::write(&b, b"again").unwrap();
        sync_folders(&mut h, &[dir.clone()]);
        assert_eq!(h.screenshots("", 10).unwrap().len(), 1);

        // Removed from the list by you: stays off.
        h.remove_screenshot(&b.to_string_lossy()).unwrap();
        sync_folders(&mut h, &[dir.clone()]);
        assert!(h.screenshots("", 10).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
