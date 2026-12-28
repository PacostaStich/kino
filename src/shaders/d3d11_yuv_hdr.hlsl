// D3D11 ps_4_0 pixel shader for Kino Windows direct GPU interop.
// Converts NV12 / P010 (BT.601 / BT.709 / BT.2020, limited / full range)
// with optional automatic HDR-to-SDR tone mapping (PQ ST 2084 & HLG ARIB STD-B67,
// ITU-R BT.2390 / ACES / Reinhard + linear BT.2020/P3 -> BT.709 gamut mapping).
//
// Compile command (Windows SDK fxc.exe):
//   fxc /T ps_4_0 /E main /O3 /Qstrip_reflect /Qstrip_debug /Qstrip_priv /Fh d3d11_yuv_hdr_ps.h src/shaders/d3d11_yuv_hdr.hlsl

Texture2D<float>  tex_y  : register(t0);
Texture2D<float2> tex_uv : register(t1);
SamplerState      samp   : register(s0);

cbuffer KinoWinShaderParams : register(b0) {
    float4 y_clamp;    // (min_u, min_v, max_u, max_v)
    float4 uv_clamp;   // (min_u, min_v, max_u, max_v)
    float4 scale_uv;   // (vis_w / tex_w, vis_h / tex_h, 0, 0)
    float4 yuv_range;  // (y_off, y_scale, uv_off, uv_scale)
    float4 coeff_r;    // (1, 0, rv, 0)
    float4 coeff_g;    // (1, gu, gv, 0)
    float4 coeff_b;    // (1, bu, 0, 0)
    float4 hdr_params; // (transfer: 0=SDR/1=PQ/2=HLG, tone_map: 0=Off/1=BT2390/2=ACES/3=Reinhard, peak_nits, reserved)
    float4 bt2390;     // (e_src_max, max_lum, ks, sdr_white_nits=203.0)
    float4 gamut_r;    // linear source primaries -> BT.709 row 0
    float4 gamut_g;    // linear source primaries -> BT.709 row 1
    float4 gamut_b;    // linear source primaries -> BT.709 row 2
    float4 luma_w;     // (src_luma_r, src_luma_g, src_luma_b, apply_gamut)
};

static const float PQ_M1 = 0.1593017578125;
static const float PQ_M2 = 78.84375;
static const float PQ_C1 = 0.8359375;
static const float PQ_C2 = 18.8515625;
static const float PQ_C3 = 18.6875;

static const float HLG_A = 0.17883277;
static const float HLG_B = 0.28466892;
static const float HLG_C = 0.55991073;

float pq_oetf_scalar(float l_norm) {
    if (l_norm <= 1e-7) return 0.0;
    float lp = pow(max(l_norm, 1e-7), PQ_M1);
    float num = PQ_C1 + PQ_C2 * lp;
    float den = 1.0 + PQ_C3 * lp;
    return pow(max(num / den, 1e-7), PQ_M2);
}

float pq_eotf_scalar(float e) {
    if (e <= 1e-7) return 0.0;
    float ep = pow(max(e, 1e-7), 1.0 / PQ_M2);
    float num = max(ep - PQ_C1, 0.0);
    if (num <= 1e-7) return 0.0;
    float den = max(PQ_C2 - PQ_C3 * ep, 1e-6);
    return pow(max(num / den, 1e-7), 1.0 / PQ_M1);
}

float3 pq_eotf_nits(float3 e) {
    return float3(
        pq_eotf_scalar(e.r),
        pq_eotf_scalar(e.g),
        pq_eotf_scalar(e.b)
    ) * 10000.0;
}

float hlg_inv_oetf_scalar(float v) {
    v = saturate(v);
    if (v <= 0.5) {
        return (v * v) / 3.0;
    }
    return (exp((v - HLG_C) / HLG_A) + HLG_B) / 12.0;
}

float3 hlg_eotf_nits(float3 e, float3 luma_coeffs) {
    float3 scene = float3(
        hlg_inv_oetf_scalar(e.r),
        hlg_inv_oetf_scalar(e.g),
        hlg_inv_oetf_scalar(e.b)
    );
    float ys = max(dot(scene, luma_coeffs), 1e-6);
    float ootf_gain = pow(ys, 0.2);
    return scene * (ootf_gain * 1000.0);
}

float3 srgb_to_linear(float3 c) {
    c = saturate(c);
    float3 lo = c / 12.92;
    float3 hi = pow(max((c + 0.055) / 1.055, 1e-6), 2.4);
    return lerp(lo, hi, step(0.04045, c));
}

float3 linear_to_srgb(float3 c) {
    c = saturate(c);
    float3 lo = c * 12.92;
    float3 hi = 1.055 * pow(max(c, 0.0031308), 1.0 / 2.4) - 0.055;
    return lerp(lo, hi, step(0.0031308, c));
}

float3 gamut_clip_709(float3 rgb) {
    float luma = saturate(dot(rgb, float3(0.2126, 0.7152, 0.0722)));
    float min_c = min(rgb.r, min(rgb.g, rgb.b));
    if (min_c < 0.0) {
        float t = luma / max(luma - min_c, 1e-5);
        rgb = lerp(luma.xxx, rgb, saturate(t));
    }
    float max_c = max(rgb.r, max(rgb.g, rgb.b));
    if (max_c > 1.0) {
        float t = (1.0 - luma) / max(max_c - luma, 1e-5);
        rgb = lerp(luma.xxx, rgb, saturate(t));
    }
    return saturate(rgb);
}

