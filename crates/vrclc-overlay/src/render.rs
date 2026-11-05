//! Draws the overlay UI offscreen with Slint's software renderer.

use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, WindowAdapter};
use slint::{ComponentHandle, ModelRc, PhysicalSize, VecModel};

use crate::{FeedLine, OverlayView};

pub const PANEL: (u32, u32) = (640, 480);
pub const TOAST: (u32, u32) = (720, 180);

struct Offscreen {
    window: Rc<MinimalSoftwareWindow>,
}

impl Platform for Offscreen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.window.clone())
    }
}

pub struct Renderer {
    window: Rc<MinimalSoftwareWindow>,
    view: OverlayView,
}

/// What the panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelState {
    pub world: String,
    pub details: String,
    pub clock: String,
    /// Oldest first.
    pub feed: Vec<(String, String)>,
}

impl Renderer {
    pub fn new() -> Result<Self, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen { window: window.clone() })).map_err(|e| slint::PlatformError::Other(format!("{e:?}")))?;
        let view = OverlayView::new()?;
        view.show()?;
        Ok(Self { window, view })
    }

    pub fn panel(&self, state: &PanelState) -> Vec<u8> {
        self.view.set_mode(0);
        self.view.set_world(if state.world.is_empty() { "Not in a world".into() } else { state.world.clone().into() });
        self.view.set_details(state.details.clone().into());
        self.view.set_clock(state.clock.clone().into());
        let lines: Vec<FeedLine> = state.feed.iter().map(|(t, x)| FeedLine { time: t.clone().into(), text: x.clone().into() }).collect();
        self.view.set_feed(ModelRc::new(VecModel::from(lines)));
        self.draw(PANEL)
    }

    pub fn toast(&self, title: &str, body: &str) -> Vec<u8> {
        self.view.set_mode(1);
        self.view.set_toast_title(title.into());
        self.view.set_toast_body(body.into());
        self.draw(TOAST)
    }

    /// Renders at `size` and returns straight (not premultiplied) RGBA bytes.
    fn draw(&self, (w, h): (u32, u32)) -> Vec<u8> {
        self.window.set_size(PhysicalSize::new(w, h));
        let mut buf = vec![PremultipliedRgbaColor::default(); (w * h) as usize];
        slint::platform::update_timers_and_animations();
        self.window.request_redraw();
        self.window.draw_if_needed(|r| {
            r.render(&mut buf, w as usize);
        });
        buf.iter()
            .flat_map(|p| {
                let a = p.alpha as u32;
                let un = |c: u8| if a == 0 { 0 } else { ((c as u32 * 255 + a / 2) / a).min(255) as u8 };
                [un(p.red), un(p.green), un(p.blue), p.alpha]
            })
            .collect()
    }
}

pub fn save_png(path: &std::path::Path, rgba: &[u8], (w, h): (u32, u32)) -> std::io::Result<()> {
    let file = std::fs::File::create(path)?;
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().map_err(std::io::Error::other)?;
    writer.write_image_data(rgba).map_err(std::io::Error::other)?;
    Ok(())
}
