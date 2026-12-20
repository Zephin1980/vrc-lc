//! Pictures from VRChat (profile icons, avatar and world thumbnails), downloaded once
//! and kept small on disk in `$XDG_CACHE_HOME/vrc-lc/images/`.
//!
//! Pictures are fetched on their own queue, apart from API requests, so a long friends
//! list never holds up anything else: a few at once, with downloads started at least
//! `SPACING` apart. Only VRChat's own servers are asked.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use reqwest::Url;
use tokio::sync::mpsc;

/// Least time between starting two downloads, to stay polite.
const SPACING: Duration = Duration::from_millis(150);
/// Downloads at once.
const PARALLEL: usize = 4;
/// Saved pictures read at once (they don't wait for downloads).
const PARALLEL_READS: usize = 8;
/// A link VRChat said doesn't exist (404) isn't asked for again for this long.
const MISSING_HOURS: u64 = 24;
/// Pictures bigger than this are refused.
const MAX_BYTES: usize = 16 * 1024 * 1024;
/// Cached pictures older than this are deleted at startup (pictures change URL when
/// their owner changes them, so old files would only pile up).
const CACHE_DAYS: u64 = 30;

/// A decoded picture, RGBA8, at most the requested size on its longer side.
#[derive(Clone, PartialEq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

/// One picture to fetch.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PictureRequest {
    pub url: String,
    /// Longest side in pixels.
    pub size: u32,
}

/// A finished request; `picture` is `None` if it couldn't be loaded.
#[derive(Debug, Clone, PartialEq)]
pub struct PictureResult {
    pub request: PictureRequest,
    pub picture: Option<Arc<Picture>>,
}

pub fn default_cache_dir() -> Option<PathBuf> {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".cache")))?;
    Some(base.join("vrc-lc/images"))
}

/// Downloads pictures with the signed-in session (VRChat's file links need it).
pub struct PictureFetcher {
    pub(crate) http: reqwest::Client,
    /// The API's host; also allowed (it serves `/file/…` and `/image/…` links).
    pub(crate) api_host: String,
    pub(crate) cache_dir: Option<PathBuf>,
}

impl PictureFetcher {
    /// Only VRChat's servers, over HTTPS (or the API's own host, for tests).
    fn allowed(&self, url: &Url) -> bool {
        let Some(host) = url.host_str() else { return false };
        if host == self.api_host {
            return true;
        }
        let vrchat = ["vrchat.cloud", "vrchat.com"].iter().any(|d| host == *d || host.ends_with(&format!(".{d}")));
        url.scheme() == "https" && vrchat
    }

    fn cache_path(&self, req: &PictureRequest) -> Option<PathBuf> {
        Some(self.cache_dir.as_ref()?.join(format!("{:016x}-{}.png", fnv1a(req.url.as_bytes()), req.size)))
    }

    /// The marker left when VRChat said a link doesn't exist (any size).
    fn missing_path(&self, url: &str) -> Option<PathBuf> {
        Some(self.cache_dir.as_ref()?.join(format!("{:016x}.missing", fnv1a(url.as_bytes()))))
    }

    /// A saved copy exists (so loading it needs no download).
    fn is_saved(&self, req: &PictureRequest) -> bool {
        self.cache_path(req).is_some_and(|p| p.is_file())
    }

    /// VRChat said lately that this link doesn't exist.
    fn known_missing(&self, url: &str) -> bool {
        let max_age = Duration::from_secs(MISSING_HOURS * 3600);
        self.missing_path(url)
            .and_then(|p| std::fs::metadata(p).ok())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age < max_age)
    }

    /// The picture, from the cache or downloaded. The flag says whether it was downloaded.
    pub async fn get(&self, req: &PictureRequest) -> Result<(Picture, bool), String> {
        self.get_paced(req, None).await
    }

    /// Like `get`; a download first waits its turn at `gate` (the earliest next start).
    async fn get_paced(&self, req: &PictureRequest, gate: Option<&tokio::sync::Mutex<tokio::time::Instant>>) -> Result<(Picture, bool), String> {
        let cached = self.cache_path(req);
        if let Some(path) = cached.clone().filter(|p| p.is_file()) {
            let pic = tokio::task::spawn_blocking(move || decode_file(&path)).await.map_err(|e| e.to_string())?;
            if let Ok(pic) = pic {
                return Ok((pic, false));
            }
        }
        if self.known_missing(&req.url) {
            return Err("not on VRChat's servers (remembered from an earlier try)".into());
        }
        let url = Url::parse(&req.url).map_err(|e| format!("bad picture link: {e}"))?;
        if !self.allowed(&url) {
            return Err(format!("not a VRChat picture link: {}", url.host_str().unwrap_or("")));
        }
        if let Some(gate) = gate {
            let mut next = gate.lock().await;
            tokio::time::sleep_until(*next).await;
            *next = tokio::time::Instant::now() + SPACING;
        }
        let resp = self.http.get(url).send().await.map_err(|e| e.to_string())?;
        if !resp.status().is_success() {
            if resp.status() == reqwest::StatusCode::NOT_FOUND {
                // Deleted pictures stay deleted; don't ask on every start.
                if let Some(p) = self.missing_path(&req.url) {
                    let _ = std::fs::write(p, b"");
                }
            }
            return Err(format!("HTTP {}", resp.status().as_u16()));
        }
        if resp.content_length().is_some_and(|n| n as usize > MAX_BYTES) {
            return Err("picture too big".into());
        }
        let bytes = resp.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BYTES {
            return Err("picture too big".into());
        }
        let size = req.size;
        tokio::task::spawn_blocking(move || {
            let pic = decode_and_shrink(&bytes, size)?;
            if let Some(path) = cached {
                // Best effort: a missing cache only costs a download.
                let _ = save_png(&path, &pic);
            }
            Ok((pic, true))
        })
        .await
        .map_err(|e| e.to_string())?
    }
}

