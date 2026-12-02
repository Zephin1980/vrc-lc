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

pub use vrclc_core::overlay_protocol::Transform;

/// A connection to SteamVR as an overlay application.
pub struct Vr {
    overlay: NonNull<sys::VR_IVROverlay_FnTable>,
    system: NonNull<sys::VR_IVRSystem_FnTable>,
    /// Controller input (SteamVR Input). `None` if SteamVR wouldn't give it to us.
    input: Option<NonNull<sys::VR_IVRInput_FnTable>>,
}

/// Handles for VRC-LC's input actions (see `setup_input`).
pub struct Actions {
    set: sys::VRActionSetHandle_t,
    aim: sys::VRActionHandle_t,
    grab: sys::VRActionHandle_t,
    press: sys::VRActionHandle_t,
    haptic: sys::VRActionHandle_t,
    hands: [sys::VRInputValueHandle_t; 2],
}

/// Where a ray met an overlay.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    /// From the overlay's top-left, 0..1 (OpenVR counts v from the bottom; flipped here).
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

fn input_ok(what: &str, err: sys::EVRInputError) -> Result<(), VrError> {
    if err == sys::EVRInputError_VRInputError_None { Ok(()) } else { Err(VrError(format!("{what} failed (input error {err})"))) }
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
            let input = table(sys::IVRInput_Version).ok().map(|p| p.cast());
            Ok(Vr { overlay: overlay.cast(), system: system.cast(), input })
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

    fn input(&self) -> Option<&sys::VR_IVRInput_FnTable> {
        // SAFETY: as above.
        self.input.map(|p| unsafe { p.as_ref() })
    }

    /// Registers VRC-LC's actions from the manifest at `manifest` (an absolute path).
    pub fn setup_input(&self, manifest: &std::path::Path) -> Result<Actions, VrError> {
        let input = self.input().ok_or_else(|| VrError("no SteamVR Input".into()))?;
        let c = |s: &str| CString::new(s).expect("no NUL");
        let path = c(&manifest.to_string_lossy());
        // SAFETY: OpenVR reads the strings during each call and writes the handles.
        unsafe {
            input_ok("SetActionManifestPath", input.SetActionManifestPath.ok_or_else(|| VrError("missing".into()))?(path.as_ptr() as *mut _))?;
            let mut set = 0;
            input_ok("GetActionSetHandle", input.GetActionSetHandle.ok_or_else(|| VrError("missing".into()))?(c("/actions/main").as_ptr() as *mut _, &mut set))?;
            let action = |name: &str| -> Result<u64, VrError> {
                let mut h = 0;
                input_ok("GetActionHandle", input.GetActionHandle.ok_or_else(|| VrError("missing".into()))?(c(name).as_ptr() as *mut _, &mut h))?;
                Ok(h)
            };
            let source = |name: &str| -> Result<u64, VrError> {
                let mut h = 0;
                input_ok("GetInputSourceHandle", input.GetInputSourceHandle.ok_or_else(|| VrError("missing".into()))?(c(name).as_ptr() as *mut _, &mut h))?;
                Ok(h)
            };
            Ok(Actions {
                set,
                aim: action("/actions/main/in/aim")?,
                grab: action("/actions/main/in/grab")?,
                press: action("/actions/main/in/press")?,
                haptic: action("/actions/main/out/haptic")?,
                hands: [source("/user/hand/left")?, source("/user/hand/right")?],
            })
        }
    }

    /// Both hands' buttons, [left, right]. All up if input isn't available.
    pub fn buttons(&self, actions: &Actions) -> [Buttons; 2] {
        let Some(input) = self.input() else { return [Buttons::default(); 2] };
        let (Some(update), Some(digital)) = (input.UpdateActionState, input.GetDigitalActionData) else { return [Buttons::default(); 2] };
        let mut active = sys::VRActiveActionSet_t { ulActionSet: actions.set, ulRestrictedToDevice: 0, ulSecondaryActionSet: 0, unPadding: 0, nPriority: 0 };
        // SAFETY: structs are plain C data of the sizes passed.
        unsafe {
            if update(&mut active, std::mem::size_of::<sys::VRActiveActionSet_t>() as u32, 1) != sys::EVRInputError_VRInputError_None {
                return [Buttons::default(); 2];
            }
            let state = |action: u64, hand: u64| -> bool {
                let mut d: sys::InputDigitalActionData_t = std::mem::zeroed();
                digital(action, &mut d, std::mem::size_of::<sys::InputDigitalActionData_t>() as u32, hand) == sys::EVRInputError_VRInputError_None && d.bActive && d.bState
            };
            let hand = |i: usize| Buttons { grab: state(actions.grab, actions.hands[i]), press: state(actions.press, actions.hands[i]) };
            [hand(0), hand(1)]
        }
    }

    /// Where a hand points from (its "tip" pose: the controller's nose, or the hand's aim when
    /// hand tracking), in the standing play space. `None` if that hand has no pointing pose.
    pub fn aim_pose(&self, actions: &Actions, hand: usize) -> Option<Transform> {
        let f = self.input()?.GetPoseActionDataForNextFrame?;
        // SAFETY: plain C struct of the size passed.
        unsafe {
            let mut d: sys::InputPoseActionData_t = std::mem::zeroed();
            let err = f(actions.aim, sys::ETrackingUniverseOrigin_TrackingUniverseStanding, &mut d, std::mem::size_of::<sys::InputPoseActionData_t>() as u32, actions.hands[hand]);
            (err == sys::EVRInputError_VRInputError_None && d.bActive && d.pose.bPoseIsValid).then_some(d.pose.mDeviceToAbsoluteTracking.m)
        }
    }

    /// A short buzz on one hand (0 left, 1 right).
    pub fn buzz(&self, actions: &Actions, hand: usize) {
        let Some(f) = self.input().and_then(|i| i.TriggerHapticVibrationAction) else { return };
        // SAFETY: plain call.
        unsafe { f(actions.haptic, 0.0, 0.04, 120.0, 0.4, actions.hands[hand]) };
    }

    /// Every device's pose in the standing play space; `None` where not tracked.
    pub fn poses(&self) -> Vec<Option<Transform>> {
        let n = sys::k_unMaxTrackedDeviceCount as usize;
        let Some(f) = self.sys().GetDeviceToAbsoluteTrackingPose else { return vec![None; n] };
        // SAFETY: the array has room for `n` poses.
        unsafe {
            let mut poses: Vec<sys::TrackedDevicePose_t> = vec![std::mem::zeroed(); n];
            f(sys::ETrackingUniverseOrigin_TrackingUniverseStanding, 0.0, poses.as_mut_ptr(), n as u32);
            poses.iter().map(|p| p.bPoseIsValid.then_some(p.mDeviceToAbsoluteTracking.m)).collect()
        }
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

    /// Where a ray (standing space) hits the overlay, if it does.
    pub fn hit(&self, from: [f32; 3], dir: [f32; 3]) -> Option<Hit> {
        let f = self.vr.ov().ComputeOverlayIntersection?;
        let mut params = sys::VROverlayIntersectionParams_t {
            vSource: sys::HmdVector3_t { v: from },
            vDirection: sys::HmdVector3_t { v: dir },
            eOrigin: sys::ETrackingUniverseOrigin_TrackingUniverseStanding,
        };
        let mut out = sys::VROverlayIntersectionResults_t::default();
        // SAFETY: both structs are read/written during the call.
        unsafe { f(self.handle, &mut params, &mut out) }.then_some(Hit {
            u: out.vUVs.v[0],
            v: 1.0 - out.vUVs.v[1],
            distance: out.fDistance,
            point: out.vPoint.v,
            normal: out.vNormal.v,
        })
    }

    /// Places the overlay in the standing play space (not attached to anything).
    pub fn place(&self, transform: Transform) -> Result<(), VrError> {
        let f = self.vr.ov().SetOverlayTransformAbsolute.ok_or_else(|| VrError("SetOverlayTransformAbsolute missing".into()))?;
        let mut m = sys::HmdMatrix34_t { m: transform };
        // SAFETY: OpenVR reads the matrix during the call.
        check("SetOverlayTransformAbsolute", unsafe { f(self.handle, sys::ETrackingUniverseOrigin_TrackingUniverseStanding, &mut m) })
    }

    /// 0 (invisible) to 1 (opaque).
    pub fn set_alpha(&self, alpha: f32) -> Result<(), VrError> {
        let f = self.vr.ov().SetOverlayAlpha.ok_or_else(|| VrError("SetOverlayAlpha missing".into()))?;
        // SAFETY: plain call.
        check("SetOverlayAlpha", unsafe { f(self.handle, alpha) })
    }

    /// Draw above overlays with a lower number (other apps usually use 0).
    pub fn set_sort_order(&self, order: u32) -> Result<(), VrError> {
        let f = self.vr.ov().SetOverlaySortOrder.ok_or_else(|| VrError("SetOverlaySortOrder missing".into()))?;
        // SAFETY: plain call.
        check("SetOverlaySortOrder", unsafe { f(self.handle, order) })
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
