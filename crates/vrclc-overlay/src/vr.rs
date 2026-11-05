//! A small safe wrapper around the parts of OpenVR's overlay API VRC-LC uses.
//!
//! OpenVR's C API hands out "function tables" for each interface; every call goes
//! through one. Everything unsafe stays in this file.

use std::ffi::CString;
use std::ptr::NonNull;

use openvr_sys as sys;

#[derive(Debug)]
pub struct VrError(pub String);

impl std::error::Error for VrError {}

impl std::fmt::Display for VrError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn init_error(code: sys::EVRInitError) -> VrError {
    // SAFETY: returns a static C string for any error code.
    let text = unsafe { std::ffi::CStr::from_ptr(sys::VR_GetVRInitErrorAsEnglishDescription(code)) };
    VrError(text.to_string_lossy().into_owned())
}

fn check(what: &str, err: sys::EVROverlayError) -> Result<(), VrError> {
    if err == sys::EVROverlayError_VROverlayError_None { Ok(()) } else { Err(VrError(format!("{what} failed (overlay error {err})"))) }
}

/// A 3x4 row-major transform: rotation plus translation, in metres.
pub type Transform = [[f32; 4]; 3];

/// Rotation about the X axis by `deg`, then a translation.
pub fn rotate_x_then_move(deg: f32, x: f32, y: f32, z: f32) -> Transform {
    let (s, c) = deg.to_radians().sin_cos();
    [[1.0, 0.0, 0.0, x], [0.0, c, -s, y], [0.0, s, c, z]]
}

/// A connection to SteamVR as an overlay application.
pub struct Vr {
    overlay: NonNull<sys::VR_IVROverlay_FnTable>,
    system: NonNull<sys::VR_IVRSystem_FnTable>,
}

impl Vr {
    /// Connects to a running SteamVR. Fails if SteamVR isn't running.
    pub fn connect() -> Result<Vr, VrError> {
        let mut err = sys::EVRInitError_VRInitError_None;
        // SAFETY: plain FFI calls; pointers come from OpenVR and are checked for null.
        unsafe {
            sys::VR_InitInternal(&mut err, sys::EVRApplicationType_VRApplication_Overlay);
            if err != sys::EVRInitError_VRInitError_None {
                return Err(init_error(err));
            }
            let table = |version: &[u8]| -> Result<NonNull<std::ffi::c_void>, VrError> {
                let name = format!("FnTable:{}", String::from_utf8_lossy(&version[..version.len() - 1]));
                let name = CString::new(name).expect("no NUL in interface names");
                let mut e = sys::EVRInitError_VRInitError_None;
                let ptr = sys::VR_GetGenericInterface(name.as_ptr(), &mut e) as *mut std::ffi::c_void;
                if e != sys::EVRInitError_VRInitError_None {
                    return Err(init_error(e));
                }
                NonNull::new(ptr).ok_or_else(|| VrError("SteamVR returned no interface".into()))
            };
            let overlay = table(sys::IVROverlay_Version).map_err(|e| {
                sys::VR_ShutdownInternal();
                e
            })?;
            let system = table(sys::IVRSystem_Version).map_err(|e| {
                sys::VR_ShutdownInternal();
                e
            })?;
            Ok(Vr { overlay: overlay.cast(), system: system.cast() })
        }
    }

    fn ov(&self) -> &sys::VR_IVROverlay_FnTable {
        // SAFETY: valid for as long as the OpenVR session, which `self` keeps open.
        unsafe { self.overlay.as_ref() }
    }

    fn sys(&self) -> &sys::VR_IVRSystem_FnTable {
        // SAFETY: as above.
        unsafe { self.system.as_ref() }
    }

