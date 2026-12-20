//! The overlay on stand-alone OpenXR runtimes (Monado, which Envision runs, and WiVRn).
//!
//! OpenXR has no overlay API of its own; Monado offers one as the `XR_EXTX_overlay`
//! extension: an "overlay session" whose layers are drawn over the game's. Pictures are
//! handed over through OpenGL on an EGL context (`XR_MNDX_egl_enable`), which needs no
//! window. Each overlay is one quad layer, attached to the headset, a hand, or the room;
//! the runtime keeps attached ones in place between our frames.
//!
//! Everything unsafe stays in this file.

use std::cell::{Cell, RefCell};
use std::ffi::{CStr, c_char, c_void};
use std::time::Duration;

use openxr as xr;
use xr::sys;

use crate::backend::{Backend, Buttons, Hit, Surface, VrError};
use crate::pose::{self, Transform};

/// Why connecting failed.
#[derive(Debug)]
pub enum ConnectError {
    /// Worth trying again soon (no headset yet, the runtime still starting).
    NotReady(String),
    /// Won't work with this runtime as it's set up.
    Unsupported(String),
}

fn xr_err(what: &'static str) -> impl Fn(sys::Result) -> VrError {
    move |e| VrError(format!("{what}: {e}"))
}

// ---------------------------------------------------------------------------------------
// EGL and the few OpenGL calls used to fill swapchain images.

const EGL_NONE: i32 = 0x3038;
const EGL_RENDERABLE_TYPE: i32 = 0x3040;
const EGL_OPENGL_BIT: i32 = 0x0008;
const EGL_SURFACE_TYPE: i32 = 0x3033;
const EGL_PBUFFER_BIT: i32 = 0x0001;
const EGL_OPENGL_API: u32 = 0x30A2;
const EGL_CONTEXT_MAJOR_VERSION: i32 = 0x3098;
const EGL_CONTEXT_MINOR_VERSION: i32 = 0x30FB;
const EGL_CONTEXT_OPENGL_PROFILE_MASK: i32 = 0x30FD;
const EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT: i32 = 0x0001;
const EGL_WIDTH: i32 = 0x3057;
const EGL_HEIGHT: i32 = 0x3056;

const GL_TEXTURE_2D: u32 = 0x0DE1;
const GL_RGBA: u32 = 0x1908;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNPACK_ALIGNMENT: u32 = 0x0CF5;
const GL_RGBA8: u32 = 0x8058;
const GL_SRGB8_ALPHA8: u32 = 0x8C43;

type GetProcAddress = unsafe extern "C" fn(*const c_char) -> Option<unsafe extern "C" fn()>;

/// An OpenGL context with no window, made current on this thread.
struct Egl {
    display: *mut c_void,
    config: *mut c_void,
    context: *mut c_void,
    get_proc_address: GetProcAddress,
    bind_texture: unsafe extern "C" fn(u32, u32),
    tex_sub_image_2d: unsafe extern "C" fn(u32, i32, i32, i32, i32, i32, u32, u32, *const c_void),
    pixel_store_i: unsafe extern "C" fn(u32, i32),
    finish: unsafe extern "C" fn(),
    /// Keeps libEGL loaded.
    _lib: libloading::Library,
}

impl Egl {
    fn new() -> Result<Self, String> {
        // SAFETY: symbols are looked up by their EGL names and called with their C types;
        // the library stays loaded in `_lib`.
        unsafe {
            let lib = libloading::Library::new("libEGL.so.1").map_err(|e| format!("libEGL isn't available: {e}"))?;
            macro_rules! sym {
                ($name:literal, $ty:ty) => {
                    *lib.get::<$ty>($name).map_err(|e| format!("libEGL: {e}"))?
                };
            }
            let get_proc_address = sym!(b"eglGetProcAddress\0", GetProcAddress);
            let get_display = sym!(b"eglGetDisplay\0", unsafe extern "C" fn(*mut c_void) -> *mut c_void);
            let initialize = sym!(b"eglInitialize\0", unsafe extern "C" fn(*mut c_void, *mut i32, *mut i32) -> u32);
            let bind_api = sym!(b"eglBindAPI\0", unsafe extern "C" fn(u32) -> u32);
            let choose_config = sym!(b"eglChooseConfig\0", unsafe extern "C" fn(*mut c_void, *const i32, *mut *mut c_void, i32, *mut i32) -> u32);
            let create_context = sym!(b"eglCreateContext\0", unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *const i32) -> *mut c_void);
            let create_pbuffer = sym!(b"eglCreatePbufferSurface\0", unsafe extern "C" fn(*mut c_void, *mut c_void, *const i32) -> *mut c_void);
            let make_current = sym!(b"eglMakeCurrent\0", unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void, *mut c_void) -> u32);
            let get_error = sym!(b"eglGetError\0", unsafe extern "C" fn() -> i32);

