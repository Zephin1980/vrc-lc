//! Writing your data out as CSV and JSON, and reading ID lists back in.

use std::path::{Path, PathBuf};

/// Quotes a CSV field when needed (RFC 4180).
fn field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s.to_string() }
}

/// A CSV document from a header and rows.
pub fn csv(header: &[&str], rows: &[Vec<String>]) -> String {
    let mut out = header.iter().map(|h| field(h)).collect::<Vec<_>>().join(",");
    out.push_str("\r\n");
    for row in rows {
        out.push_str(&row.iter().map(|c| field(c)).collect::<Vec<_>>().join(","));
        out.push_str("\r\n");
    }
    out
}

/// A Discord username mentioned in a bio, if any ("discord: name", "Discord - name", "dc: name").
pub fn discord_name_in(bio: &str) -> Option<String> {
    for line in bio.lines() {
        let lower = line.to_ascii_lowercase();
        // The keyword as a whole word, followed by a separator.
        let found = ["discord", "dc"].iter().find_map(|k| {
            lower.match_indices(k).map(|(p, _)| (p, k.len())).find(|&(p, len)| {
                let before_ok = lower[..p].chars().next_back().is_none_or(|c| !c.is_alphanumeric());
                let after_ok = lower[p + len..].chars().next().is_some_and(|c| c.is_whitespace() || matches!(c, ':' | '-' | '=' | '>' | '|' | '@'));
                before_ok && after_ok
            })
        });
        let Some(pos) = found else { continue };
        let rest = &line[pos.0 + pos.1..];
        let rest = rest.trim_start_matches(|c: char| c.is_whitespace() || matches!(c, ':' | '-' | '=' | '>' | '|' | '@'));
        let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | '#')).collect();
        if name.len() >= 2 && !name.eq_ignore_ascii_case("server") {
            return Some(name);
        }
    }
    None
}

/// IDs with the given prefix (`wrld_`, `avtr_`, `usr_`…) in pasted text, in order, without repeats.
pub fn ids_in(text: &str, prefix: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut rest = text;
    while let Some(pos) = rest.find(prefix) {
        let tail = &rest[pos..];
        let len = tail.char_indices().find(|(i, c)| *i >= prefix.len() && !(c.is_ascii_hexdigit() || *c == '-')).map(|(i, _)| i).unwrap_or(tail.len());
        let id = &tail[..len];
        if id.len() >= prefix.len() + 36 && !out.iter().any(|x| x == id) {
            out.push(id.to_string());
        }
        rest = &tail[len.max(prefix.len())..];
    }
    out
}

/// `~/Documents/VRC-LC` (or the desktop's documents folder from `user-dirs.dirs`).
pub fn export_dir() -> Option<PathBuf> {
    let home = PathBuf::from(std::env::var_os("HOME")?);
    let config = std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".config"));
    let documents = std::fs::read_to_string(config.join("user-dirs.dirs"))
        .ok()
        .and_then(|text| {
            text.lines().find_map(|l| {
                let v = l.strip_prefix("XDG_DOCUMENTS_DIR=")?.trim().trim_matches('"');
                Some(PathBuf::from(v.replace("$HOME", &home.to_string_lossy())))
            })
        })
        .unwrap_or_else(|| home.join("Documents"));
    Some(documents.join("VRC-LC"))
}

/// Writes `files` (name, contents) into a new dated folder under `base` and returns it.
pub fn write_export(base: &Path, stamp: &str, files: &[(&str, String)]) -> std::io::Result<PathBuf> {
    let dir = base.join(format!("export-{stamp}"));
    std::fs::create_dir_all(&dir)?;
    for (name, contents) in files {
        std::fs::write(dir.join(name), contents)?;
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_quotes_when_needed() {
        let out = csv(&["name", "note"], &[vec!["Ann".into(), "met at \"the\" cabin, twice".into()], vec!["Bo".into(), "line\nbreak".into()]]);
        assert_eq!(out, "name,note\r\nAnn,\"met at \"\"the\"\" cabin, twice\"\r\nBo,\"line\nbreak\"\r\n");
    }

    #[test]
    fn finds_discord_names_in_bios() {
        assert_eq!(discord_name_in("Hi!\nDiscord: some_user.42\nbye").as_deref(), Some("some_user.42"));
        assert_eq!(discord_name_in("dc - Fox#1234").as_deref(), Some("Fox#1234"));
        assert_eq!(discord_name_in("join our discord server!"), None);
        assert_eq!(discord_name_in("no socials"), None);
        assert_eq!(discord_name_in("Wonderland dcave: no"), None, "not a whole word");
    }

    #[test]
    fn finds_ids() {
        let w = "wrld_4cf554b4-430c-4f8f-b53e-1f294eed230b";
        let a = "avtr_c38a1615-5bf5-42b4-84eb-a8b6c37cbd11";
        let text = format!("{w}, {a}\nhttps://vrchat.com/home/world/{w}");
        assert_eq!(ids_in(&text, "wrld_"), vec![w.to_string()]);
        assert_eq!(ids_in(&text, "avtr_"), vec![a.to_string()]);
    }
}
