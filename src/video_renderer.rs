#[cfg(target_os = "windows")]
use crate::ffmpeg_ffi::WinInterop;
use crate::ffmpeg_ffi::{GpuPool, KINO_GPU_SLOTS};
use crate::probe::{ColorPrimaries, ColorSpace, ColorTransfer, VideoColorInfo};
use crate::screenshot::CapturedFrame;
use crate::settings::ToneMappingMode;
use crate::video::{VideoFrame, VideoFrameData};
use eframe::glow::{self, HasContext};
use std::num::NonZeroU32;
use std::sync::mpsc::SyncSender;
use std::sync::Arc;

const SDR_WHITE_NITS: f32 = 203.0;
const PQ_M1: f32 = 0.159_301_76;
const PQ_M2: f32 = 78.84375;
const PQ_C1: f32 = 0.835_937_5;
const PQ_C2: f32 = 18.851_563;
const PQ_C3: f32 = 18.6875;

pub(crate) fn pq_oetf(l_norm: f32) -> f32 {
    if l_norm <= 1e-7 {
        return 0.0;
    }
    let lp = l_norm.powf(PQ_M1);
    let ratio = (PQ_C1 + PQ_C2 * lp) / (1.0 + PQ_C3 * lp);
    ratio.max(1e-7).powf(PQ_M2)
}

pub(crate) fn pq_eotf(e: f32) -> f32 {
    if e <= 1e-7 {
        return 0.0;
    }
    let ep = e.powf(1.0 / PQ_M2);
    let num = ep - PQ_C1;
    if num <= 1e-7 {
        return 0.0;
    }
    let den = (PQ_C2 - PQ_C3 * ep).max(1e-6);
    (num / den).powf(1.0 / PQ_M1)
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct ColorShaderUniforms {
    pub yuv_range: [f32; 4],
    pub yuv_coeffs: [f32; 4],
    pub hdr_params: [f32; 4],
    pub bt2390: [f32; 4],
    pub gamut_r: [f32; 3],
    pub gamut_g: [f32; 3],
    pub gamut_b: [f32; 3],
    pub luma_w: [f32; 4],
}

impl ColorShaderUniforms {
    pub fn from_color(color: &VideoColorInfo, tone_mapping: ToneMappingMode) -> Self {
        let yuv_range = if color.is_10bit {
            if color.is_full_range {
                [
                    0.0,
                    65535.0 / 65472.0,
                    32768.0 / 65535.0,
                    65535.0 / 65472.0,
                ]
            } else {
                [
                    4096.0 / 65535.0,
                    65535.0 / 56064.0,
                    32768.0 / 65535.0,
                    65535.0 / 57344.0,
                ]
            }
        } else if color.is_full_range {
            [0.0, 1.0, 128.0 / 255.0, 1.0]
        } else {
            [
                16.0 / 255.0,
                255.0 / 219.0,
                128.0 / 255.0,
                255.0 / 224.0,
            ]
        };

        let yuv_coeffs = match color.colorspace {
            ColorSpace::Bt601 => [1.4020, -0.344_136, -0.714_136, 1.7720],
            ColorSpace::Bt2020 => [1.4746, -0.164_553, -0.571_353, 1.8814],
            ColorSpace::Bt709 => [1.5748, -0.187_324, -0.468_124, 1.8556],
        };

        let transfer_id = match color.transfer {
            ColorTransfer::Sdr => 0.0,
            ColorTransfer::Pq => 1.0,
            ColorTransfer::Hlg => 2.0,
        };
        let peak_nits = if color.peak_nits.is_finite() && color.peak_nits > SDR_WHITE_NITS {
            color.peak_nits.min(10000.0)
        } else {
            1000.0
        };
        let hdr_params = [
            transfer_id,
            tone_mapping.to_shader_id() as f32,
            peak_nits,
            0.0,
        ];

        let e_src_max = pq_oetf(peak_nits / 10000.0).max(1e-4);
        let e_dst_max = pq_oetf(SDR_WHITE_NITS / 10000.0);
        let max_lum = (e_dst_max / e_src_max).min(1.0);
        let ks = (1.5 * max_lum - 0.5).clamp(0.0, max_lum);
        let bt2390 = [e_src_max, max_lum, ks, SDR_WHITE_NITS];

        let (gamut_r, gamut_g, gamut_b, luma_w) = match color.primaries {
            ColorPrimaries::Bt2020 => (
                [1.660_491, -0.587_641_1, -0.072_849_9],
                [-0.124_550_5, 1.132_899_9, -0.008_349_4],
                [-0.018_150_8, -0.100_578_9, 1.118_729_7],
                [0.2627, 0.6780, 0.0593, 1.0],
            ),
            ColorPrimaries::DisplayP3 => (
                [1.224_940_1, -0.224_940_1, 0.0],
                [-0.042_056_9, 1.042_056_9, 0.0],
                [-0.019_637_6, -0.078_636_1, 1.098_273_7],
                [0.228_97, 0.691_74, 0.079_29, 1.0],
            ),
            ColorPrimaries::Bt709 | ColorPrimaries::Bt601 => (
                [1.0, 0.0, 0.0],
                [0.0, 1.0, 0.0],
                [0.0, 0.0, 1.0],
                [0.2126, 0.7152, 0.0722, 0.0],
            ),
        };

        Self {
            yuv_range,
            yuv_coeffs,
            hdr_params,
            bt2390,
            gamut_r,
            gamut_g,
            gamut_b,
            luma_w,
        }
    }
}

/// CPU reference implementation matching the GLSL/HLSL HDR-to-SDR shader pipeline.
/// Used for Frosted Glass backdrop generation and color-science unit tests.
pub fn yuv_sample_to_srgb(
    raw_y: f32,
    raw_u: f32,
    raw_v: f32,
    color: &VideoColorInfo,
    tone_mapping: ToneMappingMode,
) -> [f32; 3] {
    let u = ColorShaderUniforms::from_color(color, tone_mapping);
    let y = (raw_y - u.yuv_range[0]) * u.yuv_range[1];
    let cb = (raw_u - u.yuv_range[2]) * u.yuv_range[3];
    let cr = (raw_v - u.yuv_range[2]) * u.yuv_range[3];
    let rgb = [
        (y + u.yuv_coeffs[0] * cr).clamp(0.0, 1.0),
        (y + u.yuv_coeffs[1] * cb + u.yuv_coeffs[2] * cr).clamp(0.0, 1.0),
        (y + u.yuv_coeffs[3] * cb).clamp(0.0, 1.0),
    ];

    let transfer = u.hdr_params[0];
    let tone_map = u.hdr_params[1];
    if transfer < 0.5 && u.luma_w[3] < 0.5 {
        return rgb;
    }

    let srgb_to_lin = |c: f32| -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c < 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    };
    let lin_to_srgb = |c: f32| -> f32 {
        let c = c.clamp(0.0, 1.0);
        if c < 0.003_130_8 {
            c * 12.92
        } else {
            1.055 * c.powf(1.0 / 2.4) - 0.055
        }
    };
    let map_gamut = |lin: [f32; 3]| -> [f32; 3] {
        let mut m = if u.luma_w[3] >= 0.5 {
            [
                lin[0] * u.gamut_r[0] + lin[1] * u.gamut_r[1] + lin[2] * u.gamut_r[2],
                lin[0] * u.gamut_g[0] + lin[1] * u.gamut_g[1] + lin[2] * u.gamut_g[2],
                lin[0] * u.gamut_b[0] + lin[1] * u.gamut_b[1] + lin[2] * u.gamut_b[2],
            ]
        } else {
            lin
        };
        let luma = (m[0] * 0.2126 + m[1] * 0.7152 + m[2] * 0.0722).clamp(0.0, 1.0);
        let min_c = m[0].min(m[1]).min(m[2]);
        if min_c < 0.0 {
            let t = (luma / (luma - min_c).max(1e-5)).clamp(0.0, 1.0);
            for ch in &mut m {
                *ch = luma + (*ch - luma) * t;
            }
        }
        let max_c = m[0].max(m[1]).max(m[2]);
        if max_c > 1.0 {
            let t = ((1.0 - luma) / (max_c - luma).max(1e-5)).clamp(0.0, 1.0);
            for ch in &mut m {
                *ch = luma + (*ch - luma) * t;
            }
        }
        [m[0].clamp(0.0, 1.0), m[1].clamp(0.0, 1.0), m[2].clamp(0.0, 1.0)]
    };

    if transfer < 0.5 {
        let lin = map_gamut([srgb_to_lin(rgb[0]), srgb_to_lin(rgb[1]), srgb_to_lin(rgb[2])]);
        return [lin_to_srgb(lin[0]), lin_to_srgb(lin[1]), lin_to_srgb(lin[2])];
    }

    if tone_map < 0.5 {
        return rgb;
    }

    let lw = [u.luma_w[0], u.luma_w[1], u.luma_w[2]];
    let rgb_nits = if transfer < 1.5 {
        [
            pq_eotf(rgb[0]) * 10000.0,
            pq_eotf(rgb[1]) * 10000.0,
            pq_eotf(rgb[2]) * 10000.0,
        ]
    } else {
        let hlg_inv = |v: f32| -> f32 {
            let v = v.clamp(0.0, 1.0);
            if v <= 0.5 {
                (v * v) / 3.0
            } else {
                (((v - 0.559_910_73) / 0.178_832_77).exp() + 0.284_668_92) / 12.0
            }
        };
        let s = [hlg_inv(rgb[0]), hlg_inv(rgb[1]), hlg_inv(rgb[2])];
        let ys = (s[0] * lw[0] + s[1] * lw[1] + s[2] * lw[2]).max(1e-6);
        let gain = ys.powf(0.2) * 1000.0;
        [s[0] * gain, s[1] * gain, s[2] * gain]
    };

    let sdr_white = u.bt2390[3];
    let sdr_lin = if tone_map < 1.5 {
        let y_nits = (rgb_nits[0] * lw[0] + rgb_nits[1] * lw[1] + rgb_nits[2] * lw[2]).max(0.0);
        if y_nits <= 1e-5 {
            [0.0, 0.0, 0.0]
        } else {
            let e_src_max = u.bt2390[0];
            let max_lum = u.bt2390[1];
            let ks = u.bt2390[2];
            let e1 = (pq_oetf(y_nits / 10000.0) / e_src_max).clamp(0.0, 1.0);
            let e2 = if e1 < ks {
                e1
            } else {
                let denom = (1.0 - ks).max(1e-5);
                let t = ((e1 - ks) / denom).clamp(0.0, 1.0);
                let t2 = t * t;
                let t3 = t2 * t;
                (2.0 * t3 - 3.0 * t2 + 1.0) * ks
                    + (t3 - 2.0 * t2 + t) * denom
                    + (-2.0 * t3 + 3.0 * t2) * max_lum
            };
            let y_mapped = pq_eotf(e2 * e_src_max) * 10000.0;
            let scale = (y_mapped / y_nits) / sdr_white;
            [rgb_nits[0] * scale, rgb_nits[1] * scale, rgb_nits[2] * scale]
        }
    } else if tone_map < 2.5 {
        let aces = |v: f32| -> f32 {
            let x = v.max(0.0) * (0.75 / sdr_white);
            let num = x * (2.51 * x + 0.03);
            let den = (x * (2.43 * x + 0.59) + 0.14).max(1e-5);
            (num / den).clamp(0.0, 1.0)
        };
        [aces(rgb_nits[0]), aces(rgb_nits[1]), aces(rgb_nits[2])]
    } else {
        let y_nits = (rgb_nits[0] * lw[0] + rgb_nits[1] * lw[1] + rgb_nits[2] * lw[2]).max(0.0);
        if y_nits <= 1e-5 {
            [0.0, 0.0, 0.0]
        } else {
            let l = y_nits / sdr_white;
            let lw_peak = (u.hdr_params[2] / sdr_white).max(1.05);
            let l_mapped = (l * (1.0 + l / (lw_peak * lw_peak))) / (1.0 + l);
            let scale = (l_mapped / l) / sdr_white;
            [rgb_nits[0] * scale, rgb_nits[1] * scale, rgb_nits[2] * scale]
        }
    };

    let lin = map_gamut(sdr_lin);
    [lin_to_srgb(lin[0]), lin_to_srgb(lin[1]), lin_to_srgb(lin[2])]
}