/// Fetches requests as they arrive, `PARALLEL` at a time; `urgent` ones (`true`) jump
/// the queue.
pub async fn run_fetcher(fetcher: PictureFetcher, mut requests: mpsc::UnboundedReceiver<(PictureRequest, bool)>, done: mpsc::UnboundedSender<PictureResult>) {
    if let Some(dir) = fetcher.cache_dir.clone() {
        tokio::task::spawn_blocking(move || prune(&dir));
    }
    let fetcher = Arc::new(fetcher);
    let gate = Arc::new(tokio::sync::Mutex::new(tokio::time::Instant::now()));
    // Downloads wait their turn; saved pictures are read on their own, so a slow download
    // never holds up pictures already on disk.
    let mut queue: VecDeque<PictureRequest> = VecDeque::new();
    let mut reads: VecDeque<PictureRequest> = VecDeque::new();
    let mut running = tokio::task::JoinSet::new();
    let mut reading = tokio::task::JoinSet::new();
    let mut failures = 0u32;
    let mut closed = false;
    loop {
        while let Ok((req, urgent)) = requests.try_recv() {
            let q = if fetcher.is_saved(&req) || fetcher.known_missing(&req.url) { &mut reads } else { &mut queue };
            if urgent { q.push_front(req) } else { q.push_back(req) }
        }
        while reading.len() < PARALLEL_READS {
            let Some(req) = reads.pop_front() else { break };
            let fetcher = fetcher.clone();
            reading.spawn(async move {
                let result = fetcher.get_paced(&req, None).await;
                (req, result)
            });
        }
        while running.len() < PARALLEL {
            let Some(req) = queue.pop_front() else { break };
            let (fetcher, gate) = (fetcher.clone(), gate.clone());
            running.spawn(async move {
                let result = fetcher.get_paced(&req, Some(&gate)).await;
                (req, result)
            });
        }
        if closed && running.is_empty() && reading.is_empty() && reads.is_empty() && queue.is_empty() {
            return;
        }
        tokio::select! {
            msg = requests.recv(), if !closed => match msg {
                Some((req, urgent)) => {
                    let q = if fetcher.is_saved(&req) || fetcher.known_missing(&req.url) { &mut reads } else { &mut queue };
                    if urgent { q.push_front(req) } else { q.push_back(req) }
                }
                None => closed = true,
            },
            Some(joined) = reading.join_next(), if !reading.is_empty() => {
                let Ok((request, result)) = joined else { continue };
                if done.send(PictureResult { request, picture: result.ok().map(|(p, _)| Arc::new(p)) }).is_err() {
                    return;
                }
            }
            Some(joined) = running.join_next(), if !running.is_empty() => {
                let Ok((request, result)) = joined else { continue };
                let picture = match result {
                    Ok((p, _)) => Some(Arc::new(p)),
                    Err(e) => {
                        // A few are enough to see what's wrong; don't flood the log.
                        failures += 1;
                        if failures <= 5 {
                            crate::applog::warn(&format!("picture {}: {e}", request.url));
                        }
                        None
                    }
                };
                if done.send(PictureResult { request, picture }).is_err() {
                    return;
                }
            }
        }
    }
}