            let display = get_display(std::ptr::null_mut());
            if display.is_null() || initialize(display, std::ptr::null_mut(), std::ptr::null_mut()) == 0 {
                return Err(format!("EGL wouldn't start (error {:#x})", get_error()));
            }
            if bind_api(EGL_OPENGL_API) == 0 {
                return Err("EGL has no OpenGL".into());
            }
            let attrs = [EGL_RENDERABLE_TYPE, EGL_OPENGL_BIT, EGL_SURFACE_TYPE, EGL_PBUFFER_BIT, EGL_NONE];
            let mut config = std::ptr::null_mut();
            let mut found = 0;
            if choose_config(display, attrs.as_ptr(), &mut config, 1, &mut found) == 0 || found == 0 {
                return Err("EGL has no OpenGL setup to offer".into());
            }
            let ctx_attrs = [
                EGL_CONTEXT_MAJOR_VERSION,
                3,
                EGL_CONTEXT_MINOR_VERSION,
                3,
                EGL_CONTEXT_OPENGL_PROFILE_MASK,
                EGL_CONTEXT_OPENGL_CORE_PROFILE_BIT,
                EGL_NONE,
            ];
            let context = create_context(display, config, std::ptr::null_mut(), ctx_attrs.as_ptr());
            if context.is_null() {
                return Err(format!("EGL wouldn't make an OpenGL context (error {:#x})", get_error()));
            }
            // No window: current without a surface if the driver allows, else on a tiny pbuffer.
            if make_current(display, std::ptr::null_mut(), std::ptr::null_mut(), context) == 0 {
                let surf = create_pbuffer(display, config, [EGL_WIDTH, 1, EGL_HEIGHT, 1, EGL_NONE].as_ptr());
                if surf.is_null() || make_current(display, surf, surf, context) == 0 {
                    return Err(format!("EGL wouldn't use the OpenGL context (error {:#x})", get_error()));
                }
            }
            let gl = |name: &CStr| get_proc_address(name.as_ptr()).ok_or_else(|| format!("OpenGL has no {name:?}"));
            Ok(Self {
                display,
                config,
                context,
                get_proc_address,
                bind_texture: std::mem::transmute::<unsafe extern "C" fn(), _>(gl(c"glBindTexture")?),
                tex_sub_image_2d: std::mem::transmute::<unsafe extern "C" fn(), _>(gl(c"glTexSubImage2D")?),
                pixel_store_i: std::mem::transmute::<unsafe extern "C" fn(), _>(gl(c"glPixelStorei")?),
                finish: std::mem::transmute::<unsafe extern "C" fn(), _>(gl(c"glFinish")?),
                _lib: lib,
            })
        }
    }

    /// Copies RGBA pixels (bottom row first, as OpenGL counts) into a texture.
    fn fill(&self, texture: u32, rgba: &[u8], width: u32, height: u32) {
        // SAFETY: the context is current on this thread; the buffer holds width * height * 4.
        unsafe {
            (self.bind_texture)(GL_TEXTURE_2D, texture);
            (self.pixel_store_i)(GL_UNPACK_ALIGNMENT, 1);
            (self.tex_sub_image_2d)(GL_TEXTURE_2D, 0, 0, 0, width as i32, height as i32, GL_RGBA, GL_UNSIGNED_BYTE, rgba.as_ptr().cast());
            (self.bind_texture)(GL_TEXTURE_2D, 0);
            // Done before the runtime reads it.
            (self.finish)();
        }
    }
}

/// Where VRC-LC's layers go among overlay apps: higher draws on top.
const PLACEMENT: u32 = 100;

/// OpenGL on EGL, in an overlay session: the session-creation side of the two extensions.
pub enum EglOverlay {}

pub struct EglBinding {
    get_proc_address: GetProcAddress,
    display: *mut c_void,
    config: *mut c_void,
    context: *mut c_void,
}

fn check(r: sys::Result) -> xr::Result<sys::Result> {
    if r.into_raw() < 0 { Err(r) } else { Ok(r) }
}

