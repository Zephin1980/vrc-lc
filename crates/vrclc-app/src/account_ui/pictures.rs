//! Pictures arriving from the fetcher, onto every row and page showing them.

use super::*;

/// A picture arrived: put it on every row and popup showing it.
pub(super) fn show_picture(ui: &MainWindow, result: PictureResult) {
    let size = result.request.size;
    if size == crate::details_ui::VIEW_PX {
        // Full-size pictures only ever go to the viewer; they're too big to keep around.
        crate::details_ui::viewer_picture(ui, &result.request.url, result.picture.as_deref());
        return;
    }
    let Some(pic) = result.picture else { return };
    let image = if size == ICON_PX {
        round_icon(&pic.rgba, pic.width, pic.height)
    } else {
        slint::Image::from_rgba8(slint::SharedPixelBuffer::clone_from_slice(&pic.rgba, pic.width, pic.height))
    };
    let url = result.request.url;
    let key = picture_key(&url, size);
    let shown_in = with_state(|st| {
        st.pictures.insert(key.clone(), image.clone());
        if size == ICON_PX {
            for &i in st.icon_rows.get(&url).into_iter().flatten() {
                if let Some(mut row) = st.friend_rows.row_data(i) {
                    row.icon = image.clone();
                    row.has_icon = true;
                    st.friend_rows.set_row_data(i, row);
                }
            }
        }
        let in_groups = size == ICON_PX && st.my_groups.iter().any(|g| g.icon_url == url);
        (st.profile.is_some() || st.world.is_some() || st.avatar.is_some() || st.group.is_some(), in_groups)
    });
    let Some((in_details, in_groups)) = shown_in else { return };
    if in_details {
        crate::details_ui::refresh_soon(ui);
    }
    if in_groups {
        show_my_groups(ui);
    }
}

/// The middle square of a picture, cut to a circle (so it's round with any renderer).
pub fn round_icon(rgba: &[u8], width: u32, height: u32) -> slint::Image {
    let side = width.min(height);
    let (x0, y0) = ((width - side) / 2, (height - side) / 2);
    let mut px = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(side, side);
    let r = side as f32 / 2.0;
    for (i, p) in px.make_mut_slice().iter_mut().enumerate() {
        let (x, y) = (i as u32 % side, i as u32 / side);
        let src = (((y0 + y) * width + x0 + x) * 4) as usize;
        let [red, green, blue, alpha] = [rgba[src], rgba[src + 1], rgba[src + 2], rgba[src + 3]];
        // Distance from the centre; fade the last pixel for a smooth edge.
        let d = ((x as f32 + 0.5 - r).powi(2) + (y as f32 + 0.5 - r).powi(2)).sqrt();
        let cover = (r - d + 0.5).clamp(0.0, 1.0);
        *p = slint::Rgba8Pixel { r: red, g: green, b: blue, a: (alpha as f32 * cover) as u8 };
    }
    slint::Image::from_rgba8(px)
}
