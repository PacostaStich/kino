use crate::ffmpeg_ffi::{GpuPool, KINO_GPU_SLOTS};
use crate::video::{VideoFrame, VideoFrameData};
use eframe::glow::{self, HasContext};
use std::sync::Arc;

const VERT_SRC: &str = r#"#version 330 core
out vec2 v_uv;
void main() {
    // Fullscreen triangle senza VBO: copre NDC [-1, 1] con UV [0, 1] (Y invertita per immagini top-down)
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    v_uv = vec2((pos.x + 1.0) * 0.5, 1.0 - (pos.y + 1.0) * 0.5);
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

const FRAG_NV12_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2D u_tex_y;
uniform sampler2D u_tex_uv;
uniform int u_full_range;
uniform float u_brightness;
uniform float u_contrast;
void main() {
    float raw_y = texture(u_tex_y, v_uv).r;
    vec2 raw_uv = texture(u_tex_uv, v_uv).rg;
    float y = (u_full_range != 0) ? raw_y : (raw_y - 16.0 / 255.0) * (255.0 / 219.0);
    vec2 uv = (u_full_range != 0)
        ? (raw_uv - vec2(128.0 / 255.0))
        : (raw_uv - vec2(128.0 / 255.0)) * (255.0 / 224.0);
    vec3 rgb = vec3(
        y + 1.5748 * uv.y,
        y - 0.1873 * uv.x - 0.4681 * uv.y,
        y + 1.8556 * uv.x
    );
    rgb = (rgb - 0.5) * u_contrast + 0.5 + u_brightness;
    frag_color = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
"#;

#[cfg(target_os = "macos")]
const FRAG_NV12_RECT_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2DRect u_tex_y;
uniform sampler2DRect u_tex_uv;
uniform vec2 u_size_y;
uniform vec2 u_size_uv;
uniform int u_full_range;
uniform float u_brightness;
uniform float u_contrast;
void main() {
    float raw_y = texture(u_tex_y, v_uv * u_size_y).r;
    vec2 raw_uv = texture(u_tex_uv, v_uv * u_size_uv).rg;
    float y = (u_full_range != 0) ? raw_y : (raw_y - 16.0 / 255.0) * (255.0 / 219.0);
    vec2 uv = (u_full_range != 0)
        ? (raw_uv - vec2(128.0 / 255.0))
        : (raw_uv - vec2(128.0 / 255.0)) * (255.0 / 224.0);
    vec3 rgb = vec3(
        y + 1.5748 * uv.y,
        y - 0.1873 * uv.x - 0.4681 * uv.y,
        y + 1.8556 * uv.x
    );
    rgb = (rgb - 0.5) * u_contrast + 0.5 + u_brightness;
    frag_color = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
"#;

const FRAG_RGBA_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2D u_tex_rgba;
uniform float u_brightness;
uniform float u_contrast;
void main() {
    vec3 rgb = texture(u_tex_rgba, v_uv).rgb;
    rgb = (rgb - 0.5) * u_contrast + 0.5 + u_brightness;
    frag_color = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
"#;

#[cfg(target_os = "windows")]
mod wgl_interop {
    use core::ffi::{c_char, c_int, c_void};
    use eframe::glow;

    const WGL_ACCESS_READ_ONLY_NV: u32 = 0x0000;

    type FnOpenDevice = unsafe extern "system" fn(*mut c_void) -> *mut c_void;
    type FnCloseDevice = unsafe extern "system" fn(*mut c_void) -> c_int;
    type FnRegisterObject =
        unsafe extern "system" fn(*mut c_void, *mut c_void, u32, u32, u32) -> *mut c_void;
    type FnUnregisterObject = unsafe extern "system" fn(*mut c_void, *mut c_void) -> c_int;
    type FnLockObjects = unsafe extern "system" fn(*mut c_void, c_int, *mut *mut c_void) -> c_int;
    type FnUnlockObjects = unsafe extern "system" fn(*mut c_void, c_int, *mut *mut c_void) -> c_int;

    #[link(name = "opengl32")]
    extern "system" {
        fn wglGetProcAddress(name: *const c_char) -> *const c_void;
    }

    pub struct WglDxFns {
        open_device: FnOpenDevice,
        close_device: FnCloseDevice,
        register_object: FnRegisterObject,
        unregister_object: FnUnregisterObject,
        lock_objects: FnLockObjects,
        unlock_objects: FnUnlockObjects,
    }

    unsafe fn load_fn(name: &[u8]) -> Option<*const c_void> {
        let p = wglGetProcAddress(name.as_ptr().cast());
        let addr = p as usize;
        if addr == 0 || addr == 1 || addr == 2 || addr == 3 || addr == usize::MAX {
            None
        } else {
            Some(p)
        }
    }

    impl WglDxFns {
        pub fn load() -> Option<Self> {
            unsafe {
                Some(Self {
                    open_device: std::mem::transmute(load_fn(b"wglDXOpenDeviceNV\0")?),
                    close_device: std::mem::transmute(load_fn(b"wglDXCloseDeviceNV\0")?),
                    register_object: std::mem::transmute(load_fn(b"wglDXRegisterObjectNV\0")?),
                    unregister_object: std::mem::transmute(load_fn(b"wglDXUnregisterObjectNV\0")?),
                    lock_objects: std::mem::transmute(load_fn(b"wglDXLockObjectsNV\0")?),
                    unlock_objects: std::mem::transmute(load_fn(b"wglDXUnlockObjectsNV\0")?),
                })
            }
        }

        pub unsafe fn open_device(&self, d3d_dev: *mut c_void) -> *mut c_void {
            (self.open_device)(d3d_dev)
        }

        pub unsafe fn close_device(&self, h_dev: *mut c_void) {
            let _ = (self.close_device)(h_dev);
        }

        pub unsafe fn register_texture(
            &self,
            h_dev: *mut c_void,
            d3d_tex: *mut c_void,
            gl_tex: glow::Texture,
        ) -> *mut c_void {
            (self.register_object)(
                h_dev,
                d3d_tex,
                gl_tex.0.get(),
                glow::TEXTURE_2D,
                WGL_ACCESS_READ_ONLY_NV,
            )
        }

        pub unsafe fn unregister_object(&self, h_dev: *mut c_void, h_obj: *mut c_void) {
            let _ = (self.unregister_object)(h_dev, h_obj);
        }

        pub unsafe fn lock_object(&self, h_dev: *mut c_void, h_obj: *mut c_void) -> bool {
            let mut arr = [h_obj];
            (self.lock_objects)(h_dev, 1, arr.as_mut_ptr()) != 0
        }

        pub unsafe fn unlock_object(&self, h_dev: *mut c_void, h_obj: *mut c_void) {
            let mut arr = [h_obj];
            let _ = (self.unlock_objects)(h_dev, 1, arr.as_mut_ptr());
        }
    }

}

#[cfg(not(target_os = "windows"))]
mod wgl_interop {}

#[cfg(target_os = "macos")]
mod cgl_interop {
    use core::ffi::c_void;

    pub const GL_TEXTURE_RECTANGLE: u32 = 0x84F5;
    pub const GL_R8: u32 = 0x8229;
    pub const GL_RG8: u32 = 0x822B;
    pub const GL_R16: u32 = 0x822A;
    pub const GL_RG16: u32 = 0x822C;
    pub const GL_RED: u32 = 0x1903;
    pub const GL_RG: u32 = 0x8227;
    pub const GL_UNSIGNED_BYTE: u32 = 0x1401;
    pub const GL_UNSIGNED_SHORT: u32 = 0x1403;

    #[link(name = "OpenGL", kind = "framework")]
    extern "C" {
        fn CGLGetCurrentContext() -> *mut c_void;
        fn CGLTexImageIOSurface2D(
            ctx: *mut c_void,
            target: u32,
            internal_format: u32,
            width: i32,
            height: i32,
            format: u32,
            ty: u32,
            io_surface: *mut c_void,
            plane: u32,
        ) -> i32;
    }

    pub fn is_supported() -> bool {
        unsafe { !CGLGetCurrentContext().is_null() }
    }

    pub unsafe fn bind_iosurface_plane(
        io_surface: *mut c_void,
        plane: u32,
        internal_format: u32,
        width: i32,
        height: i32,
        format: u32,
        ty: u32,
    ) -> bool {
        let ctx = CGLGetCurrentContext();
        if ctx.is_null() || io_surface.is_null() {
            return false;
        }
        CGLTexImageIOSurface2D(
            ctx,
            GL_TEXTURE_RECTANGLE,
            internal_format,
            width,
            height,
            format,
            ty,
            io_surface,
            plane,
        ) == 0
    }
}

#[cfg(target_os = "linux")]
mod egl_interop {
    use core::ffi::{c_char, c_int, c_void, CStr};
    use eframe::glow::{self, HasContext};
    use std::sync::OnceLock;

    const RTLD_LAZY: c_int = 1;
    const RTLD_LOCAL: c_int = 0;

    const EGL_NONE: i32 = 0x3038;
    const EGL_EXTENSIONS: i32 = 0x3055;
    const EGL_HEIGHT: i32 = 0x3056;
    const EGL_WIDTH: i32 = 0x3057;
    const EGL_LINUX_DMA_BUF_EXT: u32 = 0x3270;
    const EGL_LINUX_DRM_FOURCC_EXT: i32 = 0x3271;
    const EGL_DMA_BUF_PLANE0_FD_EXT: i32 = 0x3272;
    const EGL_DMA_BUF_PLANE0_OFFSET_EXT: i32 = 0x3273;
    const EGL_DMA_BUF_PLANE0_PITCH_EXT: i32 = 0x3274;
    const EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT: i32 = 0x3443;
    const EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT: i32 = 0x3444;
    const DRM_FORMAT_MOD_INVALID: u64 = 0x00ff_ffff_ffff_ffff;

    type FnEglGetCurrentDisplay = unsafe extern "C" fn() -> *mut c_void;
    type FnEglQueryString = unsafe extern "C" fn(*mut c_void, i32) -> *const c_char;
    type FnEglGetProcAddress = unsafe extern "C" fn(*const c_char) -> *const c_void;
    type FnEglCreateImageKHR = unsafe extern "C" fn(
        *mut c_void,
        *mut c_void,
        u32,
        *mut c_void,
        *const i32,
    ) -> *mut c_void;
    type FnEglDestroyImageKHR = unsafe extern "C" fn(*mut c_void, *mut c_void) -> u32;
    type FnGlEglImageTargetTexture2DOES = unsafe extern "C" fn(u32, *mut c_void);

    #[link(name = "dl")]
    extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }

    fn egl_lib_handle() -> *mut c_void {
        static HANDLE: OnceLock<usize> = OnceLock::new();
        *HANDLE.get_or_init(|| unsafe {
            let mut h = dlopen(b"libEGL.so.1\0".as_ptr().cast(), RTLD_LAZY | RTLD_LOCAL);
            if h.is_null() {
                h = dlopen(b"libEGL.so\0".as_ptr().cast(), RTLD_LAZY | RTLD_LOCAL);
            }
            h as usize
        }) as *mut c_void
    }

    fn has_extension(exts: &str, name: &str) -> bool {
        exts.split_whitespace().any(|e| e == name)
    }

    pub struct EglFns {
        get_current_display: FnEglGetCurrentDisplay,
        create_image_khr: FnEglCreateImageKHR,
        destroy_image_khr: FnEglDestroyImageKHR,
        egl_image_target_texture_2d_oes: FnGlEglImageTargetTexture2DOES,
        has_modifiers: bool,
    }

    unsafe impl Send for EglFns {}

    impl EglFns {
        pub fn load(gl: &glow::Context) -> Option<Self> {
            if !gl.supported_extensions().contains("GL_OES_EGL_image") {
                return None;
            }
            let lib = egl_lib_handle();
            if lib.is_null() {
                return None;
            }
            unsafe {
                let p_get_dpy = dlsym(lib, b"eglGetCurrentDisplay\0".as_ptr().cast());
                let p_query = dlsym(lib, b"eglQueryString\0".as_ptr().cast());
                let p_gpa = dlsym(lib, b"eglGetProcAddress\0".as_ptr().cast());
                if p_get_dpy.is_null() || p_query.is_null() || p_gpa.is_null() {
                    return None;
                }
                let get_current_display: FnEglGetCurrentDisplay = std::mem::transmute(p_get_dpy);
                let query_string: FnEglQueryString = std::mem::transmute(p_query);
                let get_proc_address: FnEglGetProcAddress = std::mem::transmute(p_gpa);

                let dpy = get_current_display();
                if dpy.is_null() {
                    return None;
                }
                let exts_ptr = query_string(dpy, EGL_EXTENSIONS);
                if exts_ptr.is_null() {
                    return None;
                }
                let exts = CStr::from_ptr(exts_ptr).to_string_lossy();
                if !has_extension(&exts, "EGL_EXT_image_dma_buf_import") {
                    return None;
                }
                let has_modifiers =
                    has_extension(&exts, "EGL_EXT_image_dma_buf_import_modifiers");

                let p_create = get_proc_address(b"eglCreateImageKHR\0".as_ptr().cast());
                let p_destroy = get_proc_address(b"eglDestroyImageKHR\0".as_ptr().cast());
                let p_target =
                    get_proc_address(b"glEGLImageTargetTexture2DOES\0".as_ptr().cast());
                if p_create.is_null() || p_destroy.is_null() || p_target.is_null() {
                    return None;
                }

                Some(Self {
                    get_current_display,
                    create_image_khr: std::mem::transmute(p_create),
                    destroy_image_khr: std::mem::transmute(p_destroy),
                    egl_image_target_texture_2d_oes: std::mem::transmute(p_target),
                    has_modifiers,
                })
            }
        }

        pub unsafe fn current_display(&self) -> *mut c_void {
            (self.get_current_display)()
        }

        #[allow(clippy::too_many_arguments)]
        pub unsafe fn create_dmabuf_image(
            &self,
            dpy: *mut c_void,
            width: i32,
            height: i32,
            fourcc: u32,
            fd: i32,
            offset: u32,
            pitch: u32,
            modifier: u64,
        ) -> *mut c_void {
            let mut attribs = [0i32; 20];
            let mut n = 0usize;
            attribs[n] = EGL_WIDTH;
            attribs[n + 1] = width;
            n += 2;
            attribs[n] = EGL_HEIGHT;
            attribs[n + 1] = height;
            n += 2;
            attribs[n] = EGL_LINUX_DRM_FOURCC_EXT;
            attribs[n + 1] = fourcc as i32;
            n += 2;
            attribs[n] = EGL_DMA_BUF_PLANE0_FD_EXT;
            attribs[n + 1] = fd;
            n += 2;
            attribs[n] = EGL_DMA_BUF_PLANE0_OFFSET_EXT;
            attribs[n + 1] = offset as i32;
            n += 2;
            attribs[n] = EGL_DMA_BUF_PLANE0_PITCH_EXT;
            attribs[n + 1] = pitch as i32;
            n += 2;
            if self.has_modifiers && modifier != DRM_FORMAT_MOD_INVALID {
                attribs[n] = EGL_DMA_BUF_PLANE0_MODIFIER_LO_EXT;
                attribs[n + 1] = (modifier & 0xffff_ffff) as i32;
                n += 2;
                attribs[n] = EGL_DMA_BUF_PLANE0_MODIFIER_HI_EXT;
                attribs[n + 1] = (modifier >> 32) as i32;
                n += 2;
            }
            attribs[n] = EGL_NONE;

            (self.create_image_khr)(
                dpy,
                core::ptr::null_mut(),
                EGL_LINUX_DMA_BUF_EXT,
                core::ptr::null_mut(),
                attribs.as_ptr(),
            )
        }

        pub unsafe fn destroy_image(&self, dpy: *mut c_void, img: *mut c_void) {
            if !dpy.is_null() && !img.is_null() {
                let _ = (self.destroy_image_khr)(dpy, img);
            }
        }

        pub unsafe fn bind_image_to_texture_2d(&self, img: *mut c_void) {
            (self.egl_image_target_texture_2d_oes)(glow::TEXTURE_2D, img);
        }
    }
}

pub fn gpu_interop_supported(gl: &glow::Context) -> bool {
    #[cfg(target_os = "windows")]
    {
        let _ = gl;
        // Disabilitato: WGL_NV_DX_interop2 + D3D11VA VideoProcessorBlt provoca access
        // violation (0xc0000005) in nvwgf2umx.dll e freeze 4K sui driver NVIDIA.
        // Su Windows usiamo D3D11VA copy-back su NV12 (zero texture RGBA 4K extra in VRAM).
        false
    }
    #[cfg(target_os = "macos")]
    {
        let _ = gl;
        cgl_interop::is_supported()
    }
    #[cfg(target_os = "linux")]
    {
        egl_interop::EglFns::load(gl).is_some()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = gl;
        false
    }
}

#[cfg(target_os = "windows")]
struct GpuInteropState {
    pool: Arc<GpuPool>,
    fns: wgl_interop::WglDxFns,
    d3d_dev_ptr: usize,
    h_dev: *mut core::ffi::c_void,
    gl_textures: [glow::Texture; KINO_GPU_SLOTS],
    h_objs: [*mut core::ffi::c_void; KINO_GPU_SLOTS],
    d3d_tex_ptrs: [usize; KINO_GPU_SLOTS],
}

#[cfg(target_os = "windows")]
unsafe impl Send for GpuInteropState {}

#[cfg(target_os = "windows")]
impl GpuInteropState {
    fn teardown(&mut self, gl: &glow::Context) {
        unsafe {
            if !self.h_dev.is_null() {
                let _guard = self.pool.lock();
                for i in 0..KINO_GPU_SLOTS {
                    if !self.h_objs[i].is_null() {
                        self.fns.unregister_object(self.h_dev, self.h_objs[i]);
                        self.h_objs[i] = core::ptr::null_mut();
                        self.d3d_tex_ptrs[i] = 0;
                    }
                }
                self.fns.close_device(self.h_dev);
                self.h_dev = core::ptr::null_mut();
                self.d3d_dev_ptr = 0;
            }
            for tex in self.gl_textures {
                gl.delete_texture(tex);
            }
        }
    }
}

struct GlResources {
    nv12_program: glow::Program,
    rgba_program: glow::Program,
    vao: glow::VertexArray,
    tex_y: glow::Texture,
    tex_uv: glow::Texture,
    loc_y: Option<glow::UniformLocation>,
    loc_uv: Option<glow::UniformLocation>,
    loc_full_range: Option<glow::UniformLocation>,
    loc_nv12_brightness: Option<glow::UniformLocation>,
    loc_nv12_contrast: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba_brightness: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba_contrast: Option<glow::UniformLocation>,
    tex_width: usize,
    tex_height: usize,
    #[cfg(target_os = "windows")]
    gpu_interop: Option<GpuInteropState>,
    #[cfg(target_os = "macos")]
    nv12_rect_program: Option<glow::Program>,
    #[cfg(target_os = "macos")]
    loc_rect_y: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    loc_rect_uv: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    loc_rect_size_y: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    loc_rect_size_uv: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    loc_rect_full_range: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    loc_rect_brightness: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    loc_rect_contrast: Option<glow::UniformLocation>,
    #[cfg(target_os = "macos")]
    macos_tex_y: Option<glow::Texture>,
    #[cfg(target_os = "macos")]
    macos_tex_uv: Option<glow::Texture>,
    #[cfg(target_os = "linux")]
    egl_fns: Option<egl_interop::EglFns>,
    #[cfg(target_os = "linux")]
    linux_tex_y: Option<glow::Texture>,
    #[cfg(target_os = "linux")]
    linux_tex_uv: Option<glow::Texture>,
}

enum ActiveMode {
    None,
    Nv12,
    Gpu(VideoFrame),
}

pub struct Nv12GlRenderer {
    gl_res: Option<GlResources>,
    pending: Option<VideoFrame>,
    active: ActiveMode,
    clear_requested: bool,
    brightness: f32,
    contrast: f32,
}

impl Nv12GlRenderer {
    pub fn new() -> Self {
        Self {
            gl_res: None,
            pending: None,
            active: ActiveMode::None,
            clear_requested: false,
            brightness: 0.0,
            contrast: 1.0,
        }
    }

    pub fn set_image_adjust(&mut self, brightness: f32, contrast: f32) {
        self.brightness = brightness.clamp(-0.5, 0.5);
        self.contrast = contrast.clamp(0.5, 1.5);
    }

    pub fn upload_frame(&mut self, frame: VideoFrame) {
        self.clear_requested = false;
        self.pending = Some(frame);
    }

    pub fn clear(&mut self) {
        self.pending = None;
        self.clear_requested = true;
    }

    pub fn paint(&mut self, gl: &glow::Context) {
        if self.clear_requested {
            self.clear_requested = false;
            #[cfg(target_os = "windows")]
            if let Some(res) = &mut self.gl_res {
                if let Some(mut interop) = res.gpu_interop.take() {
                    interop.teardown(gl);
                }
            }
            self.active = ActiveMode::None;
            if let Some(res) = &mut self.gl_res {
                unsafe {
                    res.tex_width = 0;
                    res.tex_height = 0;
                    gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_y));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::R8 as i32,
                        1,
                        1,
                        0,
                        glow::RED,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&[0u8])),
                    );
                    gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_uv));
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        0,
                        glow::RG8 as i32,
                        1,
                        1,
                        0,
                        glow::RG,
                        glow::UNSIGNED_BYTE,
                        glow::PixelUnpackData::Slice(Some(&[128u8, 128u8])),
                    );
                    gl.bind_texture(glow::TEXTURE_2D, None);
                }
            }
            return;
        }

        if self.gl_res.is_none() {
            self.gl_res = init_gl_resources(gl);
        }
        let Some(res) = self.gl_res.as_mut() else {
            return;
        };

        if let Some(frame) = self.pending.take() {
            match &frame.data {
                VideoFrameData::Nv12 { buf, .. } => {
                    #[cfg(target_os = "windows")]
                    if let Some(mut interop) = res.gpu_interop.take() {
                        interop.teardown(gl);
                    }
                    let y_len = frame.width * frame.height;
                    let uv_w = frame.width / 2;
                    let uv_h = frame.height / 2;
                    let uv_len = uv_w * uv_h * 2;
                    if buf.len() >= y_len + uv_len && frame.width >= 2 && frame.height >= 2 {
                        let y_plane = &buf[..y_len];
                        let uv_plane = &buf[y_len..y_len + uv_len];
                        let resized =
                            res.tex_width != frame.width || res.tex_height != frame.height;

                        unsafe {
                            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);

                            gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_y));
                            if resized {
                                gl.tex_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    glow::R8 as i32,
                                    frame.width as i32,
                                    frame.height as i32,
                                    0,
                                    glow::RED,
                                    glow::UNSIGNED_BYTE,
                                    glow::PixelUnpackData::Slice(Some(y_plane)),
                                );
                            } else {
                                gl.tex_sub_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    0,
                                    0,
                                    frame.width as i32,
                                    frame.height as i32,
                                    glow::RED,
                                    glow::UNSIGNED_BYTE,
                                    glow::PixelUnpackData::Slice(Some(y_plane)),
                                );
                            }

                            gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_uv));
                            if resized {
                                gl.tex_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    glow::RG8 as i32,
                                    uv_w as i32,
                                    uv_h as i32,
                                    0,
                                    glow::RG,
                                    glow::UNSIGNED_BYTE,
                                    glow::PixelUnpackData::Slice(Some(uv_plane)),
                                );
                            } else {
                                gl.tex_sub_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    0,
                                    0,
                                    uv_w as i32,
                                    uv_h as i32,
                                    glow::RG,
                                    glow::UNSIGNED_BYTE,
                                    glow::PixelUnpackData::Slice(Some(uv_plane)),
                                );
                            }

                            gl.bind_texture(glow::TEXTURE_2D, None);
                        }

                        res.tex_width = frame.width;
                        res.tex_height = frame.height;
                        self.active = ActiveMode::Nv12;
                    }
                }
                VideoFrameData::Gpu { .. } => {
                    self.active = ActiveMode::Gpu(frame);
                }
            }
        }

        match &self.active {
            ActiveMode::None => {}
            ActiveMode::Nv12 => unsafe {
                gl.use_program(Some(res.nv12_program));
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_y));
                if let Some(loc) = &res.loc_y {
                    gl.uniform_1_i32(Some(loc), 0);
                }
                gl.active_texture(glow::TEXTURE1);
                gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_uv));
                if let Some(loc) = &res.loc_uv {
                    gl.uniform_1_i32(Some(loc), 1);
                }
                if let Some(loc) = &res.loc_full_range {
                    gl.uniform_1_i32(Some(loc), 0);
                }
                if let Some(loc) = &res.loc_nv12_brightness {
                    gl.uniform_1_f32(Some(loc), self.brightness);
                }
                if let Some(loc) = &res.loc_nv12_contrast {
                    gl.uniform_1_f32(Some(loc), self.contrast);
                }
                gl.bind_vertex_array(Some(res.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.bind_vertex_array(None);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.use_program(None);
            },
            ActiveMode::Gpu(frame) => {
                if let VideoFrameData::Gpu { pool, slot, .. } = &frame.data {
                    #[cfg(target_os = "windows")]
                    paint_gpu_d3d11(gl, res, pool, *slot, self.brightness, self.contrast);
                    #[cfg(target_os = "macos")]
                    paint_gpu_macos(gl, res, pool, *slot, self.brightness, self.contrast);
                    #[cfg(target_os = "linux")]
                    paint_gpu_linux(gl, res, pool, *slot, self.brightness, self.contrast);
                    #[cfg(not(any(
                        target_os = "windows",
                        target_os = "macos",
                        target_os = "linux"
                    )))]
                    {
                        let _ = (res, slot);
                        pool.mark_interop_failed();
                    }
                }
            }
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.pending = None;
        if let Some(mut res) = self.gl_res.take() {
            #[cfg(target_os = "windows")]
            if let Some(mut interop) = res.gpu_interop.take() {
                interop.teardown(gl);
            }
            self.active = ActiveMode::None;
            unsafe {
                #[cfg(target_os = "macos")]
                {
                    if let Some(tex) = res.macos_tex_y.take() {
                        gl.delete_texture(tex);
                    }
                    if let Some(tex) = res.macos_tex_uv.take() {
                        gl.delete_texture(tex);
                    }
                    if let Some(prog) = res.nv12_rect_program.take() {
                        gl.delete_program(prog);
                    }
                }
                #[cfg(target_os = "linux")]
                {
                    if let Some(tex) = res.linux_tex_y.take() {
                        gl.delete_texture(tex);
                    }
                    if let Some(tex) = res.linux_tex_uv.take() {
                        gl.delete_texture(tex);
                    }
                    res.egl_fns = None;
                }
                gl.delete_texture(res.tex_y);
                gl.delete_texture(res.tex_uv);
                gl.delete_vertex_array(res.vao);
                gl.delete_program(res.nv12_program);
                gl.delete_program(res.rgba_program);
            }
        } else {
            self.active = ActiveMode::None;
        }
    }
}