impl xr::Graphics for EglOverlay {
    type Requirements = ();
    type SessionCreateInfo = EglBinding;
    type Format = u32;
    type SwapchainImage = u32;

    fn raise_format(x: i64) -> u32 {
        x as _
    }
    fn lower_format(x: u32) -> i64 {
        x.into()
    }

    fn requirements(instance: &xr::Instance, system: xr::SystemId) -> xr::Result<()> {
        // Runtimes may insist on being asked for OpenGL's requirements before a session.
        if instance.exts().khr_opengl_enable.is_some() {
            instance.graphics_requirements::<xr::OpenGL>(system)?;
        }
        Ok(())
    }

    unsafe fn create_session(instance: &xr::Instance, system: xr::SystemId, info: &EglBinding) -> xr::Result<sys::Session> {
        let overlay = sys::SessionCreateInfoOverlayEXTX {
            ty: sys::SessionCreateInfoOverlayEXTX::TYPE,
            next: std::ptr::null(),
            create_flags: sys::OverlaySessionCreateFlagsEXTX::EMPTY,
            // Above the game's layers and other overlay apps' (WayVR uses 5, and its skybox
            // covered VRC-LC at 1); like the SteamVR overlay's sort order 100.
            session_layers_placement: PLACEMENT,
        };
        let binding = sys::GraphicsBindingEGLMNDX {
            ty: sys::GraphicsBindingEGLMNDX::TYPE,
            next: &overlay as *const _ as *const c_void,
            // SAFETY: the same C function; OpenXR's type spells the calling convention "system".
            get_proc_address: Some(unsafe { std::mem::transmute::<GetProcAddress, sys::platform::EglGetProcAddressMNDX>(info.get_proc_address) }),
            display: info.display,
            config: info.config,
            context: info.context,
        };
        let create = sys::SessionCreateInfo {
            ty: sys::SessionCreateInfo::TYPE,
            next: &binding as *const _ as *const c_void,
            create_flags: Default::default(),
            system_id: system,
        };
        let mut out = <sys::Session as sys::Handle>::NULL;
        // SAFETY: the structs above outlive the call; the handle is written on success.
        check(unsafe { (instance.fp().create_session)(instance.as_raw(), &create, &mut out) })?;
        Ok(out)
    }

    fn enumerate_swapchain_images(swapchain: &xr::Swapchain<Self>) -> xr::Result<Vec<u32>> {
        let f = swapchain.instance().fp().enumerate_swapchain_images;
        let blank = sys::SwapchainImageOpenGLKHR { ty: sys::SwapchainImageOpenGLKHR::TYPE, next: std::ptr::null_mut(), image: 0 };
        let mut n = 0;
        // SAFETY: the usual two calls: count, then fill a buffer of that many.
        unsafe {
            check(f(swapchain.as_raw(), 0, &mut n, std::ptr::null_mut()))?;
            let mut images = vec![blank; n as usize];
            check(f(swapchain.as_raw(), n, &mut n, images.as_mut_ptr().cast()))?;
            images.truncate(n as usize);
            Ok(images.into_iter().map(|i| i.image).collect())
        }
    }
}

// ---------------------------------------------------------------------------------------
// Finding the runtime.

/// The OpenXR runtime the loader will use: its manifest, found the way the loader looks.
fn active_runtime_manifest() -> Option<String> {
    if let Some(p) = std::env::var_os("XR_RUNTIME_JSON") {
        return std::fs::read_to_string(p).ok();
    }
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let config = std::env::var_os("XDG_CONFIG_HOME").map(std::path::PathBuf::from).or_else(|| home.map(|h| h.join(".config")));
    let dirs = std::env::var("XDG_CONFIG_DIRS").unwrap_or_else(|_| "/etc/xdg".into());
    config
        .into_iter()
        .chain(dirs.split(':').filter(|d| !d.is_empty()).map(std::path::PathBuf::from))
        .chain([std::path::PathBuf::from("/etc")])
        .find_map(|d| std::fs::read_to_string(d.join("openxr/1/active_runtime.json")).ok())
}

/// Whether a runtime manifest is SteamVR's (which would start SteamVR if we connected).
fn is_steamvr(manifest: &str) -> bool {
    manifest.contains("VALVE_runtime_is_steamvr") || manifest.contains("vrclient.so")
}

// ---------------------------------------------------------------------------------------
// The connection.

