//! Decoded pictures kept in memory, up to a budget. Past it the oldest go first; they're
//! still in the disk cache, so showing one again only costs a quick reload.

use std::collections::{HashMap, VecDeque};

/// About 96 MB of decoded pixels: every friend's icon (96 px, ~37 KB each) plus a good
/// number of thumbnails (~260 KB) and banners (up to ~1.6 MB).
/// Picture sizes: round icons for people and groups, wide thumbnails, big pictures.
pub const ICON_PX: u32 = 96;
pub const THUMB_PX: u32 = 256;
pub const PICTURE_PX: u32 = 640;

/// A picture's cache key: its size and address.
pub fn picture_key(url: &str, size: u32) -> String {
    format!("{size}:{url}")
}

/// The first letter of a name, for a picture that hasn't arrived.
pub fn initial(name: &str) -> slint::SharedString {
    name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default().into()
}

const BUDGET_BYTES: usize = 96 * 1024 * 1024;

#[derive(Default)]
pub struct PictureCache {
    images: HashMap<String, (slint::Image, usize)>,
    /// Keys, oldest first. A key put back in moves to the end.
    order: VecDeque<String>,
    bytes: usize,
    budget: usize,
}

impl PictureCache {
    pub fn new() -> Self {
        Self::with_budget(BUDGET_BYTES)
    }

    fn with_budget(budget: usize) -> Self {
        Self { budget, ..Default::default() }
    }

    pub fn get(&self, key: &str) -> Option<&slint::Image> {
        self.images.get(key).map(|(image, _)| image)
    }

    pub fn insert(&mut self, key: String, image: slint::Image) {
        let size = image.size();
        let bytes = size.width as usize * size.height as usize * 4;
        if let Some((_, old)) = self.images.insert(key.clone(), (image, bytes)) {
            self.bytes -= old;
            self.order.retain(|k| *k != key);
        }
        self.bytes += bytes;
        self.order.push_back(key);
        // Keep at least the newest one, however big.
        while self.bytes > self.budget && self.order.len() > 1 {
            let Some(oldest) = self.order.pop_front() else { break };
            if let Some((_, b)) = self.images.remove(&oldest) {
                self.bytes -= b;
            }
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.images.len()
    }

    #[cfg(test)]
    pub fn bytes(&self) -> usize {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(w: u32, h: u32) -> slint::Image {
        slint::Image::from_rgba8(slint::SharedPixelBuffer::new(w, h))
    }

    #[test]
    fn drops_the_oldest_past_the_budget() {
        // Room for two 10×10 pictures (400 bytes each).
        let mut c = PictureCache::with_budget(800);
        c.insert("a".into(), image(10, 10));
        c.insert("b".into(), image(10, 10));
        assert_eq!((c.len(), c.bytes()), (2, 800));
        c.insert("c".into(), image(10, 10));
        assert!(c.get("a").is_none(), "oldest dropped");
        assert!(c.get("b").is_some() && c.get("c").is_some());
        assert_eq!(c.bytes(), 800);
    }

    #[test]
    fn putting_one_back_counts_it_once_and_makes_it_newest() {
        let mut c = PictureCache::with_budget(800);
        c.insert("a".into(), image(10, 10));
        c.insert("b".into(), image(10, 10));
        c.insert("a".into(), image(10, 10));
        assert_eq!(c.bytes(), 800);
        c.insert("c".into(), image(10, 10));
        assert!(c.get("b").is_none(), "b is now the oldest");
        assert!(c.get("a").is_some());
    }

    #[test]
    fn keeps_one_picture_bigger_than_the_budget() {
        let mut c = PictureCache::with_budget(100);
        c.insert("big".into(), image(10, 10));
        assert!(c.get("big").is_some());
    }
}