#[cfg(target_os = "windows")]
fn paint_gpu_d3d11(
    gl: &glow::Context,
    res: &mut GlResources,
    pool: &Arc<GpuPool>,
    slot: usize,
    brightness: f32,
    contrast: f32,
) {
    if slot >= KINO_GPU_SLOTS {
        return;
    }
    let d3d_dev = pool.d3d_device();
    let d3d_tex = pool.d3d_texture(slot);
    if d3d_dev.is_null() || d3d_tex.is_null() {
        return;
    }
    let dev_ptr = d3d_dev as usize;
    let tex_ptr = d3d_tex as usize;

    let need_reinit = match &res.gpu_interop {
        Some(st) => st.d3d_dev_ptr != dev_ptr || st.h_dev.is_null(),
        None => true,
    };
    if need_reinit {
        if let Some(mut old) = res.gpu_interop.take() {
            old.teardown(gl);
        }
        let Some(fns) = wgl_interop::WglDxFns::load() else {
            pool.mark_interop_failed();
            return;
        };
        let h_dev = {
            let _guard = pool.lock();
            unsafe { fns.open_device(d3d_dev) }
        };
        if h_dev.is_null() {
            pool.mark_interop_failed();
            return;
        }
        let mut gl_textures_opt: [Option<glow::Texture>; KINO_GPU_SLOTS] = [None; KINO_GPU_SLOTS];
        let mut created_all = true;
        for slot_tex in &mut gl_textures_opt {
            if let Some(tex) = unsafe { create_linear_texture(gl) } {
                *slot_tex = Some(tex);
            } else {
                created_all = false;
                break;
            }
        }
        if !created_all {
            for tex in gl_textures_opt.into_iter().flatten() {
                unsafe { gl.delete_texture(tex) };
            }
            let _guard = pool.lock();
            unsafe { fns.close_device(h_dev) };
            pool.mark_interop_failed();
            return;
        }
        let gl_textures = gl_textures_opt.map(|t| t.unwrap());
        res.gpu_interop = Some(GpuInteropState {
            pool: Arc::clone(pool),
            fns,
            d3d_dev_ptr: dev_ptr,
            h_dev,
            gl_textures,
            h_objs: [core::ptr::null_mut(); KINO_GPU_SLOTS],
            d3d_tex_ptrs: [0; KINO_GPU_SLOTS],
        });
    }

    let Some(st) = res.gpu_interop.as_mut() else {
        return;
    };

    if st.d3d_tex_ptrs[slot] != tex_ptr || st.h_objs[slot].is_null() {
        let _guard = st.pool.lock();
        unsafe {
            if !st.h_objs[slot].is_null() {
                st.fns.unregister_object(st.h_dev, st.h_objs[slot]);
                st.h_objs[slot] = core::ptr::null_mut();
            }
            let h_obj = st
                .fns
                .register_texture(st.h_dev, d3d_tex, st.gl_textures[slot]);
            if h_obj.is_null() {
                st.pool.mark_interop_failed();
                return;
            }
            st.h_objs[slot] = h_obj;
            st.d3d_tex_ptrs[slot] = tex_ptr;
        }
    }

    let h_obj = st.h_objs[slot];
    let gl_tex = st.gl_textures[slot];
    let _guard = st.pool.lock();
    unsafe {
        if !st.fns.lock_object(st.h_dev, h_obj) {
            st.pool.mark_interop_failed();
            return;
        }
        gl.use_program(Some(res.rgba_program));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(gl_tex));
        if let Some(loc) = &res.loc_rgba {
            gl.uniform_1_i32(Some(loc), 0);
        }
        if let Some(loc) = &res.loc_rgba_brightness {
            gl.uniform_1_f32(Some(loc), brightness);
        }
        if let Some(loc) = &res.loc_rgba_contrast {
            gl.uniform_1_f32(Some(loc), contrast);
        }
        gl.bind_vertex_array(Some(res.vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.use_program(None);
        gl.flush();
        st.fns.unlock_object(st.h_dev, h_obj);
    }
}

#[cfg(target_os = "macos")]
fn paint_gpu_macos(
    gl: &glow::Context,
    res: &mut GlResources,
    pool: &Arc<GpuPool>,
    slot: usize,
    brightness: f32,
    contrast: f32,
) {
    if slot >= KINO_GPU_SLOTS {
        return;
    }
    let (Some(prog), Some(tex_y), Some(tex_uv)) =
        (res.nv12_rect_program, res.macos_tex_y, res.macos_tex_uv)
    else {
        pool.mark_interop_failed();
        return;
    };

    let _guard = pool.lock();
    let Some(desc) = pool.macos_surface(slot) else {
        return;
    };

    let (internal_y, internal_uv, pixel_ty) = if desc.is_10bit != 0 {
        (
            cgl_interop::GL_R16,
            cgl_interop::GL_RG16,
            cgl_interop::GL_UNSIGNED_SHORT,
        )
    } else {
        (
            cgl_interop::GL_R8,
            cgl_interop::GL_RG8,
            cgl_interop::GL_UNSIGNED_BYTE,
        )
    };

    unsafe {
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, Some(tex_y));
        if !cgl_interop::bind_iosurface_plane(
            desc.iosurface,
            0,
            internal_y,
            desc.width,
            desc.height,
            cgl_interop::GL_RED,
            pixel_ty,
        ) {
            gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, None);
            pool.mark_interop_failed();
            return;
        }

        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, Some(tex_uv));
        if !cgl_interop::bind_iosurface_plane(
            desc.iosurface,
            1,
            internal_uv,
            desc.uv_width,
            desc.uv_height,
            cgl_interop::GL_RG,
            pixel_ty,
        ) {
            gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, None);
            pool.mark_interop_failed();
            return;
        }

        gl.use_program(Some(prog));
        if let Some(loc) = &res.loc_rect_y {
            gl.uniform_1_i32(Some(loc), 0);
        }
        if let Some(loc) = &res.loc_rect_uv {
            gl.uniform_1_i32(Some(loc), 1);
        }
        if let Some(loc) = &res.loc_rect_size_y {
            gl.uniform_2_f32(Some(loc), desc.width as f32, desc.height as f32);
        }
        if let Some(loc) = &res.loc_rect_size_uv {
            gl.uniform_2_f32(Some(loc), desc.uv_width as f32, desc.uv_height as f32);
        }
        if let Some(loc) = &res.loc_rect_full_range {
            gl.uniform_1_i32(Some(loc), desc.is_full_range);
        }
        if let Some(loc) = &res.loc_rect_brightness {
            gl.uniform_1_f32(Some(loc), brightness);
        }
        if let Some(loc) = &res.loc_rect_contrast {
            gl.uniform_1_f32(Some(loc), contrast);
        }
        gl.bind_vertex_array(Some(res.vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
        gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, None);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, None);
        gl.use_program(None);
        gl.flush();
    }
}