const VERT_SRC: &str = r#"#version 330 core
uniform vec4 u_uv_rect;
out vec2 v_uv;
void main() {
    // Fullscreen triangle senza VBO: copre NDC [-1, 1] con UV mappate in u_uv_rect (Y invertita per immagini top-down)
    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
    vec2 t = vec2((pos.x + 1.0) * 0.5, 1.0 - (pos.y + 1.0) * 0.5);
    v_uv = mix(u_uv_rect.xy, u_uv_rect.zw, t);
    gl_Position = vec4(pos, 0.0, 1.0);
}
"#;

macro_rules! frag_yuv_shader {
    ($sampler_decls:literal, $sample_code:literal) => {
        concat!(
            "#version 330 core\n",
            "in vec2 v_uv;\n",
            "out vec4 frag_color;\n",
            $sampler_decls,
            "uniform vec4 u_yuv_range;\n",
            "uniform vec4 u_yuv_coeffs;\n",
            "uniform vec4 u_hdr_params;\n",
            "uniform vec4 u_bt2390;\n",
            "uniform vec3 u_gamut_r;\n",
            "uniform vec3 u_gamut_g;\n",
            "uniform vec3 u_gamut_b;\n",
            "uniform vec4 u_luma_w;\n",
            "uniform float u_brightness;\n",
            "uniform float u_contrast;\n",
            "const float PQ_M1 = 0.1593017578125;\n",
            "const float PQ_M2 = 78.84375;\n",
            "const float PQ_C1 = 0.8359375;\n",
            "const float PQ_C2 = 18.8515625;\n",
            "const float PQ_C3 = 18.6875;\n",
            "const float HLG_A = 0.17883277;\n",
            "const float HLG_B = 0.28466892;\n",
            "const float HLG_C = 0.55991073;\n",
            "float pq_oetf(float l_norm) {\n",
            "    if (l_norm <= 1e-7) return 0.0;\n",
            "    float lp = pow(max(l_norm, 1e-7), PQ_M1);\n",
            "    float ratio = (PQ_C1 + PQ_C2 * lp) / (1.0 + PQ_C3 * lp);\n",
            "    return pow(max(ratio, 1e-7), PQ_M2);\n",
            "}\n",
            "float pq_eotf(float e) {\n",
            "    if (e <= 1e-7) return 0.0;\n",
            "    float ep = pow(max(e, 1e-7), 1.0 / PQ_M2);\n",
            "    float num = max(ep - PQ_C1, 0.0);\n",
            "    if (num <= 1e-7) return 0.0;\n",
            "    float den = max(PQ_C2 - PQ_C3 * ep, 1e-6);\n",
            "    return pow(max(num / den, 1e-7), 1.0 / PQ_M1);\n",
            "}\n",
            "float hlg_inv_oetf(float v) {\n",
            "    v = clamp(v, 0.0, 1.0);\n",
            "    if (v <= 0.5) return (v * v) / 3.0;\n",
            "    return (exp((v - HLG_C) / HLG_A) + HLG_B) / 12.0;\n",
            "}\n",
            "vec3 srgb_to_linear(vec3 c) {\n",
            "    c = clamp(c, 0.0, 1.0);\n",
            "    vec3 lo = c / 12.92;\n",
            "    vec3 hi = pow(max((c + 0.055) / 1.055, vec3(1e-6)), vec3(2.4));\n",
            "    return mix(lo, hi, step(vec3(0.04045), c));\n",
            "}\n",
            "vec3 linear_to_srgb(vec3 c) {\n",
            "    c = clamp(c, 0.0, 1.0);\n",
            "    vec3 lo = c * 12.92;\n",
            "    vec3 hi = 1.055 * pow(max(c, vec3(0.0031308)), vec3(1.0 / 2.4)) - 0.055;\n",
            "    return mix(lo, hi, step(vec3(0.0031308), c));\n",
            "}\n",
            "vec3 map_gamut_to_709(vec3 rgb_lin) {\n",
            "    vec3 m = rgb_lin;\n",
            "    if (u_luma_w.w >= 0.5) {\n",
            "        m = vec3(dot(rgb_lin, u_gamut_r), dot(rgb_lin, u_gamut_g), dot(rgb_lin, u_gamut_b));\n",
            "    }\n",
            "    float luma = clamp(dot(m, vec3(0.2126, 0.7152, 0.0722)), 0.0, 1.0);\n",
            "    float min_c = min(m.r, min(m.g, m.b));\n",
            "    if (min_c < 0.0) {\n",
            "        float t = clamp(luma / max(luma - min_c, 1e-5), 0.0, 1.0);\n",
            "        m = mix(vec3(luma), m, t);\n",
            "    }\n",
            "    float max_c = max(m.r, max(m.g, m.b));\n",
            "    if (max_c > 1.0) {\n",
            "        float t = clamp((1.0 - luma) / max(max_c - luma, 1e-5), 0.0, 1.0);\n",
            "        m = mix(vec3(luma), m, t);\n",
            "    }\n",
            "    return clamp(m, 0.0, 1.0);\n",
            "}\n",
            "vec3 apply_hdr_pipeline(vec3 rgb) {\n",
            "    float transfer = u_hdr_params.x;\n",
            "    float tone_map = u_hdr_params.y;\n",
            "    if (transfer < 0.5 && u_luma_w.w < 0.5) return rgb;\n",
            "    if (transfer < 0.5) return linear_to_srgb(map_gamut_to_709(srgb_to_linear(rgb)));\n",
            "    if (tone_map < 0.5) return rgb;\n",
            "    vec3 lw = u_luma_w.xyz;\n",
            "    vec3 rgb_nits;\n",
            "    if (transfer < 1.5) {\n",
            "        rgb_nits = vec3(pq_eotf(rgb.r), pq_eotf(rgb.g), pq_eotf(rgb.b)) * 10000.0;\n",
            "    } else {\n",
            "        vec3 scene = vec3(hlg_inv_oetf(rgb.r), hlg_inv_oetf(rgb.g), hlg_inv_oetf(rgb.b));\n",
            "        float ys = max(dot(scene, lw), 1e-6);\n",
            "        rgb_nits = scene * (pow(ys, 0.2) * 1000.0);\n",
            "    }\n",
            "    float sdr_white = max(u_bt2390.w, 1.0);\n",
            "    vec3 sdr_lin;\n",
            "    if (tone_map < 1.5) {\n",
            "        float y_nits = max(dot(rgb_nits, lw), 0.0);\n",
            "        if (y_nits <= 1e-5) {\n",
            "            sdr_lin = vec3(0.0);\n",
            "        } else {\n",
            "            float e_src_max = max(u_bt2390.x, 1e-4);\n",
            "            float max_lum = u_bt2390.y;\n",
            "            float ks = u_bt2390.z;\n",
            "            float e1 = clamp(pq_oetf(y_nits / 10000.0) / e_src_max, 0.0, 1.0);\n",
            "            float e2 = e1;\n",
            "            if (e1 >= ks) {\n",
            "                float denom = max(1.0 - ks, 1e-5);\n",
            "                float t = clamp((e1 - ks) / denom, 0.0, 1.0);\n",
            "                float t2 = t * t;\n",
            "                float t3 = t2 * t;\n",
            "                e2 = (2.0 * t3 - 3.0 * t2 + 1.0) * ks\n",
            "                   + (t3 - 2.0 * t2 + t) * denom\n",
            "                   + (-2.0 * t3 + 3.0 * t2) * max_lum;\n",
            "            }\n",
            "            float y_mapped = pq_eotf(e2 * e_src_max) * 10000.0;\n",
            "            sdr_lin = (rgb_nits * (y_mapped / max(y_nits, 1e-5))) / sdr_white;\n",
            "        }\n",
            "    } else if (tone_map < 2.5) {\n",
            "        vec3 x = max(rgb_nits, vec3(0.0)) * (0.75 / sdr_white);\n",
            "        sdr_lin = clamp((x * (2.51 * x + 0.03)) / max(x * (2.43 * x + 0.59) + 0.14, vec3(1e-5)), 0.0, 1.0);\n",
            "    } else {\n",
            "        float y_nits = max(dot(rgb_nits, lw), 0.0);\n",
            "        if (y_nits <= 1e-5) {\n",
            "            sdr_lin = vec3(0.0);\n",
            "        } else {\n",
            "            float l = y_nits / sdr_white;\n",
            "            float l_white = max(u_hdr_params.z / sdr_white, 1.05);\n",
            "            float l_mapped = (l * (1.0 + l / (l_white * l_white))) / (1.0 + l);\n",
            "            sdr_lin = (rgb_nits * (l_mapped / max(l, 1e-5))) / sdr_white;\n",
            "        }\n",
            "    }\n",
            "    return linear_to_srgb(map_gamut_to_709(sdr_lin));\n",
            "}\n",
            "void main() {\n",
            $sample_code,
            "    float y = (raw_y - u_yuv_range.x) * u_yuv_range.y;\n",
            "    vec2 uv = (raw_uv - u_yuv_range.z) * u_yuv_range.w;\n",
            "    vec3 rgb = clamp(vec3(\n",
            "        y + u_yuv_coeffs.x * uv.y,\n",
            "        y + u_yuv_coeffs.y * uv.x + u_yuv_coeffs.z * uv.y,\n",
            "        y + u_yuv_coeffs.w * uv.x\n",
            "    ), 0.0, 1.0);\n",
            "    rgb = apply_hdr_pipeline(rgb);\n",
            "    rgb = (rgb - 0.5) * u_contrast + 0.5 + u_brightness;\n",
            "    frag_color = vec4(clamp(rgb, 0.0, 1.0), 1.0);\n",
            "}\n"
        )
    };
}

