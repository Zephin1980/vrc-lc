//! What the overlay needs from a VR runtime, so the same panel and pop-ups run on SteamVR
//! (OpenVR, `vr.rs`) and on OpenXR runtimes such as Monado and WiVRn (`xr.rs`).
//!
//! Devices are numbered the OpenVR way: 0 is the headset; hands have numbers of their own
//! (`hand_device`). Poses are 3x4 matrices in the standing play space.

pub use vrclc_core::overlay_protocol::Transform;

#[derive(Debug)]
pub struct VrError(pub String);

impl std::error::Error for VrError {}

impl std::fmt::Display for VrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// Where a ray met an overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// From the overlay's top-left, 0..1.
    pub u: f32,
    pub v: f32,
    /// Metres along the ray.
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// One hand's buttons this frame.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Buttons {
    pub grab: bool,
    pub press: bool,
}

/// A connection to a VR runtime.
pub trait Backend {
    type Surface<'a>: Surface
    where
        Self: 'a;
    /// A new overlay, hidden until shown.
    fn create_overlay(&self, key: &str, name: &str) -> Result<Self::Surface<'_>, VrError>;
    /// Controller buttons and pointing are available.
    fn has_input(&self) -> bool;
    /// Both hands' buttons, [left, right]. All up if input isn't available.
    fn buttons(&self) -> [Buttons; 2];
    /// Where a hand (0 left, 1 right) points from; `None` if it has no pointing pose.
    fn aim_pose(&self, hand: usize) -> Option<Transform>;
    /// A short buzz on one hand (0 left, 1 right).
    fn buzz(&self, hand: usize);
    /// Every device's pose, by device number; `None` where not tracked.
    fn poses(&self) -> Vec<Option<Transform>>;
    /// The device number of a hand's controller, if one is tracked.
    fn hand_device(&self, left: bool) -> Option<u32>;
    /// The runtime asked apps to quit (or went away).
    fn quit_requested(&self) -> bool;
    /// Ends one pass of the main loop: shows what changed and waits a little (less when
    /// `busy`, while you point or move things).
    fn pace(&self, busy: bool) -> Result<(), VrError>;
}

/// One overlay: a flat picture placed in the room or attached to a device.
pub trait Surface {
    fn set_width(&self, metres: f32) -> Result<(), VrError>;
    /// Fixes the overlay relative to a device (0 is the headset).
    fn attach(&self, device: u32, transform: Transform) -> Result<(), VrError>;
    /// Replaces the picture with RGBA pixels (`width * height * 4` bytes, top row first).
    fn set_pixels(&self, rgba: &mut [u8], width: u32, height: u32) -> Result<(), VrError>;
    /// Where a ray (play space) hits the overlay, if it does.
    fn hit(&self, from: [f32; 3], dir: [f32; 3]) -> Option<Hit>;
    /// Places the overlay in the play space (not attached to anything).
    fn place(&self, transform: Transform) -> Result<(), VrError>;
    /// 0 (invisible) to 1 (opaque).
    fn set_alpha(&self, alpha: f32) -> Result<(), VrError>;
    /// Draw above overlays with a lower number.
    fn set_sort_order(&self, order: u32) -> Result<(), VrError>;
    fn show(&self, visible: bool) -> Result<(), VrError>;
}