#[cfg(target_os = "linux")]
fn paint_gpu_linux(
    gl: &glow::Context,
    res: &mut GlResources,
    pool: &Arc<GpuPool>,
    slot: usize,
    brightness: f32,
    contrast: f32,
) {
    if slot >= KINO_GPU_SLOTS {
        return;
    }
    let (Some(fns), Some(tex_y), Some(tex_uv)) =
        (res.egl_fns.as_ref(), res.linux_tex_y, res.linux_tex_uv)
    else {
        pool.mark_interop_failed();
        return;
    };

    let _guard = pool.lock();
    let Some(desc) = pool.linux_dmabuf(slot) else {
        return;
    };

    unsafe {
        let dpy = fns.current_display();
        if dpy.is_null() {
            pool.mark_interop_failed();
            return;
        }

        let img_y = fns.create_dmabuf_image(
            dpy,
            desc.width,
            desc.height,
            desc.y_fourcc,
            desc.y_fd,
            desc.y_offset,
            desc.y_pitch,
            desc.y_modifier,
        );
        if img_y.is_null() {
            pool.mark_interop_failed();
            return;
        }

        let img_uv = fns.create_dmabuf_image(
            dpy,
            (desc.width / 2).max(1),
            (desc.height / 2).max(1),
            desc.uv_fourcc,
            desc.uv_fd,
            desc.uv_offset,
            desc.uv_pitch,
            desc.uv_modifier,
        );
        if img_uv.is_null() {
            fns.destroy_image(dpy, img_y);
            pool.mark_interop_failed();
            return;
        }

        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex_y));
        fns.bind_image_to_texture_2d(img_y);

        gl.active_texture(glow::TEXTURE1);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex_uv));
        fns.bind_image_to_texture_2d(img_uv);

        gl.use_program(Some(res.nv12_program));
        if let Some(loc) = &res.loc_y {
            gl.uniform_1_i32(Some(loc), 0);
        }
        if let Some(loc) = &res.loc_uv {
            gl.uniform_1_i32(Some(loc), 1);
        }
        if let Some(loc) = &res.loc_full_range {
            gl.uniform_1_i32(Some(loc), desc.is_full_range);
        }
        if let Some(loc) = &res.loc_nv12_brightness {
            gl.uniform_1_f32(Some(loc), brightness);
        }
        if let Some(loc) = &res.loc_nv12_contrast {
            gl.uniform_1_f32(Some(loc), contrast);
        }
        gl.bind_vertex_array(Some(res.vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.use_program(None);
        gl.flush();

        fns.destroy_image(dpy, img_uv);
        fns.destroy_image(dpy, img_y);
    }
}

