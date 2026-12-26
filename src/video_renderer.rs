use crate::video::VideoFrame;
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

const FRAG_SRC: &str = r#"#version 330 core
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

struct GlResources {
    program: glow::Program,
    vao: glow::VertexArray,
    tex_y: glow::Texture,
    tex_uv: glow::Texture,
    loc_y: Option<glow::UniformLocation>,
    loc_uv: Option<glow::UniformLocation>,
    tex_width: usize,
    tex_height: usize,
}

pub struct Nv12GlRenderer {
    gl_res: Option<GlResources>,
    pending: Option<VideoFrame>,
    has_uploaded: bool,
    clear_requested: bool,
}

impl Nv12GlRenderer {
    pub fn new() -> Self {
        Self {
            gl_res: None,
            pending: None,
            has_uploaded: false,
            clear_requested: false,
        }
    }

    pub fn upload_frame(&mut self, frame: VideoFrame) {
        self.clear_requested = false;
        self.pending = Some(frame);
    }

    pub fn clear(&mut self) {
        self.pending = None;
        self.has_uploaded = false;
        self.clear_requested = true;
    }

    pub fn paint(&mut self, gl: &glow::Context) {
        if self.clear_requested {
            self.clear_requested = false;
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
            let y_len = frame.width * frame.height;
            let uv_w = frame.width / 2;
            let uv_h = frame.height / 2;
            let uv_len = uv_w * uv_h * 2;
            if frame.nv12.len() >= y_len + uv_len && frame.width >= 2 && frame.height >= 2 {
                let y_plane = &frame.nv12[..y_len];
                let uv_plane = &frame.nv12[y_len..y_len + uv_len];
                let resized = res.tex_width != frame.width || res.tex_height != frame.height;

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
                self.has_uploaded = true;
            }
            // `frame` viene droppato qui e restituisce subito il buffer NV12 al pool di VideoDecoder
        }

        if !self.has_uploaded {
            return;
        }

        unsafe {
            gl.use_program(Some(res.program));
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
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.pending = None;
        self.has_uploaded = false;
        if let Some(res) = self.gl_res.take() {
            unsafe {
                gl.delete_texture(res.tex_y);
                gl.delete_texture(res.tex_uv);
                gl.delete_vertex_array(res.vao);
                gl.delete_program(res.program);
            }
        }
    }
}

fn init_gl_resources(gl: &glow::Context) -> Option<GlResources> {
    unsafe {
        let vs = compile_shader(gl, glow::VERTEX_SHADER, VERT_SRC)?;
        let fs = compile_shader(gl, glow::FRAGMENT_SHADER, FRAG_SRC)?;
        let program = gl.create_program().ok()?;
        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        let linked = gl.get_program_link_status(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);
        if !linked {
            gl.delete_program(program);
            return None;
        }

        let vao = gl.create_vertex_array().ok()?;
        let tex_y = create_linear_texture(gl)?;
        let tex_uv = create_linear_texture(gl)?;
        let loc_y = gl.get_uniform_location(program, "u_tex_y");
        let loc_uv = gl.get_uniform_location(program, "u_tex_uv");

        Some(GlResources {
            program,
            vao,
            tex_y,
            tex_uv,
            loc_y,
            loc_uv,
            tex_width: 0,
            tex_height: 0,
        })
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
