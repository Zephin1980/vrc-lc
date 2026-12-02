//! Draws the overlay UI offscreen with Slint's software renderer.

use std::cell::RefCell;
use std::rc::Rc;

use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
use slint::platform::{Platform, PointerEventButton, WindowAdapter, WindowEvent};
use slint::{ComponentHandle, LogicalPosition, ModelRc, PhysicalSize, VecModel};

use crate::{FeedLine, OverlayView, Toggle};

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
    /// Buttons pressed by the last click ("move", "toggle:invites"…).
    actions: Rc<RefCell<Vec<String>>>,
}

/// Which wrist-panel view is showing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum View {
    #[default]
    Home,
    Settings,
    Move,
}

/// What the panel shows.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PanelState {
    pub world: String,
    pub details: String,
    pub clock: String,
    /// Oldest first.
    pub feed: Vec<(String, String)>,
    pub view: View,
    /// The settings view's switches: (key, label, on).
    pub toggles: Vec<(String, String, bool)>,
    /// Pop-up spot, as `ToastSpot::index`.
    pub spot: usize,
    pub highlight: bool,
    /// Where your other hand points, in panel pixels.
    pub cursor: Option<(f32, f32)>,
}

impl Renderer {
    pub fn new() -> Result<Self, slint::PlatformError> {
        let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
        slint::platform::set_platform(Box::new(Offscreen { window: window.clone() })).map_err(|e| slint::PlatformError::Other(format!("{e:?}")))?;
        let view = OverlayView::new()?;
        if let Some(px) = vrclc_core::brand::rgba(128) {
            let buf = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(&px, 128, 128);
            view.global::<crate::Brand>().set_logo(slint::Image::from_rgba8(buf));
        }
        view.show()?;
        let actions: Rc<RefCell<Vec<String>>> = Rc::default();
        let sink = actions.clone();
        view.on_action(move |a| sink.borrow_mut().push(a.to_string()));
        Ok(Self { window, view, actions })
    }

    pub fn panel(&self, state: &PanelState) -> Vec<u8> {
        self.prepare_panel(state);
        self.draw(PANEL)
    }

    /// Clicks the panel at a pixel position; returns the buttons that were pressed.
    pub fn click(&self, state: &PanelState, x: f32, y: f32) -> Vec<String> {
        self.prepare_panel(state);
        self.window.set_size(PhysicalSize::new(PANEL.0, PANEL.1));
        // Lay out for this size before the touch arrives.
        let _ = self.draw(PANEL);
        let position = LogicalPosition::new(x, y);
        self.window.dispatch_event(WindowEvent::PointerMoved { position });
        self.window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        self.window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
        self.window.dispatch_event(WindowEvent::PointerExited);
        std::mem::take(&mut *self.actions.borrow_mut())
    }

    fn prepare_panel(&self, state: &PanelState) {
        self.view.set_mode(0);
        self.view.set_view(match state.view {
            View::Home => 0,
            View::Settings => 1,
            View::Move => 2,
        });
        let toggles: Vec<Toggle> = state.toggles.iter().map(|(k, l, on)| Toggle { key: k.clone().into(), label: l.clone().into(), on: *on }).collect();
        self.view.set_toggles(ModelRc::new(VecModel::from(toggles)));
        self.view.set_spot(state.spot as i32);
        self.view.set_highlight(state.highlight);
        self.view.set_cursor_shown(state.cursor.is_some());
        let (cx, cy) = state.cursor.unwrap_or_default();
        self.view.set_cursor_x(cx);
        self.view.set_cursor_y(cy);
        self.view.set_world(if state.world.is_empty() { "Not in a world".into() } else { state.world.clone().into() });
        self.view.set_details(state.details.clone().into());
        self.view.set_clock(state.clock.clone().into());
        let lines: Vec<FeedLine> = state.feed.iter().map(|(t, x)| FeedLine { time: t.clone().into(), text: x.clone().into() }).collect();
        self.view.set_feed(ModelRc::new(VecModel::from(lines)));
    }

    pub fn toast(&self, title: &str, body: &str, highlight: bool) -> Vec<u8> {
        self.view.set_mode(1);
        self.view.set_highlight(highlight);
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