fn init_gl_resources(gl: &glow::Context) -> Option<GlResources> {
    unsafe {
        let nv12_program = link_program(gl, VERT_SRC, FRAG_NV12_SRC)?;
        let Some(rgba_program) = link_program(gl, VERT_SRC, FRAG_RGBA_SRC) else {
            gl.delete_program(nv12_program);
            return None;
        };

        let vao = gl.create_vertex_array().ok()?;
        let tex_y = create_linear_texture(gl)?;
        let tex_uv = create_linear_texture(gl)?;
        let loc_y = gl.get_uniform_location(nv12_program, "u_tex_y");
        let loc_uv = gl.get_uniform_location(nv12_program, "u_tex_uv");
        let loc_full_range = gl.get_uniform_location(nv12_program, "u_full_range");
        let loc_nv12_brightness = gl.get_uniform_location(nv12_program, "u_brightness");
        let loc_nv12_contrast = gl.get_uniform_location(nv12_program, "u_contrast");
        let loc_rgba = gl.get_uniform_location(rgba_program, "u_tex_rgba");
        let loc_rgba_brightness = gl.get_uniform_location(rgba_program, "u_brightness");
        let loc_rgba_contrast = gl.get_uniform_location(rgba_program, "u_contrast");

        #[cfg(target_os = "macos")]
        let (
            nv12_rect_program,
            loc_rect_y,
            loc_rect_uv,
            loc_rect_size_y,
            loc_rect_size_uv,
            loc_rect_full_range,
            loc_rect_brightness,
            loc_rect_contrast,
            macos_tex_y,
            macos_tex_uv,
        ) = {
            let prog = link_program(gl, VERT_SRC, FRAG_NV12_RECT_SRC);
            let loc_ry = prog.and_then(|p| gl.get_uniform_location(p, "u_tex_y"));
            let loc_ruv = prog.and_then(|p| gl.get_uniform_location(p, "u_tex_uv"));
            let loc_sy = prog.and_then(|p| gl.get_uniform_location(p, "u_size_y"));
            let loc_suv = prog.and_then(|p| gl.get_uniform_location(p, "u_size_uv"));
            let loc_fr = prog.and_then(|p| gl.get_uniform_location(p, "u_full_range"));
            let loc_rb = prog.and_then(|p| gl.get_uniform_location(p, "u_brightness"));
            let loc_rc = prog.and_then(|p| gl.get_uniform_location(p, "u_contrast"));
            let ty = create_rect_linear_texture(gl);
            let tuv = create_rect_linear_texture(gl);
            (
                prog, loc_ry, loc_ruv, loc_sy, loc_suv, loc_fr, loc_rb, loc_rc, ty, tuv,
            )
        };

        #[cfg(target_os = "linux")]
        let (egl_fns, linux_tex_y, linux_tex_uv) = {
            let fns = egl_interop::EglFns::load(gl);
            if fns.is_some() {
                (fns, create_linear_texture(gl), create_linear_texture(gl))
            } else {
                (None, None, None)
            }
        };

        Some(GlResources {
            nv12_program,
            rgba_program,
            vao,
            tex_y,
            tex_uv,
            loc_y,
            loc_uv,
            loc_full_range,
            loc_nv12_brightness,
            loc_nv12_contrast,
            loc_rgba,
            loc_rgba_brightness,
            loc_rgba_contrast,
            tex_width: 0,
            tex_height: 0,
            #[cfg(target_os = "windows")]
            gpu_interop: None,
            #[cfg(target_os = "macos")]
            nv12_rect_program,
            #[cfg(target_os = "macos")]
            loc_rect_y,
            #[cfg(target_os = "macos")]
            loc_rect_uv,
            #[cfg(target_os = "macos")]
            loc_rect_size_y,
            #[cfg(target_os = "macos")]
            loc_rect_size_uv,
            #[cfg(target_os = "macos")]
            loc_rect_full_range,
            #[cfg(target_os = "macos")]
            loc_rect_brightness,
            #[cfg(target_os = "macos")]
            loc_rect_contrast,
            #[cfg(target_os = "macos")]
            macos_tex_y,
            #[cfg(target_os = "macos")]
            macos_tex_uv,
            #[cfg(target_os = "linux")]
            egl_fns,
            #[cfg(target_os = "linux")]
            linux_tex_y,
            #[cfg(target_os = "linux")]
            linux_tex_uv,
        })
    }
}

