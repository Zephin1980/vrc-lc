//! VRC-LC's one icon (packaging/vrc-lc.svg), built into the programs so every package
//! and every place (window, tray, notifications, VR overlay) shows the same picture.

/// The icon itself.
pub const SVG: &[u8] = include_bytes!("../../../packaging/vrc-lc.svg");

/// The icon drawn at `size`×`size`, as straight (not premultiplied) RGBA.
pub fn rgba(size: u32) -> Option<Vec<u8>> {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(SVG, &usvg::Options::default()).ok()?;
    let mut pixmap = tiny_skia::Pixmap::new(size, size)?;
    let scale = size as f32 / tree.size().width().max(tree.size().height());
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    Some(
        pixmap
            .pixels()
            .iter()
            .flat_map(|p| {
                let c = p.demultiply();
                [c.red(), c.green(), c.blue(), c.alpha()]
            })
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_draws() {
        let px = super::rgba(32).expect("icon renders");
        assert_eq!(px.len(), 32 * 32 * 4);
        // The bubble is white in the middle and transparent in the corner.
        let at = |x: usize, y: usize| &px[(y * 32 + x) * 4..(y * 32 + x) * 4 + 4];
        assert_eq!(at(0, 31)[3], 0);
        assert!(at(16, 6).iter().all(|&v| v > 200), "{:?}", at(16, 6));
    }
}