float3 map_gamut_to_709(float3 rgb_lin) {
    float3 mapped = rgb_lin;
    if (luma_w.w >= 0.5) {
        mapped = float3(
            dot(rgb_lin, gamut_r.xyz),
            dot(rgb_lin, gamut_g.xyz),
            dot(rgb_lin, gamut_b.xyz)
        );
    }
    return gamut_clip_709(mapped);
}

float3 tone_map_bt2390(float3 rgb_nits, float3 luma_coeffs) {
    float y_nits = max(dot(rgb_nits, luma_coeffs), 0.0);
    if (y_nits <= 1e-5) return float3(0.0, 0.0, 0.0);

    float e_src_max = max(bt2390.x, 1e-4);
    float max_lum = bt2390.y;
    float ks = bt2390.z;
    float sdr_white = max(bt2390.w, 1.0);

    float y_pq = pq_oetf_scalar(y_nits / 10000.0);
    float e1 = saturate(y_pq / e_src_max);
    float e2 = e1;
    if (e1 >= ks) {
        float denom = max(1.0 - ks, 1e-5);
        float t = saturate((e1 - ks) / denom);
        float t2 = t * t;
        float t3 = t2 * t;
        e2 = (2.0 * t3 - 3.0 * t2 + 1.0) * ks
           + (t3 - 2.0 * t2 + t) * denom
           + (-2.0 * t3 + 3.0 * t2) * max_lum;
    }

    float y_mapped_nits = pq_eotf_scalar(e2 * e_src_max) * 10000.0;
    float scale = y_mapped_nits / max(y_nits, 1e-5);
    return (rgb_nits * scale) / sdr_white;
}

float3 tone_map_aces(float3 rgb_nits) {
    float sdr_white = max(bt2390.w, 1.0);
    float3 x = max(rgb_nits, 0.0) * (0.75 / sdr_white);
    float3 num = x * (2.51 * x + 0.03);
    float3 den = x * (2.43 * x + 0.59) + 0.14;
    return saturate(num / max(den, 1e-5));
}

float3 tone_map_reinhard(float3 rgb_nits, float3 luma_coeffs) {
    float sdr_white = max(bt2390.w, 1.0);
    float y_nits = max(dot(rgb_nits, luma_coeffs), 0.0);
    if (y_nits <= 1e-5) return float3(0.0, 0.0, 0.0);
    float l = y_nits / sdr_white;
    float l_white = max(hdr_params.z / sdr_white, 1.05);
    float l_mapped = (l * (1.0 + l / (l_white * l_white))) / (1.0 + l);
    float scale = l_mapped / max(l, 1e-5);
    return (rgb_nits * scale) / sdr_white;
}

float4 main(float4 pos : SV_Position, float2 uv : TEXCOORD0) : SV_Target {
    float2 scaled = uv * scale_uv.xy;
    float2 y_coord  = clamp(scaled, y_clamp.xy,  y_clamp.zw);
    float2 uv_coord = clamp(scaled, uv_clamp.xy, uv_clamp.zw);

    float  raw_y  = tex_y.Sample(samp, y_coord);
    float2 raw_uv = tex_uv.Sample(samp, uv_coord);

    float  y = (raw_y - yuv_range.x) * yuv_range.y;
    float2 c = (raw_uv - yuv_range.z) * yuv_range.w;

    float3 rgb = saturate(float3(
        y + coeff_r.z * c.y,
        y + coeff_g.y * c.x + coeff_g.z * c.y,
        y + coeff_b.y * c.x
    ));

    float transfer = hdr_params.x;
    float tone_map = hdr_params.y;

    // Fast path for standard SDR BT.709 / BT.601
    if (transfer < 0.5 && luma_w.w < 0.5) {
        return float4(rgb, 1.0);
    }

    // Wide-gamut SDR (e.g., SDR BT.2020 or Display P3)
    if (transfer < 0.5) {
        float3 lin = srgb_to_linear(rgb);
        lin = map_gamut_to_709(lin);
        return float4(linear_to_srgb(lin), 1.0);
    }

    // Tone mapping explicitly disabled: passthrough non-linear RGB
    if (tone_map < 0.5) {
        return float4(rgb, 1.0);
    }

    float3 luma_coeffs = luma_w.xyz;
    float3 rgb_nits = (transfer < 1.5)
        ? pq_eotf_nits(rgb)
        : hlg_eotf_nits(rgb, luma_coeffs);

    float3 sdr_lin;
    if (tone_map < 1.5) {
        sdr_lin = tone_map_bt2390(rgb_nits, luma_coeffs);
    } else if (tone_map < 2.5) {
        sdr_lin = tone_map_aces(rgb_nits);
    } else {
        sdr_lin = tone_map_reinhard(rgb_nits, luma_coeffs);
    }

    sdr_lin = map_gamut_to_709(sdr_lin);
    return float4(linear_to_srgb(sdr_lin), 1.0);
}