fn decode_file(path: &Path) -> Result<Picture, String> {
    let img = image::open(path).map_err(|e| e.to_string())?.to_rgba8();
    Ok(Picture { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

fn decode_and_shrink(bytes: &[u8], size: u32) -> Result<Picture, String> {
    let mut img = image::load_from_memory(bytes).map_err(|e| format!("can't read picture: {e}"))?;
    if img.width() > size || img.height() > size {
        img = img.resize(size, size, image::imageops::FilterType::Triangle);
    }
    let img = img.to_rgba8();
    Ok(Picture { width: img.width(), height: img.height(), rgba: img.into_raw() })
}

fn save_png(path: &Path, pic: &Picture) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = path.with_extension("tmp");
    image::save_buffer_with_format(&tmp, &pic.rgba, pic.width, pic.height, image::ColorType::Rgba8, image::ImageFormat::Png).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn prune(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let max_age = Duration::from_secs(CACHE_DAYS * 24 * 3600);
    for e in entries.filter_map(|e| e.ok()) {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > max_age);
        if old {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// A stable hash for cache file names (std's hasher may change between Rust versions).
fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf29ce484222325, |h, &b| (h ^ b as u64).wrapping_mul(0x100000001b3))
}

#[cfg(test)]
mod tests {
    use super::*;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn png_bytes(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        let img = image::RgbaImage::from_pixel(w, h, image::Rgba([10, 20, 30, 255]));
        img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png).unwrap();
        out
    }

    #[tokio::test]
    async fn fetches_several_pictures_at_once() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png_bytes(8, 8)).set_delay(Duration::from_millis(400)))
            .mount(&server)
            .await;
        let host = Url::parse(&server.uri()).unwrap().host_str().unwrap().to_string();
        let f = PictureFetcher { http: reqwest::Client::new(), api_host: host, cache_dir: None };
        let (tx, rx) = mpsc::unbounded_channel();
        let (done_tx, mut done) = mpsc::unbounded_channel();
        let started = std::time::Instant::now();
        tokio::spawn(run_fetcher(f, rx, done_tx));
        for i in 0..4 {
            tx.send((PictureRequest { url: format!("{}/api/1/image/file_{i}/1/256", server.uri()), size: 8 }, false)).unwrap();
        }
        for _ in 0..4 {
            assert!(done.recv().await.unwrap().picture.is_some());
        }
        // One at a time would take 4 × 400 ms; together it's one delay plus the start spacing.
        assert!(started.elapsed() < Duration::from_millis(1300), "took {:?}", started.elapsed());
    }

    #[tokio::test]
    async fn downloads_shrinks_and_caches() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/image/file_x/1/256"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png_bytes(400, 200)))
            .expect(1)
            .mount(&server)
            .await;
        let dir = std::env::temp_dir().join(format!("vrclc-pictures-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let host = Url::parse(&server.uri()).unwrap().host_str().unwrap().to_string();
        let f = PictureFetcher { http: reqwest::Client::new(), api_host: host, cache_dir: Some(dir.clone()) };
        let req = PictureRequest { url: format!("{}/api/1/image/file_x/1/256", server.uri()), size: 100 };
        let (pic, downloaded) = f.get(&req).await.unwrap();
        assert!(downloaded);
        assert_eq!((pic.width, pic.height), (100, 50));
        // Second time from disk; the server expects only one request.
        let (again, downloaded) = f.get(&req).await.unwrap();
        assert!(!downloaded);
        assert_eq!(again, pic);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[tokio::test]
    async fn refuses_other_hosts() {
        let f = PictureFetcher { http: reqwest::Client::new(), api_host: "api.vrchat.cloud".into(), cache_dir: None };
        let req = |u: &str| PictureRequest { url: u.into(), size: 64 };
        assert!(f.get(&req("https://example.com/a.png")).await.unwrap_err().contains("not a VRChat"));
        assert!(f.get(&req("http://files.vrchat.cloud/a.png")).await.unwrap_err().contains("not a VRChat"));
        assert!(f.allowed(&Url::parse("https://files.vrchat.cloud/a.png").unwrap()));
        assert!(!f.allowed(&Url::parse("https://evilvrchat.cloud/a.png").unwrap()));
    }

    #[tokio::test]
    async fn saved_pictures_skip_the_download_queue_and_missing_ones_are_remembered() {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/api/1/image/file_slow/1/256"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(png_bytes(8, 8)).set_delay(Duration::from_millis(1500)))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/1/image/file_gone/1/256"))
            .respond_with(ResponseTemplate::new(404))
            // Asked once; the second time the marker answers.
            .expect(1)
            .mount(&server)
            .await;
        let dir = std::env::temp_dir().join(format!("vrclc-pictures-queue-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let host = Url::parse(&server.uri()).unwrap().host_str().unwrap().to_string();
        let f = PictureFetcher { http: reqwest::Client::new(), api_host: host.clone(), cache_dir: Some(dir.clone()) };
        let saved = PictureRequest { url: format!("{}/api/1/image/file_saved/1/256", server.uri()), size: 8 };
        save_png(&f.cache_path(&saved).unwrap(), &Picture { width: 1, height: 1, rgba: vec![1, 2, 3, 255] }).unwrap();
        let gone = PictureRequest { url: format!("{}/api/1/image/file_gone/1/256", server.uri()), size: 8 };
        assert!(f.get(&gone).await.is_err());
        assert!(f.known_missing(&gone.url));

        let (tx, rx) = mpsc::unbounded_channel();
        let (done_tx, mut done) = mpsc::unbounded_channel();
        tokio::spawn(run_fetcher(f, rx, done_tx));
        // Four slow downloads fill every download slot; the saved picture still comes at once.
        for i in 0..4 {
            tx.send((PictureRequest { url: format!("{}/api/1/image/file_slow/1/256?{i}", server.uri()), size: 8 }, false)).unwrap();
        }
        tx.send((saved.clone(), false)).unwrap();
        tx.send((gone.clone(), false)).unwrap();
        let started = std::time::Instant::now();
        let mut seen = Vec::new();
        while seen.len() < 2 {
            let r = done.recv().await.unwrap();
            if r.request == saved || r.request == gone {
                seen.push(r.request.clone());
            }
        }
        assert!(started.elapsed() < Duration::from_millis(1000), "waited behind downloads: {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