const FRAG_NV12_SRC: &str = frag_yuv_shader!(
    "uniform sampler2D u_tex_y;\nuniform sampler2D u_tex_uv;\n",
    "    float raw_y = texture(u_tex_y, v_uv).r;\n    vec2 raw_uv = texture(u_tex_uv, v_uv).rg;\n"
);

#[cfg(target_os = "macos")]
const FRAG_NV12_RECT_SRC: &str = frag_yuv_shader!(
    "uniform sampler2DRect u_tex_y;\nuniform sampler2DRect u_tex_uv;\nuniform vec2 u_size_y;\nuniform vec2 u_size_uv;\n",
    "    float raw_y = texture(u_tex_y, v_uv * u_size_y).r;\n    vec2 raw_uv = texture(u_tex_uv, v_uv * u_size_uv).rg;\n"
);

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
        wgl_interop::WglDxFns::load().is_some()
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
    interop: WinInterop,
    fns: wgl_interop::WglDxFns,
    adapter_luid: i64,
    h_dev: *mut core::ffi::c_void,
    gl_tex: Option<glow::Texture>,
    h_obj: *mut core::ffi::c_void,
    tex_params_set: bool,
}

#[cfg(target_os = "windows")]
unsafe impl Send for GpuInteropState {}

#[cfg(target_os = "windows")]
impl GpuInteropState {
    fn release_slots(&mut self) {
        self.interop.release_slots();
    }

    fn unregister_output(&mut self, gl: &glow::Context) {
        unsafe {
            if !self.h_dev.is_null() && !self.h_obj.is_null() {
                self.fns.unregister_object(self.h_dev, self.h_obj);
                self.h_obj = core::ptr::null_mut();
            }
            if let Some(tex) = self.gl_tex.take() {
                gl.delete_texture(tex);
            }
            self.tex_params_set = false;
        }
    }

    fn teardown(&mut self, gl: &glow::Context) {
        self.unregister_output(gl);
        self.interop.release_slots();
        unsafe {
            if !self.h_dev.is_null() {
                self.fns.close_device(self.h_dev);
                self.h_dev = core::ptr::null_mut();
            }
        }
    }
}

struct YuvColorUniformLocs {
    yuv_range: Option<glow::UniformLocation>,
    yuv_coeffs: Option<glow::UniformLocation>,
    hdr_params: Option<glow::UniformLocation>,
    bt2390: Option<glow::UniformLocation>,
    gamut_r: Option<glow::UniformLocation>,
    gamut_g: Option<glow::UniformLocation>,
    gamut_b: Option<glow::UniformLocation>,
    luma_w: Option<glow::UniformLocation>,
}

impl YuvColorUniformLocs {
    unsafe fn query(gl: &glow::Context, program: glow::Program) -> Self {
        Self {
            yuv_range: gl.get_uniform_location(program, "u_yuv_range"),
            yuv_coeffs: gl.get_uniform_location(program, "u_yuv_coeffs"),
            hdr_params: gl.get_uniform_location(program, "u_hdr_params"),
            bt2390: gl.get_uniform_location(program, "u_bt2390"),
            gamut_r: gl.get_uniform_location(program, "u_gamut_r"),
            gamut_g: gl.get_uniform_location(program, "u_gamut_g"),
            gamut_b: gl.get_uniform_location(program, "u_gamut_b"),
            luma_w: gl.get_uniform_location(program, "u_luma_w"),
        }
    }