unsafe fn link_program(gl: &glow::Context, vert: &str, frag: &str) -> Option<glow::Program> {
    let vs = compile_shader(gl, glow::VERTEX_SHADER, vert)?;
    let Some(fs) = compile_shader(gl, glow::FRAGMENT_SHADER, frag) else {
        gl.delete_shader(vs);
        return None;
    };
    let Ok(program) = gl.create_program() else {
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        return None;
    };
    gl.attach_shader(program, vs);
    gl.attach_shader(program, fs);
    gl.link_program(program);
    let linked = gl.get_program_link_status(program);
    gl.detach_shader(program, vs);
    gl.detach_shader(program, fs);
    gl.delete_shader(vs);
    gl.delete_shader(fs);
    if linked {
        Some(program)
    } else {
        gl.delete_program(program);
        None
    }
}

unsafe fn compile_shader(
    gl: &glow::Context,
    shader_type: u32,
    source: &str,
) -> Option<glow::Shader> {
    let shader = gl.create_shader(shader_type).ok()?;
    gl.shader_source(shader, source);
    gl.compile_shader(shader);
    if gl.get_shader_compile_status(shader) {
        Some(shader)
    } else {
        gl.delete_shader(shader);
        None
    }
}

unsafe fn create_linear_texture(gl: &glow::Context) -> Option<glow::Texture> {
    let tex = gl.create_texture().ok()?;
    gl.bind_texture(glow::TEXTURE_2D, Some(tex));
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32);
    gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32);
    gl.bind_texture(glow::TEXTURE_2D, None);
    Some(tex)
}

#[cfg(target_os = "macos")]
unsafe fn create_rect_linear_texture(gl: &glow::Context) -> Option<glow::Texture> {
    let tex = gl.create_texture().ok()?;
    gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, Some(tex));
    gl.tex_parameter_i32(
        cgl_interop::GL_TEXTURE_RECTANGLE,
        glow::TEXTURE_MIN_FILTER,
        glow::LINEAR as i32,
    );
    gl.tex_parameter_i32(
        cgl_interop::GL_TEXTURE_RECTANGLE,
        glow::TEXTURE_MAG_FILTER,
        glow::LINEAR as i32,
    );
    gl.tex_parameter_i32(
        cgl_interop::GL_TEXTURE_RECTANGLE,
        glow::TEXTURE_WRAP_S,
        glow::CLAMP_TO_EDGE as i32,
    );
    gl.tex_parameter_i32(
        cgl_interop::GL_TEXTURE_RECTANGLE,
        glow::TEXTURE_WRAP_T,
        glow::CLAMP_TO_EDGE as i32,
    );
    gl.bind_texture(cgl_interop::GL_TEXTURE_RECTANGLE, None);
    Some(tex)
}