/// Where an overlay is: attached to a device (0 headset, 1 left hand, 2 right hand) or
/// placed in the room.
#[derive(Clone, Copy, PartialEq)]
enum Parent {
    Device(u32),
    Room,
}

struct Layer {
    visible: bool,
    width: f32,
    parent: Parent,
    transform: Transform,
    alpha: f32,
    order: u32,
    /// The last picture (top row first) and its size.
    pixels: Vec<u8>,
    size: (u32, u32),
    /// Its swapchain, the swapchain's images, and their size.
    chain: Option<(xr::Swapchain<EglOverlay>, Vec<u32>, (u32, u32))>,
}

struct Input {
    set: xr::ActionSet,
    press: xr::Action<bool>,
    grab: xr::Action<bool>,
    haptic: xr::Action<xr::Haptic>,
    hands: [xr::Path; 2],
    grips: [xr::Space; 2],
    aims: [xr::Space; 2],
    // Kept alive for the spaces made from them.
    _grip: xr::Action<xr::Posef>,
    _aim: xr::Action<xr::Posef>,
}

/// A connection to an OpenXR runtime as an overlay.
pub struct Xr {
    // Dropped in this order: layers (swapchains), spaces, session, instance, OpenGL.
    layers: RefCell<Vec<Layer>>,
    input: Input,
    stage: xr::Space,
    view: xr::Space,
    stream: RefCell<xr::FrameStream<EglOverlay>>,
    waiter: RefCell<xr::FrameWaiter>,
    session: xr::Session<EglOverlay>,
    instance: xr::Instance,
    egl: Egl,
    format: u32,
    blend: xr::EnvironmentBlendMode,
    can_tell_time: bool,
    /// The session is running (between READY and STOPPING).
    running: Cell<bool>,
    quit: Cell<bool>,
    /// The display time of the latest frame; poses are asked for at it.
    time: Cell<xr::Time>,
}

/// Interaction profiles VRC-LC suggests bindings for: (profile, press, grab).
const PROFILES: &[(&str, &str, Option<&str>)] = &[
    ("/interaction_profiles/oculus/touch_controller", "input/trigger/value", Some("input/squeeze/value")),
    ("/interaction_profiles/valve/index_controller", "input/trigger/click", Some("input/squeeze/value")),
    ("/interaction_profiles/htc/vive_controller", "input/trigger/click", Some("input/squeeze/click")),
    ("/interaction_profiles/microsoft/motion_controller", "input/trigger/value", Some("input/squeeze/click")),
    ("/interaction_profiles/khr/simple_controller", "input/select/click", None),
];

