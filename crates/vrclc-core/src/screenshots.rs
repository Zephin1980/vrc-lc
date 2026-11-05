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