    unsafe fn apply(&self, gl: &glow::Context, u: &ColorShaderUniforms) {
        if let Some(loc) = &self.yuv_range {
            gl.uniform_4_f32_slice(Some(loc), &u.yuv_range);
        }
        if let Some(loc) = &self.yuv_coeffs {
            gl.uniform_4_f32_slice(Some(loc), &u.yuv_coeffs);
        }
        if let Some(loc) = &self.hdr_params {
            gl.uniform_4_f32_slice(Some(loc), &u.hdr_params);
        }
        if let Some(loc) = &self.bt2390 {
            gl.uniform_4_f32_slice(Some(loc), &u.bt2390);
        }
        if let Some(loc) = &self.gamut_r {
            gl.uniform_3_f32_slice(Some(loc), &u.gamut_r);
        }
        if let Some(loc) = &self.gamut_g {
            gl.uniform_3_f32_slice(Some(loc), &u.gamut_g);
        }
        if let Some(loc) = &self.gamut_b {
            gl.uniform_3_f32_slice(Some(loc), &u.gamut_b);
        }
        if let Some(loc) = &self.luma_w {
            gl.uniform_4_f32_slice(Some(loc), &u.luma_w);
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
    loc_nv12_color: YuvColorUniformLocs,
    loc_nv12_uv_rect: Option<glow::UniformLocation>,
    loc_nv12_brightness: Option<glow::UniformLocation>,
    loc_nv12_contrast: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba_uv_rect: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba_brightness: Option<glow::UniformLocation>,
    #[allow(dead_code)]
    loc_rgba_contrast: Option<glow::UniformLocation>,
    tex_width: usize,
    tex_height: usize,
    tex_is_10bit: bool,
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
    loc_rect_color: Option<YuvColorUniformLocs>,
    #[cfg(target_os = "macos")]
    loc_rect_uv_rect: Option<glow::UniformLocation>,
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
    Nv12(VideoColorInfo),
    Gpu(VideoFrame),
}

struct PendingScreenshot {
    width: u32,
    height: u32,
    tx: SyncSender<Result<CapturedFrame, String>>,
}

pub struct Nv12GlRenderer {
    gl_res: Option<GlResources>,
    pending: Option<VideoFrame>,
    active: ActiveMode,
    pending_screenshot: Option<PendingScreenshot>,
    clear_requested: bool,
    brightness: f32,
    contrast: f32,
    tone_mapping: ToneMappingMode,
}

impl Nv12GlRenderer {
    pub fn new() -> Self {
        Self {
            gl_res: None,
            pending: None,
            active: ActiveMode::None,
            pending_screenshot: None,
            clear_requested: false,
            brightness: 0.0,
            contrast: 1.0,
            tone_mapping: ToneMappingMode::Auto,
        }
    }

    pub fn set_image_adjust(&mut self, brightness: f32, contrast: f32) {
        self.brightness = brightness.clamp(-0.5, 0.5);
        self.contrast = contrast.clamp(0.5, 1.5);
    }

    pub fn set_tone_mapping(&mut self, mode: ToneMappingMode) {
        self.tone_mapping = mode;
    }

    pub fn upload_frame(&mut self, frame: VideoFrame) {
        self.clear_requested = false;
        self.pending = Some(frame);
    }

    pub fn request_screenshot(
        &mut self,
        width: u32,
        height: u32,
        tx: SyncSender<Result<CapturedFrame, String>>,
    ) {
        self.pending_screenshot = Some(PendingScreenshot { width, height, tx });
    }

    pub fn clear(&mut self) {
        self.pending = None;
        if let Some(req) = self.pending_screenshot.take() {
            let _ = req.tx.send(Err("No video frame available.".to_owned()));
        }
        self.clear_requested = true;
    }

    #[cfg(test)]
    pub fn paint(&mut self, gl: &glow::Context) {
        self.paint_with_uv(gl, [0.0, 0.0, 1.0, 1.0]);
    }

    fn draw_active_frame(&mut self, gl: &glow::Context, uv_rect: [f32; 4]) {
        let Some(res) = self.gl_res.as_mut() else {
            return;
        };
        match &self.active {
            ActiveMode::None => {}
            ActiveMode::Nv12(color) => unsafe {
                let uniforms = ColorShaderUniforms::from_color(color, self.tone_mapping);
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
                res.loc_nv12_color.apply(gl, &uniforms);
                if let Some(loc) = &res.loc_nv12_uv_rect {
                    gl.uniform_4_f32_slice(Some(loc), &uv_rect);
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
                    paint_gpu_d3d11(
                        gl,
                        res,
                        pool,
                        *slot,
                        uv_rect,
                        self.brightness,
                        self.contrast,
                        self.tone_mapping,
                    );
                    #[cfg(target_os = "macos")]
                    paint_gpu_macos(
                        gl,
                        res,
                        pool,
                        *slot,
                        uv_rect,
                        self.brightness,
                        self.contrast,
                        self.tone_mapping,
                    );
                    #[cfg(target_os = "linux")]
                    paint_gpu_linux(
                        gl,
                        res,
                        pool,
                        *slot,
                        uv_rect,
                        self.brightness,
                        self.contrast,
                        self.tone_mapping,
                    );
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

    fn capture_clean_frame(
        &mut self,
        gl: &glow::Context,
        width: u32,
        height: u32,
    ) -> Result<CapturedFrame, String> {
        if matches!(self.active, ActiveMode::None) {
            return Err("No video frame available.".to_owned());
        }
        let w = width.max(1);
        let h = height.max(1);
        let byte_len = (w as usize)
            .checked_mul(h as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| "Screenshot dimensions overflow.".to_owned())?;

        unsafe {
            let prev_draw_id = gl.get_parameter_i32(glow::DRAW_FRAMEBUFFER_BINDING);
            let prev_read_id = gl.get_parameter_i32(glow::READ_FRAMEBUFFER_BINDING);
            let mut prev_viewport = [0i32; 4];
            gl.get_parameter_i32_slice(glow::VIEWPORT, &mut prev_viewport);
            let prev_scissor = gl.is_enabled(glow::SCISSOR_TEST);
            let prev_blend = gl.is_enabled(glow::BLEND);

            let prev_draw = NonZeroU32::new(prev_draw_id.max(0) as u32).map(glow::NativeFramebuffer);
            let prev_read = NonZeroU32::new(prev_read_id.max(0) as u32).map(glow::NativeFramebuffer);

            let fbo = gl
                .create_framebuffer()
                .map_err(|e| format!("Failed to create capture framebuffer: {e}"))?;
            let tex = match gl.create_texture() {
                Ok(t) => t,
                Err(e) => {
                    gl.delete_framebuffer(fbo);
                    return Err(format!("Failed to create capture texture: {e}"));
                }
            };

            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w as i32,
                h as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_texture(glow::TEXTURE_2D, None);

            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );

            let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
            let result = if status != glow::FRAMEBUFFER_COMPLETE {
                Err(format!("Incomplete capture framebuffer (0x{status:x})."))
            } else {
                if prev_scissor {
                    gl.disable(glow::SCISSOR_TEST);
                }
                if prev_blend {
                    gl.disable(glow::BLEND);
                }
                gl.viewport(0, 0, w as i32, h as i32);
                gl.clear_color(0.0, 0.0, 0.0, 1.0);
                gl.clear(glow::COLOR_BUFFER_BIT);

                self.draw_active_frame(gl, [0.0, 0.0, 1.0, 1.0]);

                let mut rgba = vec![0u8; byte_len];
                gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
                gl.read_pixels(
                    0,
                    0,
                    w as i32,
                    h as i32,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::Slice(Some(&mut rgba)),
                );
                Ok(CapturedFrame {
                    width: w,
                    height: h,
                    rgba_bottom_up: rgba,
                })
            };

            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, prev_draw);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, prev_read);
            gl.viewport(
                prev_viewport[0],
                prev_viewport[1],
                prev_viewport[2],
                prev_viewport[3],
            );
            if prev_scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            if prev_blend {
                gl.enable(glow::BLEND);
            }
            gl.delete_texture(tex);
            gl.delete_framebuffer(fbo);
            result
        }
    }

    pub fn paint_with_uv(&mut self, gl: &glow::Context, uv_rect: [f32; 4]) {
        let uv_rect = [
            uv_rect[0].clamp(0.0, 1.0),
            uv_rect[1].clamp(0.0, 1.0),
            uv_rect[2].clamp(0.0, 1.0),
            uv_rect[3].clamp(0.0, 1.0),
        ];
        if self.clear_requested {
            self.clear_requested = false;
            #[cfg(target_os = "windows")]
            if let Some(res) = &mut self.gl_res {
                if let Some(interop) = &mut res.gpu_interop {
                    interop.release_slots();
                }
            }
            self.active = ActiveMode::None;
            if let Some(res) = &mut self.gl_res {
                unsafe {
                    res.tex_width = 0;
                    res.tex_height = 0;
                    res.tex_is_10bit = false;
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
                    let is_10bit = frame.color.is_10bit;
                    let bytes_per_sample = if is_10bit { 2usize } else { 1usize };
                    let y_len = frame.width * frame.height * bytes_per_sample;
                    let uv_w = frame.width / 2;
                    let uv_h = frame.height / 2;
                    let uv_len = uv_w * uv_h * 2 * bytes_per_sample;
                    if buf.len() >= y_len + uv_len && frame.width >= 2 && frame.height >= 2 {
                        let y_plane = &buf[..y_len];
                        let uv_plane = &buf[y_len..y_len + uv_len];
                        let realloc = res.tex_width != frame.width
                            || res.tex_height != frame.height
                            || res.tex_is_10bit != is_10bit;
                        let (y_internal, uv_internal, pixel_ty) = if is_10bit {
                            (glow::R16 as i32, glow::RG16 as i32, glow::UNSIGNED_SHORT)
                        } else {
                            (glow::R8 as i32, glow::RG8 as i32, glow::UNSIGNED_BYTE)
                        };

                        unsafe {
                            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);

                            gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_y));
                            if realloc {
                                gl.tex_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    y_internal,
                                    frame.width as i32,
                                    frame.height as i32,
                                    0,
                                    glow::RED,
                                    pixel_ty,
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
                                    pixel_ty,
                                    glow::PixelUnpackData::Slice(Some(y_plane)),
                                );
                            }

                            gl.bind_texture(glow::TEXTURE_2D, Some(res.tex_uv));
                            if realloc {
                                gl.tex_image_2d(
                                    glow::TEXTURE_2D,
                                    0,
                                    uv_internal,
                                    uv_w as i32,
                                    uv_h as i32,
                                    0,
                                    glow::RG,
                                    pixel_ty,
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
                                    pixel_ty,
                                    glow::PixelUnpackData::Slice(Some(uv_plane)),
                                );
                            }

                            gl.bind_texture(glow::TEXTURE_2D, None);
                        }

                        res.tex_width = frame.width;
                        res.tex_height = frame.height;
                        res.tex_is_10bit = is_10bit;
                        self.active = ActiveMode::Nv12(frame.color);
                    }
                }
                VideoFrameData::Gpu { .. } => {
                    self.active = ActiveMode::Gpu(frame);
                }
            }
        }

        if let Some(req) = self.pending_screenshot.take() {
            let captured = self.capture_clean_frame(gl, req.width, req.height);
            let _ = req.tx.send(captured);
        }