impl Xr {
    pub fn connect() -> Result<Xr, ConnectError> {
        use ConnectError::{NotReady, Unsupported};
        // Connecting through the loader to SteamVR's OpenXR would start SteamVR.
        if active_runtime_manifest().is_some_and(|m| is_steamvr(&m)) {
            return Err(Unsupported("OpenXR is set to SteamVR, not to the runtime that's running (Monado or WiVRn): make that runtime the active one".into()));
        }
        // SAFETY: loads the system's OpenXR loader, which follows the OpenXR specification.
        let entry = unsafe { xr::Entry::load(&()) }.map_err(|e| Unsupported(format!("the OpenXR loader (libopenxr_loader.so.1) isn't installed: {e}")))?;
        let available = entry.enumerate_extensions().map_err(|e| NotReady(format!("OpenXR didn't answer: {e}")))?;
        if !available.extx_overlay || !available.mndx_egl_enable {
            return Err(Unsupported("this OpenXR runtime doesn't offer overlays (XR_EXTX_overlay with XR_MNDX_egl_enable)".into()));
        }
        let mut exts = xr::ExtensionSet::default();
        exts.extx_overlay = true;
        exts.mndx_egl_enable = true;
        exts.khr_opengl_enable = available.khr_opengl_enable;
        exts.khr_convert_timespec_time = available.khr_convert_timespec_time;
        let app = xr::ApplicationInfo {
            application_name: "VRC-LC overlay",
            application_version: 1,
            engine_name: "VRC-LC",
            engine_version: 1,
            api_version: xr::Version::new(1, 0, 0),
        };
        let instance = entry.create_instance(&app, &exts, &[], &()).map_err(|e| NotReady(format!("OpenXR wouldn't start: {e}")))?;
        let runtime = instance.properties().map(|p| format!("{} {}", p.runtime_name, p.runtime_version)).unwrap_or_default();
        eprintln!("info: OpenXR runtime {runtime}");
        let system = instance.system(xr::FormFactor::HEAD_MOUNTED_DISPLAY).map_err(|e| NotReady(format!("no headset yet: {e}")))?;
        instance.graphics_requirements::<EglOverlay>(system).map_err(|e| Unsupported(format!("OpenGL requirements: {e}")))?;
        let egl = Egl::new().map_err(Unsupported)?;
        let binding = EglBinding { get_proc_address: egl.get_proc_address, display: egl.display, config: egl.config, context: egl.context };
        // SAFETY: the EGL handles are valid and the context is current on this thread, which
        // is the only one that uses the session.
        let (session, waiter, stream) =
            unsafe { instance.create_session::<EglOverlay>(system, &binding) }.map_err(|e| Unsupported(format!("OpenXR wouldn't make an overlay session: {e}")))?;

        let formats = session.enumerate_swapchain_formats().map_err(|e| Unsupported(format!("swapchain formats: {e}")))?;
        let format = [GL_SRGB8_ALPHA8, GL_RGBA8]
            .into_iter()
            .find(|f| formats.contains(f))
            .ok_or_else(|| Unsupported("no RGBA picture format to share".into()))?;
        let blend = instance
            .enumerate_environment_blend_modes(system, xr::ViewConfigurationType::PRIMARY_STEREO)
            .ok()
            .and_then(|m| m.first().copied())
            .unwrap_or(xr::EnvironmentBlendMode::OPAQUE);
        let spaces = session.enumerate_reference_spaces().unwrap_or_default();
        let room = if spaces.contains(&xr::ReferenceSpaceType::STAGE) { xr::ReferenceSpaceType::STAGE } else { xr::ReferenceSpaceType::LOCAL };
        let fail = |what: &'static str| move |e: sys::Result| Unsupported(format!("{what}: {e}"));
        let stage = session.create_reference_space(room, xr::Posef::IDENTITY).map_err(fail("room space"))?;
        let view = session.create_reference_space(xr::ReferenceSpaceType::VIEW, xr::Posef::IDENTITY).map_err(fail("headset space"))?;
        let input = Self::setup_input(&instance, &session).map_err(fail("controller input"))?;
        Ok(Xr {
            layers: RefCell::default(),
            input,
            stage,
            view,
            stream: RefCell::new(stream),
            waiter: RefCell::new(waiter),
            session,
            instance,
            egl,
            format,
            blend,
            can_tell_time: available.khr_convert_timespec_time,
            running: Cell::new(false),
            quit: Cell::new(false),
            time: Cell::new(xr::Time::from_nanos(0)),
        })
    }

    fn setup_input(instance: &xr::Instance, session: &xr::Session<EglOverlay>) -> xr::Result<Input> {
        let set = instance.create_action_set("vrclc", "VRC-LC", 0)?;
        let hands = [instance.string_to_path("/user/hand/left")?, instance.string_to_path("/user/hand/right")?];
        let press = set.create_action::<bool>("press", "Press a button", &hands)?;
        let grab = set.create_action::<bool>("grab", "Grab the panel", &hands)?;
        let grip = set.create_action::<xr::Posef>("grip", "Hand", &hands)?;
        let aim = set.create_action::<xr::Posef>("aim", "Pointer", &hands)?;
        let haptic = set.create_action::<xr::Haptic>("haptic", "Buzz", &hands)?;
        for (profile, press_at, grab_at) in PROFILES {
            let mut bindings = Vec::new();
            for side in ["left", "right"] {
                let path = |p: &str| instance.string_to_path(&format!("/user/hand/{side}/{p}"));
                bindings.push(xr::Binding::new(&press, path(press_at)?));
                if let Some(g) = grab_at {
                    bindings.push(xr::Binding::new(&grab, path(g)?));
                }
                bindings.push(xr::Binding::new(&grip, path("input/grip/pose")?));
                bindings.push(xr::Binding::new(&aim, path("input/aim/pose")?));
                bindings.push(xr::Binding::new(&haptic, path("output/haptic")?));
            }
            // A runtime may not know every profile; the others still work.
            if let Err(e) = instance.suggest_interaction_profile_bindings(instance.string_to_path(profile)?, &bindings) {
                eprintln!("info: OpenXR bindings for {profile} not taken: {e}");
            }
        }
        session.attach_action_sets(&[&set])?;
        let grips = [grip.create_space(session, hands[0], xr::Posef::IDENTITY)?, grip.create_space(session, hands[1], xr::Posef::IDENTITY)?];
        let aims = [aim.create_space(session, hands[0], xr::Posef::IDENTITY)?, aim.create_space(session, hands[1], xr::Posef::IDENTITY)?];
        Ok(Input { set, press, grab, haptic, hands, grips, aims, _grip: grip, _aim: aim })
    }