    pub fn create_overlay(&self, key: &str, name: &str) -> Result<Overlay<'_>, VrError> {
        let key = CString::new(key).expect("no NUL");
        let name = CString::new(name).expect("no NUL");
        let mut handle: sys::VROverlayHandle_t = 0;
        let f = self.ov().CreateOverlay.ok_or_else(|| VrError("CreateOverlay missing".into()))?;
        // SAFETY: OpenVR copies the strings; `handle` is written on success.
        check("CreateOverlay", unsafe { f(key.as_ptr() as *mut _, name.as_ptr() as *mut _, &mut handle) })?;
        Ok(Overlay { vr: self, handle })
    }

    /// The tracked-device index of a hand's controller, if one is connected.
    pub fn hand_device(&self, left: bool) -> Option<u32> {
        let role = if left {
            sys::ETrackedControllerRole_TrackedControllerRole_LeftHand
        } else {
            sys::ETrackedControllerRole_TrackedControllerRole_RightHand
        };
        let f = self.sys().GetTrackedDeviceIndexForControllerRole?;
        // SAFETY: plain call with an enum argument.
        let index = unsafe { f(role) };
        (index as u64 != sys::k_unTrackedDeviceIndexInvalid as u64).then_some(index)
    }

    /// Drains SteamVR's event queue. Returns true if SteamVR asked apps to quit.
    pub fn quit_requested(&self) -> bool {
        let Some(f) = self.sys().PollNextEvent else { return false };
        let mut quit = false;
        // SAFETY: `ev` is a plain C struct OpenVR fills in.
        unsafe {
            let mut ev: sys::VREvent_t = std::mem::zeroed();
            while f(&mut ev, std::mem::size_of::<sys::VREvent_t>() as u32) {
                if ev.eventType == sys::EVREventType_VREvent_Quit as u32 {
                    quit = true;
                }
            }
        }
        quit
    }
}

impl Drop for Vr {
    fn drop(&mut self) {
        // SAFETY: ends the session started in `connect`.
        unsafe { sys::VR_ShutdownInternal() };
    }
}

/// One overlay. Destroyed when dropped.
pub struct Overlay<'a> {
    vr: &'a Vr,
    handle: sys::VROverlayHandle_t,
}

impl Overlay<'_> {
    pub fn set_width(&self, metres: f32) -> Result<(), VrError> {
        let f = self.vr.ov().SetOverlayWidthInMeters.ok_or_else(|| VrError("SetOverlayWidthInMeters missing".into()))?;
        // SAFETY: plain call.
        check("SetOverlayWidthInMeters", unsafe { f(self.handle, metres) })
    }

    /// Fixes the overlay relative to a tracked device (0 is the headset).
    pub fn attach(&self, device: u32, transform: Transform) -> Result<(), VrError> {
        let f = self
            .vr
            .ov()
            .SetOverlayTransformTrackedDeviceRelative
            .ok_or_else(|| VrError("SetOverlayTransformTrackedDeviceRelative missing".into()))?;
        let mut m = sys::HmdMatrix34_t { m: transform };
        // SAFETY: OpenVR reads the matrix during the call.
        check("SetOverlayTransformTrackedDeviceRelative", unsafe { f(self.handle, device, &mut m) })
    }

    /// Replaces the overlay's picture with RGBA pixels (`width * height * 4` bytes).
    pub fn set_pixels(&self, rgba: &mut [u8], width: u32, height: u32) -> Result<(), VrError> {
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let f = self.vr.ov().SetOverlayRaw.ok_or_else(|| VrError("SetOverlayRaw missing".into()))?;
        // SAFETY: the buffer is the size OpenVR is told; it's copied during the call.
        check("SetOverlayRaw", unsafe { f(self.handle, rgba.as_mut_ptr().cast(), width, height, 4) })
    }

    pub fn show(&self, visible: bool) -> Result<(), VrError> {
        let f = if visible { self.vr.ov().ShowOverlay } else { self.vr.ov().HideOverlay };
        let f = f.ok_or_else(|| VrError("Show/HideOverlay missing".into()))?;
        // SAFETY: plain call.
        check("Show/HideOverlay", unsafe { f(self.handle) })
    }
}

impl Drop for Overlay<'_> {
    fn drop(&mut self) {
        if let Some(f) = self.vr.ov().DestroyOverlay {
            // SAFETY: the handle came from CreateOverlay and is destroyed once.
            unsafe { f(self.handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transforms() {
        let t = rotate_x_then_move(0.0, 0.1, 0.2, 0.3);
        assert_eq!(t[0][3], 0.1);
        assert_eq!(t[1][1], 1.0);
        let t = rotate_x_then_move(90.0, 0.0, 0.0, 0.0);
        assert!((t[1][2] + 1.0).abs() < 1e-6 && (t[2][1] - 1.0).abs() < 1e-6);
    }
}