        self.draw_active_frame(gl, uv_rect);
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.pending = None;
        if let Some(req) = self.pending_screenshot.take() {
            let _ = req.tx.send(Err("Renderer destroyed.".to_owned()));
        }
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
#[allow(clippy::too_many_arguments)]
fn paint_gpu_d3d11(
    gl: &glow::Context,
    res: &mut GlResources,
    pool: &Arc<GpuPool>,
    slot: usize,
    uv_rect: [f32; 4],
    brightness: f32,
    contrast: f32,
    tone_mapping: ToneMappingMode,
) {
    if slot >= KINO_GPU_SLOTS {
        return;
    }
    let adapter_luid = pool.adapter_luid();

    let need_reinit = match &res.gpu_interop {
        Some(st) => {
            st.h_dev.is_null() || (adapter_luid != 0 && st.adapter_luid != adapter_luid)
        }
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
        let Some(interop) = WinInterop::create(adapter_luid) else {
            pool.mark_interop_failed();
            return;
        };
        let h_dev = unsafe { fns.open_device(interop.device()) };
        if h_dev.is_null() {
            drop(interop);
            pool.mark_interop_failed();
            return;
        }
        let resolved_luid = interop.adapter_luid();
        res.gpu_interop = Some(GpuInteropState {
            interop,
            fns,
            adapter_luid: resolved_luid,
            h_dev,
            gl_tex: None,
            h_obj: core::ptr::null_mut(),
            tex_params_set: false,
        });
    }

    let Some(st) = res.gpu_interop.as_mut() else {
        return;
    };

    let Some((out_w, out_h, need_resize)) = st.interop.needs_resize(pool) else {
        pool.mark_interop_failed();
        return;
    };

    if need_resize || st.h_obj.is_null() || st.gl_tex.is_none() {
        st.unregister_output(gl);
        if !st.interop.ensure_output(out_w, out_h) {
            pool.mark_interop_failed();
            return;
        }
        let out_tex = st.interop.output_texture();
        if out_tex.is_null() {
            pool.mark_interop_failed();
            return;
        }
        let Some(gl_tex) = (unsafe { create_linear_texture(gl) }) else {
            pool.mark_interop_failed();
            return;
        };
        let h_obj = unsafe { st.fns.register_texture(st.h_dev, out_tex, gl_tex) };
        if h_obj.is_null() {
            unsafe { gl.delete_texture(gl_tex) };
            pool.mark_interop_failed();
            return;
        }
        st.gl_tex = Some(gl_tex);
        st.h_obj = h_obj;
        st.tex_params_set = false;
    }

    if !st.interop.convert(pool, slot, tone_mapping.to_shader_id()) {
        if let Some(mut bad) = res.gpu_interop.take() {
            bad.teardown(gl);
        }
        pool.mark_interop_failed();
        return;
    }

    let Some(gl_tex) = st.gl_tex else {
        return;
    };
    let h_obj = st.h_obj;
    let locked = unsafe { st.fns.lock_object(st.h_dev, h_obj) };
    if !locked {
        if let Some(mut bad) = res.gpu_interop.take() {
            bad.teardown(gl);
        }
        pool.mark_interop_failed();
        return;
    }
    unsafe {
        gl.use_program(Some(res.rgba_program));
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(gl_tex));
        if !st.tex_params_set {
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32);
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_S,
                glow::CLAMP_TO_EDGE as i32,
            );
            gl.tex_parameter_i32(
                glow::TEXTURE_2D,
                glow::TEXTURE_WRAP_T,
                glow::CLAMP_TO_EDGE as i32,
            );
            st.tex_params_set = true;
        }
        if let Some(loc) = &res.loc_rgba {
            gl.uniform_1_i32(Some(loc), 0);
        }
        if let Some(loc) = &res.loc_rgba_uv_rect {
            gl.uniform_4_f32_slice(Some(loc), &uv_rect);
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
#[allow(clippy::too_many_arguments)]
fn paint_gpu_macos(
    gl: &glow::Context,
    res: &mut GlResources,
    pool: &Arc<GpuPool>,
    slot: usize,
    uv_rect: [f32; 4],
    brightness: f32,
    contrast: f32,
    tone_mapping: ToneMappingMode,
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

        let mut color = desc.color.to_video_color_info();
        color.is_10bit = desc.is_10bit != 0;
        color.is_full_range = desc.is_full_range != 0;
        let uniforms = ColorShaderUniforms::from_color(&color, tone_mapping);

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
        if let Some(color_locs) = &res.loc_rect_color {
            color_locs.apply(gl, &uniforms);
        }
        if let Some(loc) = &res.loc_rect_uv_rect {
            gl.uniform_4_f32_slice(Some(loc), &uv_rect);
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
#[allow(clippy::too_many_arguments)]
fn paint_gpu_linux(
    gl: &glow::Context,
    res: &mut GlResources,
    pool: &Arc<GpuPool>,
    slot: usize,
    uv_rect: [f32; 4],
    brightness: f32,
    contrast: f32,
    tone_mapping: ToneMappingMode,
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

        let mut color = desc.color.to_video_color_info();
        color.is_10bit = desc.is_10bit != 0;
        color.is_full_range = desc.is_full_range != 0;
        let uniforms = ColorShaderUniforms::from_color(&color, tone_mapping);

        gl.use_program(Some(res.nv12_program));
        if let Some(loc) = &res.loc_y {
            gl.uniform_1_i32(Some(loc), 0);
        }
        if let Some(loc) = &res.loc_uv {
            gl.uniform_1_i32(Some(loc), 1);
        }
        res.loc_nv12_color.apply(gl, &uniforms);
        if let Some(loc) = &res.loc_nv12_uv_rect {
            gl.uniform_4_f32_slice(Some(loc), &uv_rect);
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
        let loc_nv12_color = YuvColorUniformLocs::query(gl, nv12_program);
        let loc_nv12_uv_rect = gl.get_uniform_location(nv12_program, "u_uv_rect");
        let loc_nv12_brightness = gl.get_uniform_location(nv12_program, "u_brightness");
        let loc_nv12_contrast = gl.get_uniform_location(nv12_program, "u_contrast");
        let loc_rgba = gl.get_uniform_location(rgba_program, "u_tex_rgba");
        let loc_rgba_uv_rect = gl.get_uniform_location(rgba_program, "u_uv_rect");
        let loc_rgba_brightness = gl.get_uniform_location(rgba_program, "u_brightness");
        let loc_rgba_contrast = gl.get_uniform_location(rgba_program, "u_contrast");

        #[cfg(target_os = "macos")]
        let (
            nv12_rect_program,
            loc_rect_y,
            loc_rect_uv,
            loc_rect_size_y,
            loc_rect_size_uv,
            loc_rect_color,
            loc_rect_uv_rect,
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
            let loc_col = prog.map(|p| YuvColorUniformLocs::query(gl, p));
            let loc_ruv_rect = prog.and_then(|p| gl.get_uniform_location(p, "u_uv_rect"));
            let loc_rb = prog.and_then(|p| gl.get_uniform_location(p, "u_brightness"));
            let loc_rc = prog.and_then(|p| gl.get_uniform_location(p, "u_contrast"));
            let ty = create_rect_linear_texture(gl);
            let tuv = create_rect_linear_texture(gl);
            (
                prog,
                loc_ry,
                loc_ruv,
                loc_sy,
                loc_suv,
                loc_col,
                loc_ruv_rect,
                loc_rb,
                loc_rc,
                ty,
                tuv,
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
            loc_nv12_color,
            loc_nv12_uv_rect,
            loc_nv12_brightness,
            loc_nv12_contrast,
            loc_rgba,
            loc_rgba_uv_rect,
            loc_rgba_brightness,
            loc_rgba_contrast,
            tex_width: 0,
            tex_height: 0,
            tex_is_10bit: false,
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
            loc_rect_color,
            #[cfg(target_os = "macos")]
            loc_rect_uv_rect,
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

#[cfg(all(test, target_os = "windows"))]
mod windows_gpu_tests {
    use super::*;
    use crate::ffmpeg_ffi::{VideoContext, VideoReadOutcome};
    use core::ffi::{c_char, c_int, c_void};
    use std::process::{Command, Stdio};

    const WS_OVERLAPPEDWINDOW: u32 = 0x00CF_0000;
    const PFD_DRAW_TO_WINDOW: u32 = 0x0000_0004;
    const PFD_SUPPORT_OPENGL: u32 = 0x0000_0020;
    const PFD_DOUBLEBUFFER: u32 = 0x0000_0001;
    const PFD_TYPE_RGBA: u8 = 0;

    const WGL_CONTEXT_MAJOR_VERSION_ARB: c_int = 0x2091;
    const WGL_CONTEXT_MINOR_VERSION_ARB: c_int = 0x2092;
    const WGL_CONTEXT_PROFILE_MASK_ARB: c_int = 0x9126;
    const WGL_CONTEXT_CORE_PROFILE_BIT_ARB: c_int = 0x0001;

    #[repr(C)]
    struct WndClassA {
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
        cb_cls_extra: c_int,
        cb_wnd_extra: c_int,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const c_char,
        lpsz_class_name: *const c_char,
    }

    #[repr(C)]
    struct PixelFormatDescriptor {
        n_size: u16,
        n_version: u16,
        dw_flags: u32,
        i_pixel_type: u8,
        c_color_bits: u8,
        c_red_bits: u8,
        c_red_shift: u8,
        c_green_bits: u8,
        c_green_shift: u8,
        c_blue_bits: u8,
        c_blue_shift: u8,
        c_alpha_bits: u8,
        c_alpha_shift: u8,
        c_accum_bits: u8,
        c_accum_red_bits: u8,
        c_accum_green_bits: u8,
        c_accum_blue_bits: u8,
        c_accum_alpha_bits: u8,
        c_depth_bits: u8,
        c_stencil_bits: u8,
        c_aux_buffers: u8,
        i_layer_type: u8,
        b_reserved: u8,
        dw_layer_mask: u32,
        dw_visible_mask: u32,
        dw_damage_mask: u32,
    }

    type FnCreateContextAttribs =
        unsafe extern "system" fn(isize, isize, *const c_int) -> isize;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(name: *const c_char) -> isize;
        fn LoadLibraryA(name: *const c_char) -> isize;
        fn GetProcAddress(module: isize, name: *const c_char) -> *const c_void;
    }

    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassA(wc: *const WndClassA) -> u16;
        fn DefWindowProcA(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn CreateWindowExA(
            ex_style: u32,
            class_name: *const c_char,
            window_name: *const c_char,
            style: u32,
            x: c_int,
            y: c_int,
            w: c_int,
            h: c_int,
            parent: isize,
            menu: isize,
            inst: isize,
            param: *mut c_void,
        ) -> isize;
        fn DestroyWindow(hwnd: isize) -> c_int;
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> c_int;
    }

    #[link(name = "gdi32")]
    extern "system" {
        fn ChoosePixelFormat(hdc: isize, pfd: *const PixelFormatDescriptor) -> c_int;
        fn SetPixelFormat(hdc: isize, fmt: c_int, pfd: *const PixelFormatDescriptor) -> c_int;
    }

    #[link(name = "opengl32")]
    extern "system" {
        fn wglCreateContext(hdc: isize) -> isize;
        fn wglMakeCurrent(hdc: isize, hglrc: isize) -> c_int;
        fn wglDeleteContext(hglrc: isize) -> c_int;
        fn wglGetProcAddress(name: *const c_char) -> *const c_void;
    }

    struct TestGlContext {
        hwnd: isize,
        hdc: isize,
        hglrc: isize,
        gl: glow::Context,
    }

    impl TestGlContext {
        fn create() -> Option<Self> {
            unsafe {
                let hinst = GetModuleHandleA(core::ptr::null());
                let cls = b"KinoTestGlWnd\0";
                let wc = WndClassA {
                    style: 0,
                    lpfn_wnd_proc: DefWindowProcA,
                    cb_cls_extra: 0,
                    cb_wnd_extra: 0,
                    h_instance: hinst,
                    h_icon: 0,
                    h_cursor: 0,
                    hbr_background: 0,
                    lpsz_menu_name: core::ptr::null(),
                    lpsz_class_name: cls.as_ptr().cast(),
                };
                let _ = RegisterClassA(&wc);
                let hwnd = CreateWindowExA(
                    0,
                    cls.as_ptr().cast(),
                    b"KinoGlTest\0".as_ptr().cast(),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    64,
                    64,
                    0,
                    0,
                    hinst,
                    core::ptr::null_mut(),
                );
                if hwnd == 0 {
                    return None;
                }
                let hdc = GetDC(hwnd);
                if hdc == 0 {
                    DestroyWindow(hwnd);
                    return None;
                }
                let mut pfd: PixelFormatDescriptor = core::mem::zeroed();
                pfd.n_size = core::mem::size_of::<PixelFormatDescriptor>() as u16;
                pfd.n_version = 1;
                pfd.dw_flags = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
                pfd.i_pixel_type = PFD_TYPE_RGBA;
                pfd.c_color_bits = 32;
                let pf = ChoosePixelFormat(hdc, &pfd);
                if pf == 0 || SetPixelFormat(hdc, pf, &pfd) == 0 {
                    ReleaseDC(hwnd, hdc);
                    DestroyWindow(hwnd);
                    return None;
                }
                let legacy = wglCreateContext(hdc);
                if legacy == 0 || wglMakeCurrent(hdc, legacy) == 0 {
                    if legacy != 0 {
                        wglDeleteContext(legacy);
                    }
                    ReleaseDC(hwnd, hdc);
                    DestroyWindow(hwnd);
                    return None;
                }

                let mut hglrc = legacy;
                let p_attribs = wglGetProcAddress(b"wglCreateContextAttribsARB\0".as_ptr().cast());
                let addr = p_attribs as usize;
                if addr > 3 && addr != usize::MAX {
                    let create_attribs: FnCreateContextAttribs = core::mem::transmute(p_attribs);
                    let attribs = [
                        WGL_CONTEXT_MAJOR_VERSION_ARB,
                        3,
                        WGL_CONTEXT_MINOR_VERSION_ARB,
                        3,
                        WGL_CONTEXT_PROFILE_MASK_ARB,
                        WGL_CONTEXT_CORE_PROFILE_BIT_ARB,
                        0,
                    ];
                    let core_ctx = create_attribs(hdc, 0, attribs.as_ptr());
                    if core_ctx != 0 && wglMakeCurrent(hdc, core_ctx) != 0 {
                        wglDeleteContext(legacy);
                        hglrc = core_ctx;
                    } else if core_ctx != 0 {
                        wglDeleteContext(core_ctx);
                    }
                }

                let opengl32 = LoadLibraryA(b"opengl32.dll\0".as_ptr().cast());
                let gl = glow::Context::from_loader_function(|name| {
                    let cname = std::ffi::CString::new(name).unwrap();
                    let p = wglGetProcAddress(cname.as_ptr());
                    let a = p as usize;
                    if a > 3 && a != usize::MAX {
                        p
                    } else if opengl32 != 0 {
                        GetProcAddress(opengl32, cname.as_ptr())
                    } else {
                        core::ptr::null()
                    }
                });

                Some(Self {
                    hwnd,
                    hdc,
                    hglrc,
                    gl,
                })
            }
        }
    }

    impl Drop for TestGlContext {
        fn drop(&mut self) {
            unsafe {
                wglMakeCurrent(0, 0);
                wglDeleteContext(self.hglrc);
                ReleaseDC(self.hwnd, self.hdc);
                DestroyWindow(self.hwnd);
            }
        }
    }

    fn read_fbo_pixel(gl: &glow::Context, x: i32, y: i32) -> [u8; 4] {
        let mut px = [0u8; 4];
        unsafe {
            gl.read_pixels(
                x,
                y,
                1,
                1,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut px)),
            );
        }
        px
    }

    #[test]
    fn windows_direct_gpu_rendering_4k_8bit_10bit_seek_and_resize() {
        let Some(gl_ctx) = TestGlContext::create() else {
            return;
        };
        let gl = &gl_ctx.gl;
        if !gpu_interop_supported(gl) {
            // Headless / software GL runner (e.g. GitHub Actions Windows VM)
            return;
        }

        let dir = std::env::temp_dir().join("kino_win_direct_gpu_test");
        let _ = std::fs::create_dir_all(&dir);
        let h264_4k = dir.join("split_4k_h264.mkv");
        let hevc10_4k = dir.join("green_4k_hevc10.mkv");

        // Top half pure red, bottom half pure blue -> verifies color accuracy + right-side-up orientation.
        let s1 = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=3840x1080:r=24:d=0.6",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=3840x1080:r=24:d=0.6",
                "-filter_complex",
                "[0:v][1:v]vstack=inputs=2",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p",
                "-colorspace",
                "bt709",
                "-color_trc",
                "bt709",
                "-color_primaries",
                "bt709",
            ])
            .arg(&h264_4k)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg required for 4K H.264 GPU interop test");
        assert!(s1.success(), "failed generating 4K H.264 split-color video");

        let s2 = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=lime:s=3840x2160:r=24:d=0.5",
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p10le",
            ])
            .arg(&hevc10_4k)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg required for 4K HEVC 10-bit GPU interop test");
        assert!(s2.success(), "failed generating 4K HEVC 10-bit video");

        // Create 128x128 offscreen FBO to read back rendered OpenGL output.
        let fbo_w = 128i32;
        let fbo_h = 128i32;
        let (fbo, fbo_tex) = unsafe {
            let fbo = gl.create_framebuffer().unwrap();
            let tex = gl.create_texture().unwrap();
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                fbo_w,
                fbo_h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            assert_eq!(
                gl.check_framebuffer_status(glow::FRAMEBUFFER),
                glow::FRAMEBUFFER_COMPLETE
            );
            gl.viewport(0, 0, fbo_w, fbo_h);
            (fbo, tex)
        };

        let mut renderer = Nv12GlRenderer::new();

        // 1. Repeated open / seek / render cycles on 4K H.264 8-bit (NV12)
        let mut total_gpu_frames = 0usize;
        for &(start_secs, out_w, out_h) in &[
            (0.0, 3840u32, 2160u32),
            (0.25, 3840, 2160),
            (0.0, 1920, 1080), // GPU downscale + output texture resize
            (0.1, 3840, 2160),
        ] {
            let mut ctx = VideoContext::open(&h264_4k, start_secs, out_w, out_h, true, true)
                .expect("open 4K H.264 with D3D11VA + GPU out failed");
            let Some(pool) = ctx.gpu_pool() else {
                // Hardware decoder not available on this runner
                renderer.destroy(gl);
                unsafe {
                    gl.bind_framebuffer(glow::FRAMEBUFFER, None);
                    gl.delete_texture(fbo_tex);
                    gl.delete_framebuffer(fbo);
                }
                let _ = std::fs::remove_dir_all(&dir);
                return;
            };

            for i in 0..8 {
                let slot = i % KINO_GPU_SLOTS;
                match ctx.read_gpu(slot, start_secs).expect("read_gpu 4K H.264 failed") {
                    VideoReadOutcome::GpuFrame(pts, color) => {
                        renderer.upload_frame(VideoFrame {
                            width: out_w as usize,
                            height: out_h as usize,
                            data: VideoFrameData::Gpu {
                                pool: Arc::clone(&pool),
                                slot,
                                recycle: None,
                            },
                            color,
                            pts_secs: pts,
                        });
                        renderer.paint(gl);
                        assert!(
                            !pool.is_interop_failed(),
                            "direct GPU interop failed on 4K H.264 frame {i} ({out_w}x{out_h})"
                        );
                        total_gpu_frames += 1;

                        // OpenGL FBO y=0 is bottom, y=fbo_h-1 is top.
                        // Top half of video is RED, bottom half is BLUE.
                        let top_px = read_fbo_pixel(gl, fbo_w / 2, (fbo_h * 3) / 4);
                        let bot_px = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 4);
                        assert!(
                            top_px[0] > 200 && top_px[1] < 45 && top_px[2] < 45,
                            "expected RED top half, got {top_px:?}"
                        );
                        assert!(
                            bot_px[2] > 200 && bot_px[0] < 45 && bot_px[1] < 45,
                            "expected BLUE bottom half, got {bot_px:?}"
                        );
                    }
                    VideoReadOutcome::NeedCpuBuffer => {
                        panic!("unexpected CPU fallback on 4K H.264 NV12");
                    }
                    VideoReadOutcome::NeedEarlierSeek | VideoReadOutcome::Eof => break,
                }
            }

            // Repaint paused frame multiple times (exercises cached fast path).
            for _ in 0..3 {
                renderer.paint(gl);
                assert!(!pool.is_interop_failed());
            }

            renderer.clear();
            renderer.paint(gl);
            drop(ctx);
            drop(pool);
        }
        assert!(
            total_gpu_frames >= 16,
            "expected >=16 GPU-rendered 4K H.264 frames, got {total_gpu_frames}"
        );

        // 2. 4K HEVC 10-bit (P010) direct GPU rendering
        {
            let mut ctx = VideoContext::open(&hevc10_4k, 0.0, 3840, 2160, true, true)
                .expect("open 4K HEVC 10-bit with D3D11VA + GPU out failed");
            if let Some(pool) = ctx.gpu_pool() {
                let mut hevc_gpu_frames = 0usize;
                for i in 0..6 {
                    let slot = i % KINO_GPU_SLOTS;
                    match ctx.read_gpu(slot, 0.0).expect("read_gpu 4K HEVC 10-bit failed") {
                        VideoReadOutcome::GpuFrame(pts, color) => {
                            renderer.upload_frame(VideoFrame {
                                width: 3840,
                                height: 2160,
                                data: VideoFrameData::Gpu {
                                    pool: Arc::clone(&pool),
                                    slot,
                                    recycle: None,
                                },
                                color,
                                pts_secs: pts,
                            });
                            renderer.paint(gl);
                            assert!(
                                !pool.is_interop_failed(),
                                "direct GPU interop failed on 4K HEVC 10-bit P010 frame {i}"
                            );
                            let mid_px = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);
                            assert!(
                                mid_px[1] > 180 && mid_px[0] < 50 && mid_px[2] < 50,
                                "expected GREEN 10-bit P010 frame, got {mid_px:?}"
                            );
                            hevc_gpu_frames += 1;
                        }
                        VideoReadOutcome::NeedCpuBuffer => {
                            panic!("unexpected CPU fallback on 4K HEVC 10-bit P010");
                        }
                        VideoReadOutcome::NeedEarlierSeek | VideoReadOutcome::Eof => break,
                    }
                }
                assert!(hevc_gpu_frames >= 3, "expected >=3 10-bit GPU frames");
            }
        }

        // 3. Concurrent multi-threaded VideoDecoder + Nv12GlRenderer rapid scrub stress
        {
            let info = crate::probe::VideoInfo {
                width: 3840,
                height: 2160,
                fps: 24.0,
                codec_name: "h264".to_string(),
                display_aspect: None,
                color_info: VideoColorInfo::default(),
            };
            let mut concurrent_gpu_painted = 0usize;
            for &start_secs in &[0.0, 0.2, 0.35, 0.05, 0.3] {
                let demux = crate::ffmpeg_ffi::DemuxerContext::open(&h264_4k, start_secs, true, false)
                    .expect("open demuxer for concurrent stress failed");
                let mut dec = crate::video::VideoDecoder::start_shared(
                    &demux,
                    &info,
                    start_secs,
                    1.0,
                    Some(8192),
                    true,
                    true,
                )
                .expect("start_shared VideoDecoder failed");

                let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
                let mut got_this_scrub = 0usize;
                while got_this_scrub < 5 && std::time::Instant::now() < deadline {
                    match dec.try_recv() {
                        Ok(frame) => {
                            let is_gpu = matches!(frame.data, VideoFrameData::Gpu { .. });
                            assert!(is_gpu, "expected GPU frame in concurrent 4K decode");
                            renderer.upload_frame(frame);
                            // Intentionally paint every frame AND occasionally overwrite pending
                            if got_this_scrub != 1 {
                                renderer.paint(gl);
                                concurrent_gpu_painted += 1;
                            }
                            got_this_scrub += 1;
                        }
                        Err(std::sync::mpsc::TryRecvError::Empty) => {
                            std::thread::sleep(std::time::Duration::from_millis(2));
                        }
                        Err(std::sync::mpsc::TryRecvError::Disconnected) => break,
                    }
                }
                assert!(
                    got_this_scrub >= 3,
                    "expected >=3 concurrent 4K frames at scrub {start_secs}, got {got_this_scrub}"
                );
                assert!(dec.take_error().is_none(), "unexpected decoder error during scrub");
                dec.stop();
            }
            assert!(
                concurrent_gpu_painted >= 12,
                "expected >=12 concurrent GPU-painted frames, got {concurrent_gpu_painted}"
            );
            let top_px = read_fbo_pixel(gl, fbo_w / 2, (fbo_h * 3) / 4);
            let bot_px = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 4);
            assert!(
                top_px[0] > 200 && top_px[1] < 45 && top_px[2] < 45,
                "expected RED top half after concurrent scrub, got {top_px:?}"
            );
            assert!(
                bot_px[2] > 200 && bot_px[0] < 45 && bot_px[1] < 45,
                "expected BLUE bottom half after concurrent scrub, got {bot_px:?}"
            );
        }

        // 4. Switch to CPU NV12 frame and verify clean teardown + recovery
        {
            let mut nv12 = vec![235u8; 64 * 64 + 64 * 32];
            for b in &mut nv12[64 * 64..] {
                *b = 128;
            }
            renderer.upload_frame(VideoFrame {
                width: 64,
                height: 64,
                data: VideoFrameData::Nv12 {
                    buf: nv12,
                    recycle: None,
                },
                color: VideoColorInfo::default(),
                pts_secs: 0.0,
            });
            renderer.paint(gl);
            let px = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);
            assert!(px[0] > 230 && px[1] > 230 && px[2] > 230, "expected white NV12, got {px:?}");
        }

        assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR, "unexpected GL error");

        renderer.destroy(gl);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_texture(fbo_tex);
            gl.delete_framebuffer(fbo);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_hdr10_and_hlg_end_to_end_gpu_and_cpu_p010_tone_mapping() {
        use crate::ffmpeg_ffi::{DemuxerContext, ThumbContext};
        use crate::probe::{ColorPrimaries, ColorSpace, ColorTransfer, HdrFormat};

        let Some(gl_ctx) = TestGlContext::create() else {
            return;
        };
        let gl = &gl_ctx.gl;

        let dir = std::env::temp_dir().join("kino_hdr_e2e_test");
        let _ = std::fs::create_dir_all(&dir);
        let hdr10_1080 = dir.join("hdr10_1080p.mkv");
        let hdr10_4k = dir.join("hdr10_4k.mkv");
        let hlg_1080 = dir.join("hlg_1080p.mkv");

        // Mid-bright PQ neutral gray (#949494 ≈ 0.58 PQ ≈ 203 nits diffuse white!)
        // In raw un-tone-mapped PQ this looks dim gray (~148/255); with BT.2390 HDR->SDR
        // tone mapping it becomes crisp SDR white (>210/255).
        let gen_hdr10 = |path: &std::path::Path, size: &str| {
            let status = Command::new("ffmpeg")
                .args([
                    "-y",
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c=#949494:s={size}:r=24:d=0.4"),
                    "-c:v",
                    "libx265",
                    "-preset",
                    "ultrafast",
                    "-pix_fmt",
                    "yuv420p10le",
                    "-color_primaries",
                    "bt2020",
                    "-color_trc",
                    "smpte2084",
                    "-colorspace",
                    "bt2020nc",
                    "-x265-params",
                    "hdr-opt=1:repeat-headers=1:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,1):max-cll=1000,400",
                ])
                .arg(path)
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .expect("ffmpeg required for HDR10 test");
            assert!(status.success(), "failed generating HDR10 video at {size}");
        };

        gen_hdr10(&hdr10_1080, "640x360");
        gen_hdr10(&hdr10_4k, "3840x2160");

        let s_hlg = Command::new("ffmpeg")
            .args([
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=#bfbfbf:s=640x360:r=24:d=0.4",
                "-c:v",
                "libx265",
                "-preset",
                "ultrafast",
                "-pix_fmt",
                "yuv420p10le",
                "-color_primaries",
                "bt2020",
                "-color_trc",
                "arib-std-b67",
                "-colorspace",
                "bt2020nc",
                "-x265-params",
                "repeat-headers=1:colorprim=bt2020:transfer=arib-std-b67:colormatrix=bt2020nc",
            ])
            .arg(&hlg_1080)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg required for HLG test");
        assert!(s_hlg.success(), "failed generating HLG video");

        // 1. Verify HDR10 & HLG metadata probing
        let (demux_hdr10, info_hdr10) =
            DemuxerContext::open_and_probe(&hdr10_1080, 0.0).expect("probe HDR10");
        let v_hdr10 = info_hdr10.video.as_ref().expect("HDR10 video info");
        assert!(v_hdr10.is_hdr());
        assert_eq!(v_hdr10.hdr_badge(), Some("HDR10"));
        assert_eq!(v_hdr10.color_info.hdr_format, HdrFormat::Hdr10);
        assert_eq!(v_hdr10.color_info.transfer, ColorTransfer::Pq);
        assert_eq!(v_hdr10.color_info.primaries, ColorPrimaries::Bt2020);
        assert_eq!(v_hdr10.color_info.colorspace, ColorSpace::Bt2020);
        assert_eq!(v_hdr10.color_info.bit_depth, 10);
        assert!((v_hdr10.color_info.peak_nits - 1000.0).abs() < 1.0);

        let (_demux_hlg, info_hlg) =
            DemuxerContext::open_and_probe(&hlg_1080, 0.0).expect("probe HLG");
        let v_hlg = info_hlg.video.as_ref().expect("HLG video info");
        assert!(v_hlg.is_hdr());
        assert_eq!(v_hlg.hdr_badge(), Some("HLG"));
        assert_eq!(v_hlg.color_info.transfer, ColorTransfer::Hlg);

        // 2. Verify HDR thumbnail tone mapping (should lift 203-nit PQ gray to crisp bright SDR)
        let mut thumb = ThumbContext::open(&hdr10_1080, 160, 90).expect("thumb open HDR10");
        let (tw, th) = thumb.size();
        let (rgba, _pts) = thumb.grab(0.0).expect("thumb grab HDR10");
        let mid = ((th as usize / 2) * (tw as usize) + (tw as usize / 2)) * 4;
        assert!(
            rgba[mid] > 205 && rgba[mid + 1] > 205 && rgba[mid + 2] > 205,
            "expected tone-mapped HDR10 thumbnail diffuse white > 205, got {:?}",
            &rgba[mid..mid + 4]
        );

        if gl.version().major < 3 {
            // Headless / software GL 1.1 runner (e.g. GitHub Actions Windows VM)
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        // Offscreen FBO for OpenGL verification
        let fbo_w = 64i32;
        let fbo_h = 64i32;
        let (fbo, fbo_tex) = unsafe {
            let fbo = gl.create_framebuffer().unwrap();
            let tex = gl.create_texture().unwrap();
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                fbo_w,
                fbo_h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            gl.viewport(0, 0, fbo_w, fbo_h);
            (fbo, tex)
        };

        let mut renderer = Nv12GlRenderer::new();

        // 3. CPU 10-bit P010 -> OpenGL GL_R16/GL_RG16 HDR10 tone mapping
        {
            let mut dec = crate::video::VideoDecoder::start_shared(
                &demux_hdr10,
                v_hdr10,
                0.0,
                1.0,
                Some(8192),
                false,
                false,
            )
            .expect("start CPU HDR10 decoder");

            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            let frame = loop {
                match dec.try_recv() {
                    Ok(f) => break f,
                    Err(std::sync::mpsc::TryRecvError::Empty)
                        if std::time::Instant::now() < deadline =>
                    {
                        std::thread::sleep(std::time::Duration::from_millis(5));
                    }
                    other => panic!("failed receiving CPU HDR10 frame: {:?}", other.err()),
                }
            };
            assert!(frame.color.is_10bit, "expected 10-bit P010 CPU frame for HDR10");
            assert_eq!(frame.color.transfer, ColorTransfer::Pq);
            assert_eq!(
                frame.nv12_slice().unwrap().len(),
                frame.width * frame.height * 3
            );

            renderer.set_tone_mapping(ToneMappingMode::Auto);
            renderer.upload_frame(frame);
            renderer.paint(gl);
            let px_auto = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);

            renderer.set_tone_mapping(ToneMappingMode::Aces);
            renderer.paint(gl);
            let px_aces = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);

            renderer.set_tone_mapping(ToneMappingMode::Reinhard);
            renderer.paint(gl);
            let px_reinhard = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);

            renderer.set_tone_mapping(ToneMappingMode::Off);
            renderer.paint(gl);
            let px_off = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);

            assert!(
                px_auto[0] > 205 && px_auto[1] > 205 && px_auto[2] > 205,
                "expected BT.2390 Auto HDR->SDR diffuse white > 205, got {px_auto:?}"
            );
            assert!(
                px_off[0] < 175 && px_off[0] > 120,
                "expected un-tone-mapped PQ gray ~148, got {px_off:?}"
            );
            assert!(
                px_auto[0] > px_off[0] + 45,
                "Auto tone mapping ({px_auto:?}) should be substantially brighter than Off ({px_off:?})"
            );
            assert!(px_aces[0] > 180, "expected ACES diffuse white > 180, got {px_aces:?}");
            assert!(px_reinhard[0] > 170, "expected Reinhard diffuse white > 170, got {px_reinhard:?}");

            dec.stop();
        }

        // 4. Windows 4K HDR10 D3D11VA direct GPU HLSL tone mapping + live mode switch on paused frame
        if gpu_interop_supported(gl) {
            let mut ctx = VideoContext::open(&hdr10_4k, 0.0, 3840, 2160, true, true)
                .expect("open 4K HDR10 D3D11VA");
            if let Some(pool) = ctx.gpu_pool() {
                if let VideoReadOutcome::GpuFrame(pts, color) =
                    ctx.read_gpu(0, 0.0).expect("read_gpu 4K HDR10")
                {
                    assert_eq!(color.transfer, ColorTransfer::Pq);
                    renderer.set_tone_mapping(ToneMappingMode::Auto);
                    renderer.upload_frame(VideoFrame {
                        width: 3840,
                        height: 2160,
                        data: VideoFrameData::Gpu {
                            pool: Arc::clone(&pool),
                            slot: 0,
                            recycle: None,
                        },
                        color,
                        pts_secs: pts,
                    });
                    renderer.paint(gl);
                    assert!(!pool.is_interop_failed(), "4K HDR10 D3D11 interop failed");
                    let gpu_auto = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);

                    // Toggle tone mapping Off while paused -> cache must invalidate & re-render
                    renderer.set_tone_mapping(ToneMappingMode::Off);
                    renderer.paint(gl);
                    assert!(!pool.is_interop_failed());
                    let gpu_off = read_fbo_pixel(gl, fbo_w / 2, fbo_h / 2);

                    assert!(
                        gpu_auto[0] > 205 && gpu_auto[1] > 205 && gpu_auto[2] > 205,
                        "expected 4K D3D11VA Auto HDR->SDR > 205, got {gpu_auto:?}"
                    );
                    assert!(
                        gpu_auto[0] > gpu_off[0] + 45,
                        "D3D11VA Auto ({gpu_auto:?}) should be substantially brighter than Off ({gpu_off:?})"
                    );
                }
            }
        }

        assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR, "unexpected GL error");

        renderer.destroy(gl);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_texture(fbo_tex);
            gl.delete_framebuffer(fbo);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn clean_screenshot_captures_full_frame_without_zoom_or_ui() {
        let Some(gl_ctx) = TestGlContext::create() else {
            eprintln!("Skipping clean screenshot GL test: no OpenGL 3.3 context available");
            return;
        };
        let gl = &gl_ctx.gl;
        let ver = gl.version();
        if (ver.major, ver.minor) < (3, 3) {
            // Headless / software GL 1.1 runner (e.g. GitHub Actions Windows VM)
            eprintln!(
                "Skipping clean screenshot GL test: OpenGL {}.{} < 3.3",
                ver.major, ver.minor
            );
            return;
        }

        // 64x64 synthetic NV12 frame: top half bright white (Y=235), bottom half dark black (Y=16), neutral chroma (128)
        let w = 64usize;
        let h = 64usize;
        let mut nv12 = vec![128u8; w * h * 3 / 2];
        for y in 0..h {
            let luma = if y < h / 2 { 235u8 } else { 16u8 };
            for x in 0..w {
                nv12[y * w + x] = luma;
            }
        }

        let fbo_w = 32i32;
        let fbo_h = 32i32;
        let (fbo, fbo_tex) = unsafe {
            let fbo = gl.create_framebuffer().unwrap();
            let tex = gl.create_texture().unwrap();
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                fbo_w,
                fbo_h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(None),
            );
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            gl.viewport(0, 0, fbo_w, fbo_h);
            (fbo, tex)
        };

        let mut renderer = Nv12GlRenderer::new();
        renderer.upload_frame(VideoFrame {
            width: w,
            height: h,
            data: VideoFrameData::Nv12 {
                buf: nv12,
                recycle: None,
            },
            color: VideoColorInfo::default(),
            pts_secs: 1.25,
        });

        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        renderer.request_screenshot(w as u32, h as u32, tx);
        // Paint screen with a zoomed-in bottom-half-only uv_rect to ensure screenshot ignores zoom!
        renderer.paint_with_uv(gl, [0.0, 0.55, 1.0, 1.0]);

        let captured = rx
            .recv()
            .expect("screenshot channel closed")
            .expect("screenshot capture failed");
        assert_eq!((captured.width, captured.height), (64, 64));

        let dir = std::env::temp_dir().join(format!("kino_gl_shot_{}", std::process::id()));
        let path = dir.join("clean.png");
        let saved = crate::screenshot::save_screenshot_png(captured, path).expect("save png");
        let img = image::open(&saved.path).expect("open saved png").to_rgb8();
        assert_eq!(img.dimensions(), (64, 64));
        // Top half must be bright white, bottom half must be dark black (proving top-down orientation + full uncropped frame)
        let top_px = img.get_pixel(32, 10).0;
        let bot_px = img.get_pixel(32, 54).0;
        assert!(top_px[0] > 230 && top_px[1] > 230 && top_px[2] > 230, "top pixel={top_px:?}");
        assert!(bot_px[0] < 20 && bot_px[1] < 20 && bot_px[2] < 20, "bot pixel={bot_px:?}");

        assert_eq!(unsafe { gl.get_error() }, glow::NO_ERROR, "unexpected GL error");
        renderer.destroy(gl);
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
            gl.delete_texture(fbo_tex);
            gl.delete_framebuffer(fbo);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod hdr_color_math_tests {
    use super::*;
    use crate::probe::{ColorPrimaries, ColorSpace, ColorTransfer, HdrFormat, VideoColorInfo};

    #[test]
    fn pq_eotf_oetf_roundtrip_and_zero_black() {
        assert_eq!(pq_eotf(0.0), 0.0);
        assert_eq!(pq_oetf(0.0), 0.0);
        for &nits in &[10.0_f32, 100.0, 203.0, 1000.0, 4000.0, 10000.0] {
            let e = pq_oetf(nits / 10000.0);
            let back = pq_eotf(e) * 10000.0;
            assert!(
                (back - nits).abs() < nits * 0.002 + 0.05,
                "PQ roundtrip mismatch at {nits} nits: e={e}, back={back}"
            );
        }
    }

    #[test]
    fn hdr10_bt2390_aces_reinhard_and_gamut_mapping() {
        let hdr10 = VideoColorInfo {
            colorspace: ColorSpace::Bt2020,
            primaries: ColorPrimaries::Bt2020,
            transfer: ColorTransfer::Pq,
            is_full_range: true,
            is_10bit: true,
            hdr_format: HdrFormat::Hdr10,
            bit_depth: 10,
            peak_nits: 1000.0,
        };

        // Pure black stays pure black
        let black = yuv_sample_to_srgb(0.0, 0.5, 0.5, &hdr10, ToneMappingMode::Auto);
        assert!(black.iter().all(|&c| c < 1e-4), "expected black, got {black:?}");

        // 203-nit diffuse white (PQ ≈ 0.5807) in 10-bit full range
        let y_203 = pq_oetf(203.0 / 10000.0) * (65472.0 / 65535.0);
        let uv_mid = 32768.0 / 65535.0;
        let auto_203 = yuv_sample_to_srgb(y_203, uv_mid, uv_mid, &hdr10, ToneMappingMode::Auto);
        let aces_203 = yuv_sample_to_srgb(y_203, uv_mid, uv_mid, &hdr10, ToneMappingMode::Aces);
        let reinhard_203 = yuv_sample_to_srgb(y_203, uv_mid, uv_mid, &hdr10, ToneMappingMode::Reinhard);
        let off_203 = yuv_sample_to_srgb(y_203, uv_mid, uv_mid, &hdr10, ToneMappingMode::Off);

        // D65 white remains neutral across BT.2020 -> BT.709 conversion
        assert!((auto_203[0] - auto_203[1]).abs() < 0.005 && (auto_203[1] - auto_203[2]).abs() < 0.005);
        assert!(auto_203[0] > 0.85, "BT.2390 diffuse white should be bright: {auto_203:?}");
        assert!(auto_203[0] > off_203[0] + 0.25);
        assert!(aces_203[0] > 0.75);
        assert!(reinhard_203[0] > 0.70);

        // 1000-nit peak maps smoothly to SDR peak without NaN or overflow
        let y_1000 = pq_oetf(1000.0 / 10000.0) * (65472.0 / 65535.0);
        let peak = yuv_sample_to_srgb(y_1000, uv_mid, uv_mid, &hdr10, ToneMappingMode::Auto);
        assert!(peak[0] > 0.98 && peak[0] <= 1.0, "1000-nit peak should map to ~1.0: {peak:?}");
    }

    #[test]
    fn hlg_diffuse_white_and_wide_gamut_clipping() {
        let hlg = VideoColorInfo {
            colorspace: ColorSpace::Bt2020,
            primaries: ColorPrimaries::Bt2020,
            transfer: ColorTransfer::Hlg,
            is_full_range: true,
            is_10bit: false,
            hdr_format: HdrFormat::Hlg,
            bit_depth: 10,
            peak_nits: 1000.0,
        };
        let uv_mid = 128.0 / 255.0;
        let white_75 = yuv_sample_to_srgb(0.75, uv_mid, uv_mid, &hlg, ToneMappingMode::Auto);
        assert!(white_75[0] > 0.85, "HLG diffuse white (0.75) should map bright: {white_75:?}");
        assert!((white_75[0] - white_75[1]).abs() < 0.01);

        // Highly saturated BT.2020 red stays finite and valid in [0, 1] after gamut clipping
        let sat_red = yuv_sample_to_srgb(0.55, 0.2, 0.9, &hlg, ToneMappingMode::Auto);
        assert!(sat_red.iter().all(|c| c.is_finite() && (0.0..=1.0).contains(c)));
        assert!(sat_red[0] > sat_red[1] && sat_red[0] > sat_red[2]);
    }
}