    /// The time to ask for poses at: the latest frame's, or now before the first frame.
    fn time(&self) -> xr::Time {
        let t = self.time.get();
        if t.as_nanos() == 0 && self.can_tell_time {
            return self.instance.now().unwrap_or(t);
        }
        t
    }

    fn locate(&self, space: &xr::Space) -> Option<Transform> {
        let l = space.locate(&self.stage, self.time()).ok()?;
        let valid = xr::SpaceLocationFlags::ORIENTATION_VALID | xr::SpaceLocationFlags::POSITION_VALID;
        l.location_flags.contains(valid).then(|| from_posef(l.pose))
    }

    fn space(&self, parent: Parent) -> Option<&xr::Space> {
        match parent {
            Parent::Room => Some(&self.stage),
            Parent::Device(0) => Some(&self.view),
            Parent::Device(d @ 1..=2) => Some(&self.input.grips[d as usize - 1]),
            Parent::Device(_) => None,
        }
    }

    /// Puts a layer's picture into its swapchain (made, or remade at a new size, as needed).
    fn upload(&self, layer: &mut Layer) -> Result<(), VrError> {
        let (w, h) = layer.size;
        if w == 0 || h == 0 {
            return Ok(());
        }
        if layer.chain.as_ref().is_none_or(|c| c.2 != (w, h)) {
            layer.chain = None;
            let chain = self
                .session
                .create_swapchain(&xr::SwapchainCreateInfo {
                    create_flags: xr::SwapchainCreateFlags::EMPTY,
                    usage_flags: xr::SwapchainUsageFlags::COLOR_ATTACHMENT | xr::SwapchainUsageFlags::SAMPLED | xr::SwapchainUsageFlags::TRANSFER_DST,
                    format: self.format,
                    sample_count: 1,
                    width: w,
                    height: h,
                    face_count: 1,
                    array_size: 1,
                    mip_count: 1,
                })
                .map_err(xr_err("making a swapchain"))?;
            let images = chain.enumerate_images().map_err(xr_err("swapchain images"))?;
            layer.chain = Some((chain, images, (w, h)));
        }
        let rows = gl_rows(&layer.pixels, w, h, layer.alpha);
        let (chain, images, _) = layer.chain.as_mut().expect("made above");
        let i = chain.acquire_image().map_err(xr_err("acquiring an image"))?;
        chain.wait_image(xr::Duration::INFINITE).map_err(xr_err("waiting for an image"))?;
        if let Some(&tex) = images.get(i as usize) {
            self.egl.fill(tex, &rows, w, h);
        }
        chain.release_image().map_err(xr_err("releasing an image"))?;
        Ok(())
    }
}

/// Pixels in OpenGL's order (bottom row first), with alpha scaled.
fn gl_rows(rgba: &[u8], width: u32, height: u32, alpha: f32) -> Vec<u8> {
    let stride = width as usize * 4;
    let mut out = Vec::with_capacity(rgba.len());
    for row in rgba.chunks_exact(stride).take(height as usize).rev() {
        out.extend_from_slice(row);
    }
    if alpha < 1.0 {
        for px in out.chunks_exact_mut(4) {
            px[3] = (px[3] as f32 * alpha.max(0.0)).round() as u8;
        }
    }
    out
}

fn from_posef(p: xr::Posef) -> Transform {
    let o = p.orientation;
    pose::from_quat_pos([o.x, o.y, o.z, o.w], [p.position.x, p.position.y, p.position.z])
}

fn to_posef(m: &Transform) -> xr::Posef {
    let (q, p) = pose::to_quat_pos(m);
    xr::Posef {
        orientation: xr::Quaternionf { x: q[0], y: q[1], z: q[2], w: q[3] },
        position: xr::Vector3f { x: p[0], y: p[1], z: p[2] },
    }
}

impl Backend for Xr {
    type Surface<'a> = XrOverlay<'a>;

