#[cfg(target_os = "windows")]
use crate::ffmpeg_ffi::{GpuPool, KINO_GPU_SLOTS};
#[cfg(target_os = "windows")]
use std::sync::Arc;
use crate::video::{VideoFrame, VideoFrameData};
use eframe::glow::{self, HasContext};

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
void main() {
    float y = (texture(u_tex_y, v_uv).r - 16.0 / 255.0) * (255.0 / 219.0);
    vec2 uv = (texture(u_tex_uv, v_uv).rg - vec2(128.0 / 255.0)) * (255.0 / 224.0);
    vec3 rgb = vec3(
        y + 1.5748 * uv.y,
        y - 0.1873 * uv.x - 0.4681 * uv.y,
        y + 1.8556 * uv.x
    );
    frag_color = vec4(clamp(rgb, 0.0, 1.0), 1.0);
}
"#;

const FRAG_RGBA_SRC: &str = r#"#version 330 core
in vec2 v_uv;
out vec4 frag_color;
uniform sampler2D u_tex_rgba;
void main() {
    frag_color = vec4(texture(u_tex_rgba, v_uv).rgb, 1.0);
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

pub fn gpu_interop_supported() -> bool {
    // Disabilitato: WGL_NV_DX_interop2 + D3D11VA VideoProcessorBlt provoca access
    // violation (0xc0000005) in nvwgf2umx.dll e freeze 4K sui driver NVIDIA.
    // Su Windows usiamo D3D11VA copy-back su NV12 (zero texture RGBA 4K extra in VRAM).
    false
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
    loc_rgba: Option<glow::UniformLocation>,
    tex_width: usize,
    tex_height: usize,
    #[cfg(target_os = "windows")]
    gpu_interop: Option<GpuInteropState>,
}

enum ActiveMode {
    None,
    Nv12,
    #[cfg(target_os = "windows")]
    Gpu(VideoFrame),
}

pub struct Nv12GlRenderer {
    gl_res: Option<GlResources>,
    pending: Option<VideoFrame>,
    active: ActiveMode,
    clear_requested: bool,
}

impl Nv12GlRenderer {
    pub fn new() -> Self {
        Self {
            gl_res: None,
            pending: None,
            active: ActiveMode::None,
            clear_requested: false,
        }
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
                VideoFrameData::GpuD3d11 { .. } => {
                    #[cfg(target_os = "windows")]
                    {
                        self.active = ActiveMode::Gpu(frame);
                    }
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
                gl.bind_vertex_array(Some(res.vao));
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
                gl.bind_vertex_array(None);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.active_texture(glow::TEXTURE0);
                gl.bind_texture(glow::TEXTURE_2D, None);
                gl.use_program(None);
            },
            #[cfg(target_os = "windows")]
            ActiveMode::Gpu(frame) => {
                if let VideoFrameData::GpuD3d11 { pool, slot, .. } = &frame.data {
                    paint_gpu_d3d11(gl, res, pool, *slot);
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
fn paint_gpu_d3d11(gl: &glow::Context, res: &mut GlResources, pool: &Arc<GpuPool>, slot: usize) {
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
        gl.bind_vertex_array(Some(res.vao));
        gl.draw_arrays(glow::TRIANGLES, 0, 3);
        gl.bind_vertex_array(None);
        gl.bind_texture(glow::TEXTURE_2D, None);
        gl.use_program(None);
        gl.flush();
        st.fns.unlock_object(st.h_dev, h_obj);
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
        let loc_rgba = gl.get_uniform_location(rgba_program, "u_tex_rgba");

        Some(GlResources {
            nv12_program,
            rgba_program,
            vao,
            tex_y,
            tex_uv,
            loc_y,
            loc_uv,
            loc_rgba,
            tex_width: 0,
            tex_height: 0,
            #[cfg(target_os = "windows")]
            gpu_interop: None,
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