    fn create_overlay(&self, _key: &str, _name: &str) -> Result<XrOverlay<'_>, VrError> {
        let mut layers = self.layers.borrow_mut();
        layers.push(Layer {
            visible: false,
            width: 0.2,
            parent: Parent::Room,
            transform: [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0]],
            alpha: 1.0,
            order: 0,
            pixels: Vec::new(),
            size: (0, 0),
            chain: None,
        });
        Ok(XrOverlay { xr: self, index: layers.len() - 1 })
    }

    fn has_input(&self) -> bool {
        true
    }

    fn buttons(&self) -> [Buttons; 2] {
        // Synced each frame in `pace`.
        let i = &self.input;
        let on = |a: &xr::Action<bool>, h: xr::Path| a.state(&self.session, h).is_ok_and(|s| s.is_active && s.current_state);
        let hand = |n: usize| Buttons { grab: on(&i.grab, i.hands[n]), press: on(&i.press, i.hands[n]) };
        [hand(0), hand(1)]
    }

    fn aim_pose(&self, hand: usize) -> Option<Transform> {
        self.locate(self.input.aims.get(hand)?)
    }

    fn buzz(&self, hand: usize) {
        let Some(&path) = self.input.hands.get(hand) else { return };
        let buzz = xr::HapticVibration::new().amplitude(0.4).frequency(120.0).duration(xr::Duration::from_nanos(40_000_000));
        let _ = self.input.haptic.apply_feedback(&self.session, path, &buzz);
    }

    fn poses(&self) -> Vec<Option<Transform>> {
        vec![self.locate(&self.view), self.locate(&self.input.grips[0]), self.locate(&self.input.grips[1])]
    }

    fn hand_device(&self, left: bool) -> Option<u32> {
        let d = if left { 1 } else { 2 };
        self.locate(&self.input.grips[d as usize - 1]).map(|_| d)
    }

    fn quit_requested(&self) -> bool {
        let mut buf = xr::EventDataBuffer::new();
        while let Ok(Some(event)) = self.instance.poll_event(&mut buf) {
            match event {
                xr::Event::SessionStateChanged(e) => {
                    let state = e.state();
                    eprintln!("info: OpenXR session {state:?}");
                    match state {
                        xr::SessionState::READY => match self.session.begin(xr::ViewConfigurationType::PRIMARY_STEREO) {
                            Ok(_) => self.running.set(true),
                            Err(e) => eprintln!("OpenXR session wouldn't begin: {e}"),
                        },
                        xr::SessionState::STOPPING => {
                            let _ = self.session.end();
                            self.running.set(false);
                        }
                        xr::SessionState::EXITING | xr::SessionState::LOSS_PENDING => self.quit.set(true),
                        _ => {}
                    }
                }
                xr::Event::InstanceLossPending(_) => self.quit.set(true),
                _ => {}
            }
        }
        self.quit.get()
    }

    fn pace(&self, busy: bool) -> Result<(), VrError> {
        if !self.running.get() {
            std::thread::sleep(Duration::from_millis(if busy { 11 } else { 50 }));
            return Ok(());
        }
        // Waits for the runtime's next frame, so this runs at the headset's rate.
        let state = self.waiter.borrow_mut().wait().map_err(xr_err("waiting for a frame"))?;
        self.time.set(state.predicted_display_time);
        // Input every frame: hands can't be located (so the panel can't find its wrist) until
        // their actions have been synced.
        let _ = self.session.sync_actions(&[xr::ActiveActionSet::new(&self.input.set)]);
        let mut stream = self.stream.borrow_mut();
        stream.begin().map_err(xr_err("starting a frame"))?;
        let layers = self.layers.borrow();
        let mut shown: Vec<&Layer> = if state.should_render { layers.iter().filter(|l| l.visible && l.chain.is_some()).collect() } else { Vec::new() };
        shown.sort_by_key(|l| l.order);
        let quads: Vec<xr::CompositionLayerQuad<'_, EglOverlay>> = shown
            .iter()
            .filter_map(|l| {
                let (chain, _, (w, h)) = l.chain.as_ref()?;
                let space = self.space(l.parent)?;
                Some(
                    xr::CompositionLayerQuad::new()
                        .layer_flags(xr::CompositionLayerFlags::BLEND_TEXTURE_SOURCE_ALPHA | xr::CompositionLayerFlags::UNPREMULTIPLIED_ALPHA)
                        .space(space)
                        .eye_visibility(xr::EyeVisibility::BOTH)
                        .sub_image(
                            xr::SwapchainSubImage::new()
                                .swapchain(chain)
                                .image_rect(xr::Rect2Di { offset: xr::Offset2Di { x: 0, y: 0 }, extent: xr::Extent2Di { width: *w as i32, height: *h as i32 } }),
                        )
                        .pose(to_posef(&l.transform))
                        .size(xr::Extent2Df { width: l.width, height: l.width * *h as f32 / *w as f32 }),
                )
            })
            .collect();
        let refs: Vec<&xr::CompositionLayerBase<'_, EglOverlay>> = quads.iter().map(|q| &**q).collect();
        stream.end(state.predicted_display_time, self.blend, &refs).map_err(xr_err("showing a frame"))?;
        Ok(())
    }
}

/// One overlay: a quad layer.
pub struct XrOverlay<'a> {
    xr: &'a Xr,
    index: usize,
}

impl XrOverlay<'_> {
    fn with<T>(&self, f: impl FnOnce(&mut Layer) -> T) -> T {
        f(&mut self.xr.layers.borrow_mut()[self.index])
    }
}

impl Surface for XrOverlay<'_> {
    fn set_width(&self, metres: f32) -> Result<(), VrError> {
        self.with(|l| l.width = metres);
        Ok(())
    }

    fn attach(&self, device: u32, transform: Transform) -> Result<(), VrError> {
        self.with(|l| (l.parent, l.transform) = (Parent::Device(device), transform));
        Ok(())
    }

    fn set_pixels(&self, rgba: &mut [u8], width: u32, height: u32) -> Result<(), VrError> {
        assert_eq!(rgba.len(), (width * height * 4) as usize);
        let mut layers = self.xr.layers.borrow_mut();
        let layer = &mut layers[self.index];
        layer.pixels = rgba.to_vec();
        layer.size = (width, height);
        self.xr.upload(layer)
    }

    fn hit(&self, from: [f32; 3], dir: [f32; 3]) -> Option<Hit> {
        let (parent, transform, width, (w, h)) = self.with(|l| (l.parent, l.transform, l.width, l.size));
        if w == 0 {
            return None;
        }
        let at = match parent {
            Parent::Room => transform,
            Parent::Device(d) => pose::mul(&self.xr.poses().get(d as usize).copied().flatten()?, &transform),
        };
        let (u, v, distance, point) = pose::ray_rect(&at, width, width * h as f32 / w as f32, from, dir)?;
        Some(Hit { u, v, distance, point, normal: [at[0][2], at[1][2], at[2][2]] })
    }

    fn place(&self, transform: Transform) -> Result<(), VrError> {
        self.with(|l| (l.parent, l.transform) = (Parent::Room, transform));
        Ok(())
    }

    fn set_alpha(&self, alpha: f32) -> Result<(), VrError> {
        let mut layers = self.xr.layers.borrow_mut();
        let layer = &mut layers[self.index];
        if (layer.alpha - alpha).abs() < 1e-3 {
            return Ok(());
        }
        layer.alpha = alpha;
        self.xr.upload(layer)
    }

    fn set_sort_order(&self, order: u32) -> Result<(), VrError> {
        self.with(|l| l.order = order);
        Ok(())
    }

    fn show(&self, visible: bool) -> Result<(), VrError> {
        self.with(|l| l.visible = visible);
        Ok(())
    }
}

impl Drop for XrOverlay<'_> {
    fn drop(&mut self) {
        self.with(|l| {
            l.visible = false;
            l.chain = None;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steamvr_manifests_are_recognised() {
        assert!(is_steamvr(r#"{"runtime": {"VALVE_runtime_is_steamvr": true, "library_path": "/x/vrclient.so"}}"#));
        assert!(!is_steamvr(r#"{"runtime": {"name": "Monado", "library_path": "/usr/lib/libopenxr_monado.so"}}"#));
    }

    #[test]
    fn rows_flip_for_opengl_and_alpha_scales() {
        // 1 x 2: top red, bottom blue.
        let px = [255, 0, 0, 255, 0, 0, 255, 200];
        assert_eq!(gl_rows(&px, 1, 2, 1.0), vec![0, 0, 255, 200, 255, 0, 0, 255]);
        assert_eq!(gl_rows(&px, 1, 2, 0.5), vec![0, 0, 255, 100, 255, 0, 0, 128]);
    }

    #[test]
    fn poses_survive_the_trip_through_openxr() {
        let m = pose::rotate_x_then_move(-60.0, 0.0, 0.03, 0.12);
        let back = from_posef(to_posef(&m));
        assert!(m.iter().flatten().zip(back.iter().flatten()).all(|(a, b)| (a - b).abs() < 1e-5));
    }
}
