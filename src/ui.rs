use crate::audio::{AudioBands, EqBands, EQ_MAX_DB, EQ_MIN_DB, MAX_SPEED, MIN_SPEED};
use crate::media_controls::{file_uri_to_path, SystemMediaControls};
use crate::player::{
    format_delay_ms, format_time, format_time_ms, FrameStepDirection, Player, PlayerState,
    AUDIO_DELAY_STEP_SECS,
};
use crate::playlist::{expand_paths, save_m3u8, Playlist, RemoveOutcome, RepeatMode};
use crate::probe::{Chapter, VideoColorInfo};
use crate::resume::{ResumeStore, MIN_RESUME_DURATION_SECS};
use crate::screenshot::{
    build_screenshot_path, compute_screenshot_dimensions, save_screenshot_png, screenshots_dir,
    short_filename_for_osd, CapturedFrame, ScreenshotResult,
};
use souvlaki::{MediaControlEvent, MediaPosition, SeekDirection};
use crate::settings::{
    format_shortcut_display, format_tooltip_with_pair, format_tooltip_with_shortcut,
    parse_shortcut, shortcut_pressed, shortcut_pressed_no_repeat, AppSettings, ResumePlaybackMode,
    ToneMappingMode,
};
use crate::settings_ui::{
    is_capturing_shortcut, render_settings_modal, SettingsTab, UpdateAction,
};
use crate::subtitles::{is_subtitle_file, SubtitleManager, SUBTITLE_DELAY_STEP_SECS};
use crate::thumbnails::ThumbnailCache;
use crate::updater::{UpdateManager, UpdateState};
use crate::video_renderer::{yuv_sample_to_srgb, Nv12GlRenderer};
use eframe::egui::{
    self, Align, Color32, CornerRadius, Id, Layout, Pos2, Rect, Sense, Shadow, Stroke, StrokeKind,
    Vec2,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Palette Cinema Obsidian + Kino Orange
pub(crate) const BG_CINEMA: Color32 = Color32::from_rgb(8, 9, 13);
pub(crate) const ACCENT_ORANGE: Color32 = Color32::from_rgb(242, 98, 42);
pub(crate) const ACCENT_GLOW: Color32 = Color32::from_rgb(255, 134, 78);
pub(crate) const ACCENT_ICE: Color32 = Color32::from_rgb(248, 246, 244);
pub(crate) const TEXT_PRIMARY: Color32 = Color32::from_rgb(242, 240, 238);
pub(crate) const TEXT_MUTED: Color32 = Color32::from_rgb(154, 152, 160);
const ERROR_CORAL: Color32 = Color32::from_rgb(244, 108, 118);

const HUD_FADE_IN_SECS: f32 = 0.16;
const HUD_FADE_OUT_SECS: f32 = 0.22;
const FEEDBACK_DURATION_SECS: f32 = 0.52;
const OSD_SYNC_DURATION_SECS: f32 = 1.6;
const OSD_ZOOM_DURATION_SECS: f32 = 1.15;
const OSD_FRAME_STEP_DURATION_SECS: f32 = 1.25;
const OSD_SCREENSHOT_DURATION_SECS: f32 = 2.2;
const OSD_RESUME_DURATION_SECS: f32 = 2.4;
const VIDEO_ZOOM_MIN: f32 = 1.0;
const VIDEO_ZOOM_MAX: f32 = 5.0;
const RESUME_PROMPT_DURATION_SECS: f32 = 12.0;
const RESUME_AUTOSAVE_INTERVAL_SECS: f32 = 5.0;
const HOME_ENTER_DURATION_SECS: f32 = 0.30;
const VOL_SCROLL_HOLD_SECS: f32 = 0.55;
const WAVEFORM_TRAIL_LEN: usize = 64;
const WAVEFORM_TRAIL_INTERVAL_SECS: f32 = 0.024;
const WAVEFORM_REACTIVE_LOW: f32 = 0.045;
const WAVEFORM_REACTIVE_HIGH: f32 = 0.16;

/// Stato della waveform nella barra di avanzamento in modalità audio:
/// anima con un'onda fluida costante quando non c'è abbastanza audio e sfuma
/// in modo adattivo verso il movimento reattivo guidato dalle bande audio reali.
#[derive(Debug, Clone)]
struct AudioWaveformState {
    phase: f32,
    reactivity: f32,
    level: f32,
    bass: f32,
    mid: f32,
    treble: f32,
    prev_level: f32,
    trail: [f32; WAVEFORM_TRAIL_LEN],
    trail_head: usize,
    trail_accum: f32,
}

impl Default for AudioWaveformState {
    fn default() -> Self {
        Self {
            phase: 0.0,
            reactivity: 0.0,
            level: 0.0,
            bass: 0.0,
            mid: 0.0,
            treble: 0.0,
            prev_level: 0.0,
            trail: [0.0; WAVEFORM_TRAIL_LEN],
            trail_head: 0,
            trail_accum: 0.0,
        }
    }
}

impl AudioWaveformState {
    fn reset(&mut self) {
        self.reactivity = 0.0;
        self.level = 0.0;
        self.bass = 0.0;
        self.mid = 0.0;
        self.treble = 0.0;
        self.prev_level = 0.0;
        self.trail.fill(0.0);
        self.trail_accum = 0.0;
    }

    fn update(&mut self, dt: f32, playing: bool, bands: AudioBands) {
        let target = if playing {
            bands
        } else {
            AudioBands::default()
        };

        let smooth = |cur: &mut f32, tgt: f32, attack: f32, release: f32| {
            let rate = if tgt > *cur { attack } else { release };
            *cur += (tgt - *cur) * (dt * rate).min(1.0);
            if *cur < 0.002 {
                *cur = 0.0;
            }
        };

        self.prev_level = self.level;
        smooth(&mut self.level, target.level, 26.0, 7.5);
        smooth(&mut self.bass, target.bass, 30.0, 8.5);
        smooth(&mut self.mid, target.mid, 24.0, 8.0);
        smooth(&mut self.treble, target.treble, 28.0, 9.5);

        let raw_signal = target
            .level
            .max(target.bass * 0.92)
            .max(target.mid * 0.86)
            .max(target.treble * 0.78);
        let norm_signal = ((raw_signal - WAVEFORM_REACTIVE_LOW)
            / (WAVEFORM_REACTIVE_HIGH - WAVEFORM_REACTIVE_LOW))
            .clamp(0.0, 1.0);
        let target_reactivity = smoothstep(norm_signal);
        let react_rate = if target_reactivity > self.reactivity {
            9.5
        } else {
            2.4
        };
        self.reactivity += (target_reactivity - self.reactivity) * (dt * react_rate).min(1.0);
        if self.reactivity < 0.002 {
            self.reactivity = 0.0;
        }

        // Fase continua: velocità pacata in idle costante, più viva con musica energica
        let speed = 1.45 + self.reactivity * (1.10 + self.level * 1.35);
        self.phase = (self.phase + dt * speed).rem_euclid(std::f32::consts::TAU * 64.0);

        self.trail_accum += dt;
        while self.trail_accum >= WAVEFORM_TRAIL_INTERVAL_SECS {
            self.trail_accum -= WAVEFORM_TRAIL_INTERVAL_SECS;
            let transient = (self.level - self.prev_level).max(0.0) * 1.25;
            let sample = ((self.level * 0.46
                + self.bass * 0.36
                + self.mid * 0.18
                + transient)
                * self.reactivity)
                .clamp(0.0, 1.0);
            self.trail_head = (self.trail_head + 1) % WAVEFORM_TRAIL_LEN;
            self.trail[self.trail_head] = sample;
        }
    }

    fn sample_trail_raw(&self, frac: f32) -> f32 {
        let f = frac.clamp(0.0, 1.0) * (WAVEFORM_TRAIL_LEN - 1) as f32;
        let idx0 = f.floor() as usize;
        let idx1 = (idx0 + 1).min(WAVEFORM_TRAIL_LEN - 1);
        let t = f - idx0 as f32;
        let pos0 = (self.trail_head + WAVEFORM_TRAIL_LEN - idx0) % WAVEFORM_TRAIL_LEN;
        let pos1 = (self.trail_head + WAVEFORM_TRAIL_LEN - idx1) % WAVEFORM_TRAIL_LEN;
        lerp(self.trail[pos0], self.trail[pos1], t)
    }

    fn sample_trail_smooth(&self, frac: f32) -> f32 {
        let step = 1.5 / (WAVEFORM_TRAIL_LEN - 1) as f32;
        0.25 * self.sample_trail_raw(frac - step)
            + 0.50 * self.sample_trail_raw(frac)
            + 0.25 * self.sample_trail_raw(frac + step)
    }

    /// Altezza normalizzata `0.0..=1.0` della pillola `bar_idx` su `bar_count` totali,
    /// con creste morbide e continue nello stile del visualizer sotto la copertina.
    fn bar_height_norm(&self, bar_idx: usize, bar_count: usize, progress: f32) -> f32 {
        let s = bar_idx as f32;
        let u = if bar_count > 1 {
            s / (bar_count - 1) as f32
        } else {
            0.5
        };

        // Animazione costante morbida e fluida (creste dolci larghe ~7-10 pillole)
        let w1 = (s * 0.44 - self.phase * 1.9).sin() * 0.5 + 0.5;
        let w2 = (s * 0.23 + self.phase * 1.15 + 1.0).sin() * 0.5 + 0.5;
        let idle_wave = w1 * 0.65 + w2 * 0.35;
        let idle_h = 0.10 + idle_wave * 0.36;

        // Movimento adattivo all'audio: stesse creste morbide guidate da bande e inviluppo reale
        let dist_head = (u - progress.clamp(0.0, 1.0)).abs().clamp(0.0, 1.0);
        let trail_val = self.sample_trail_smooth(dist_head * 0.72);
        let swell = (s * 0.24 - self.phase * 1.5 + 2.0).sin() * 0.5 + 0.5;
        let ripple = (s * 0.48 - self.phase * 2.8).sin() * 0.5 + 0.5;
        let sub_ripple = (s * 0.72 + self.phase * 3.8 + 0.9).sin() * 0.5 + 0.5;

        let band_drive = (self.bass * (0.42 + 0.58 * swell) * 0.62
            + self.mid * (0.35 + 0.65 * ripple) * 0.40
            + self.treble * (0.30 + 0.70 * sub_ripple) * 0.22)
            .clamp(0.0, 1.15);
        let head_boost = 1.0 + 0.16 * (-dist_head * 4.5).exp();
        let reactive_drive = ((band_drive * 0.68
            + trail_val * (0.55 + 0.45 * ripple) * 0.52)
            * head_boost)
            .clamp(0.0, 1.0);
        let reactive_h = (0.08 + reactive_drive * 0.92).clamp(0.08, 1.0);

        lerp(idle_h, reactive_h, self.reactivity).clamp(0.0, 1.0)
    }
}

const NORMAL_MIN_WINDOW_SIZE: Vec2 = Vec2::new(640.0, 420.0);
const MINI_MIN_WINDOW_SIZE: Vec2 = Vec2::new(260.0, 146.0);
const MINI_DEFAULT_WIDTH: f32 = 420.0;
const MINI_AUDIO_SIZE: Vec2 = Vec2::new(360.0, 152.0);

const FONT_GOOGLE_SANS_REGULAR: &[u8] = include_bytes!("../assets/fonts/GoogleSans-Regular.ttf");
const FONT_GOOGLE_SANS_MEDIUM: &[u8] = include_bytes!("../assets/fonts/GoogleSans-Medium.ttf");
const FONT_GOOGLE_SANS_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/GoogleSans-SemiBold.ttf");
const FONT_MATERIAL_SYMBOLS: &[u8] = include_bytes!("../assets/fonts/MaterialSymbolsRounded.ttf");

pub(crate) fn font_medium(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("medium".into()))
}

pub(crate) fn font_semibold(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("semibold".into()))
}

pub fn configure_theme(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::empty();
    fonts.font_data.insert(
        "google_sans_regular".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(FONT_GOOGLE_SANS_REGULAR)),
    );
    fonts.font_data.insert(
        "google_sans_medium".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(FONT_GOOGLE_SANS_MEDIUM)),
    );
    fonts.font_data.insert(
        "google_sans_semibold".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(FONT_GOOGLE_SANS_SEMIBOLD)),
    );
    fonts.font_data.insert(
        "material_symbols".to_owned(),
        std::sync::Arc::new(egui::FontData::from_static(FONT_MATERIAL_SYMBOLS)),
    );
    fonts.families.insert(
        egui::FontFamily::Name("icons".into()),
        vec!["material_symbols".to_owned()],
    );
    fonts.families.insert(
        egui::FontFamily::Proportional,
        vec!["google_sans_regular".to_owned()],
    );
    fonts.families.insert(
        egui::FontFamily::Monospace,
        vec!["google_sans_regular".to_owned()],
    );
    fonts.families.insert(
        egui::FontFamily::Name("medium".into()),
        vec![
            "google_sans_medium".to_owned(),
            "google_sans_regular".to_owned(),
        ],
    );
    fonts.families.insert(
        egui::FontFamily::Name("semibold".into()),
        vec![
            "google_sans_semibold".to_owned(),
            "google_sans_regular".to_owned(),
        ],
    );

    ctx.set_fonts(fonts);

    ctx.options_mut(|opts| {
        opts.zoom_with_keyboard = false;
    });

    ctx.tessellation_options_mut(|opts| {
        opts.feathering = true;
        opts.round_text_to_pixels = true;
        opts.round_line_segments_to_pixels = true;
        opts.round_rects_to_pixels = true;
    });

    let mut visuals = egui::Visuals::dark();
    visuals.panel_fill = BG_CINEMA;
    visuals.window_fill = Color32::from_rgb(16, 18, 26);
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.selection.bg_fill = ACCENT_ORANGE;
    ctx.set_visuals(visuals);
}

pub(crate) fn with_alpha(c: Color32, alpha: f32) -> Color32 {
    let a = ((c.a() as f32) * alpha.clamp(0.0, 1.0)).round() as u8;
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), a)
}

fn ease_out_cubic(t: f32) -> f32 {
    let u = 1.0 - t.clamp(0.0, 1.0);
    1.0 - u * u * u
}

fn smoothstep(t: f32) -> f32 {
    let x = t.clamp(0.0, 1.0);
    x * x * (3.0 - 2.0 * x)
}

pub(crate) fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[derive(Clone, Copy)]
pub(crate) struct GlassBackdrop {
    pub blur_tex_id: egui::TextureId,
    pub video_rect: Rect,
}

fn build_frosted_glass_shapes(
    rect: Rect,
    rounding: f32,
    alpha: f32,
    intensity: f32,
    backdrop: Option<GlassBackdrop>,
) -> Vec<egui::Shape> {
    let mut shapes: Vec<egui::Shape> = Vec::with_capacity(5);
    let r = CornerRadius::same(rounding.round().clamp(0.0, 255.0) as u8);
    let k = intensity.clamp(0.0, 1.0);

    // 1. Ombra morbida uniforme
    let shadow = Shadow {
        offset: [0, 10],
        blur: 28,
        spread: 0,
        color: with_alpha(Color32::from_rgba_unmultiplied(0, 0, 0, 155), alpha),
    };
    shapes.push(egui::Shape::Rect(shadow.as_shape(rect, r)));

    // 2. Backdrop video sfocato reale (solo se il video copre almeno in parte la pillola)
    let mut has_blur = false;
    if let Some(bg) = backdrop {
        if bg.video_rect.width() > 1.0
            && bg.video_rect.height() > 1.0
            && bg.video_rect.intersects(rect)
            && k > 0.05
        {
            let u0 = ((rect.left() - bg.video_rect.left()) / bg.video_rect.width()).clamp(0.0, 1.0);
            let v0 = ((rect.top() - bg.video_rect.top()) / bg.video_rect.height()).clamp(0.0, 1.0);
            let u1 =
                ((rect.right() - bg.video_rect.left()) / bg.video_rect.width()).clamp(0.0, 1.0);
            let v1 =
                ((rect.bottom() - bg.video_rect.top()) / bg.video_rect.height()).clamp(0.0, 1.0);

            if u1 > u0 + 0.002 && v1 > v0 + 0.002 {
                let uv = Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1));
                let blur_alpha = lerp(0.0, 0.85, k) * alpha;
                let tint = with_alpha(Color32::from_rgba_unmultiplied(220, 226, 238, 255), blur_alpha);
                shapes.push(egui::Shape::Rect(
                    egui::epaint::RectShape::filled(rect, r, tint)
                        .with_texture(bg.blur_tex_id, uv),
                ));
                has_blur = true;
            }
        }
    }

    // 3. Strato vetro satinato uniforme (Frosted Glass)
    let base_a = if has_blur {
        lerp(232.0, 148.0, k)
    } else {
        lerp(238.0, 196.0, k)
    } as u8;
    shapes.push(egui::Shape::rect_filled(
        rect,
        r,
        with_alpha(Color32::from_rgba_unmultiplied(16, 19, 28, base_a), alpha),
    ));

    // Leggero velo satinato opaco uniforme (effetto vetro smerigliato)
    if k > 0.02 {
        let frost_a = lerp(4.0, 16.0, k) as u8;
        shapes.push(egui::Shape::rect_filled(
            rect,
            r,
            with_alpha(Color32::from_rgba_unmultiplied(215, 222, 240, frost_a), alpha),
        ));
    }

    // 4. Singolo bordo sottile e uniforme (nessun doppio bordo o linea separata)
    shapes.push(egui::Shape::rect_stroke(
        rect,
        r,
        Stroke::new(
            1.0_f32,
            with_alpha(
                Color32::from_rgba_unmultiplied(255, 255, 255, lerp(30.0, 56.0, k) as u8),
                alpha,
            ),
        ),
        StrokeKind::Inside,
    ));

    shapes
}

pub(crate) fn paint_frosted_glass_surface(
    painter: &egui::Painter,
    rect: Rect,
    rounding: f32,
    alpha: f32,
    intensity: f32,
    backdrop: Option<GlassBackdrop>,
) {
    for shape in build_frosted_glass_shapes(rect, rounding, alpha, intensity, backdrop) {
        painter.add(shape);
    }
}

fn show_frosted_glass_pill<R>(
    ui: &mut egui::Ui,
    rounding: u8,
    margin_x: i8,
    margin_y: i8,
    alpha: f32,
    intensity: f32,
    backdrop: Option<GlassBackdrop>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> egui::InnerResponse<R> {
    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let inner = egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(margin_x, margin_y))
        .show(ui, add_contents);
    let shapes = build_frosted_glass_shapes(
        inner.response.rect,
        rounding as f32,
        alpha,
        intensity,
        backdrop,
    );
    ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
    inner
}

/// Genera una versione compatta e molto sfocata (64x36) dal frame NV12/P010 per il Frosted Glass.
fn make_frosted_backdrop_image(
    nv12: &[u8],
    src_w: usize,
    src_h: usize,
    color: &VideoColorInfo,
    tone_mapping: ToneMappingMode,
) -> egui::ColorImage {
    const W: usize = 64;
    const H: usize = 36;
    let mut buf = vec![[0.0_f32; 3]; W * H];

    let is_10bit = color.is_10bit;
    let bps = if is_10bit { 2usize } else { 1usize };
    let y_len = src_w * src_h * bps;
    let uv_w = src_w / 2;
    let uv_h = src_h / 2;
    let uv_len = uv_w * uv_h * 2 * bps;
    if src_w >= 2 && src_h >= 2 && nv12.len() >= y_len + uv_len {
        for y in 0..H {
            let sy = (y * src_h / H).min(src_h - 1);
            let uvy = (sy / 2).min(uv_h - 1);
            for x in 0..W {
                let sx = (x * src_w / W).min(src_w - 1);
                let uvx = (sx / 2).min(uv_w - 1);
                let (raw_y, raw_u, raw_v) = if is_10bit {
                    let yi = (sy * src_w + sx) * 2;
                    let uvi = y_len + (uvy * uv_w + uvx) * 4;
                    let y16 = u16::from_le_bytes([nv12[yi], nv12[yi + 1]]) as f32 / 65535.0;
                    let u16v = u16::from_le_bytes([nv12[uvi], nv12[uvi + 1]]) as f32 / 65535.0;
                    let v16v = u16::from_le_bytes([nv12[uvi + 2], nv12[uvi + 3]]) as f32 / 65535.0;
                    (y16, u16v, v16v)
                } else {
                    let yi = sy * src_w + sx;
                    let uvi = y_len + (uvy * uv_w + uvx) * 2;
                    (
                        nv12[yi] as f32 / 255.0,
                        nv12[uvi] as f32 / 255.0,
                        nv12[uvi + 1] as f32 / 255.0,
                    )
                };
                let srgb = yuv_sample_to_srgb(raw_y, raw_u, raw_v, color, tone_mapping);
                buf[y * W + x] = [srgb[0] * 255.0, srgb[1] * 255.0, srgb[2] * 255.0];
            }
        }
    }

    // 4 passaggi di box blur 3x3 -> sfocatura smerigliata morbida e uniforme
    let mut tmp = vec![[0.0_f32; 3]; W * H];
    for _ in 0..4 {
        for y in 0..H {
            for x in 0..W {
                let mut sum = [0.0_f32; 3];
                let mut cnt = 0.0_f32;
                for dy in -1_isize..=1 {
                    let ny = (y as isize + dy).clamp(0, (H - 1) as isize) as usize;
                    for dx in -1_isize..=1 {
                        let nx = (x as isize + dx).clamp(0, (W - 1) as isize) as usize;
                        let p = buf[ny * W + nx];
                        sum[0] += p[0];
                        sum[1] += p[1];
                        sum[2] += p[2];
                        cnt += 1.0;
                    }
                }
                tmp[y * W + x] = [sum[0] / cnt, sum[1] / cnt, sum[2] / cnt];
            }
        }
        std::mem::swap(&mut buf, &mut tmp);
    }

    let mut out = vec![0_u8; W * H * 4];
    for (i, [r, g, b]) in buf.into_iter().enumerate() {
        let o = i * 4;
        out[o] = r.clamp(0.0, 255.0) as u8;
        out[o + 1] = g.clamp(0.0, 255.0) as u8;
        out[o + 2] = b.clamp(0.0, 255.0) as u8;
        out[o + 3] = 255;
    }

    egui::ColorImage::from_rgba_unmultiplied([W, H], &out)
}

#[derive(Clone, Copy)]
enum FeedbackKind {
    Play,
    Pause,
    SkipBack,
    SkipForward,
    Volume(f32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HudPopover {
    None,
    Speed,
    Equalizer,
    Image,
    Chapters,
    Subtitles,
    Playlist,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum AspectRatio {
    Auto,
    R16_9,
    R4_3,
    R21_9,
    R1_1,
    Stretch,
}

impl AspectRatio {
    const ALL: [Self; 6] = [
        Self::Auto,
        Self::R16_9,
        Self::R4_3,
        Self::R21_9,
        Self::R1_1,
        Self::Stretch,
    ];

    fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto",
            Self::R16_9 => "16:9",
            Self::R4_3 => "4:3",
            Self::R21_9 => "21:9",
            Self::R1_1 => "1:1",
            Self::Stretch => "Stretch",
        }
    }

    fn ratio(self) -> Option<f32> {
        match self {
            Self::Auto | Self::Stretch => None,
            Self::R16_9 => Some(16.0 / 9.0),
            Self::R4_3 => Some(4.0 / 3.0),
            Self::R21_9 => Some(21.0 / 9.0),
            Self::R1_1 => Some(1.0),
        }
    }

    fn next(self) -> Self {
        let idx = Self::ALL.iter().position(|&a| a == self).unwrap_or(0);
        Self::ALL[(idx + 1) % Self::ALL.len()]
    }
}

#[derive(Clone, Copy, PartialEq)]
struct ImageControls {
    brightness: f32, // -0.5..=0.5 (default 0.0)
    contrast: f32,   //  0.5..=1.5 (default 1.0)
    zoom: f32,       //  1.0..=5.0 (default 1.0)
    pan: Vec2,       //  normalized offset in video UV space, (0, 0) = centered
    aspect_ratio: AspectRatio,
}

impl Default for ImageControls {
    fn default() -> Self {
        Self {
            brightness: 0.0,
            contrast: 1.0,
            zoom: VIDEO_ZOOM_MIN,
            pan: Vec2::ZERO,
            aspect_ratio: AspectRatio::Auto,
        }
    }
}

impl ImageControls {
    fn is_zoomed(&self) -> bool {
        self.zoom > VIDEO_ZOOM_MIN + 0.005
    }

    fn reset_zoom(&mut self) {
        self.zoom = VIDEO_ZOOM_MIN;
        self.pan = Vec2::ZERO;
    }

    fn is_default(&self) -> bool {
        self.brightness.abs() < 0.005
            && (self.contrast - 1.0).abs() < 0.005
            && !self.is_zoomed()
            && self.aspect_ratio == AspectRatio::Auto
    }
}

struct TimelineHover {
    secs: f64,
    pointer_x: f32,
    bar_top: f32,
    active_t: f32,
}

fn chapter_index_at(chapters: &[Chapter], secs: f64) -> Option<usize> {
    if chapters.is_empty() {
        return None;
    }
    let idx = chapters.partition_point(|c| c.start_secs <= secs + 0.001);
    if idx == 0 {
        None
    } else {
        Some(idx - 1)
    }
}

fn compute_video_rect(
    full_rect: Rect,
    vw: usize,
    vh: usize,
    display_aspect: Option<f64>,
    aspect: AspectRatio,
) -> Rect {
    let avail = full_rect.size();
    if avail.x <= 1.0 || avail.y <= 1.0 || vw == 0 || vh == 0 {
        return full_rect;
    }
    if aspect == AspectRatio::Stretch {
        return full_rect;
    }
    let target_ratio = match aspect.ratio() {
        Some(r) => r,
        None => display_aspect
            .filter(|&d| d.is_finite() && d > 0.1 && d < 10.0)
            .map(|d| d as f32)
            .unwrap_or_else(|| vw as f32 / vh as f32),
    };
    let avail_ratio = avail.x / avail.y;
    let display_size = if avail_ratio > target_ratio {
        Vec2::new(avail.y * target_ratio, avail.y)
    } else {
        Vec2::new(avail.x, avail.x / target_ratio)
    };
    Rect::from_center_size(full_rect.center(), display_size)
}

fn step_video_zoom(current: f32, steps: i32) -> f32 {
    let mut z = current.clamp(VIDEO_ZOOM_MIN, VIDEO_ZOOM_MAX);
    if steps == 0 {
        return z;
    }
    let dir = steps.signum();
    for _ in 0..steps.unsigned_abs() {
        let step_pct: i32 = if (dir > 0 && z >= 2.0 - 0.001) || (dir < 0 && z > 2.0 + 0.001) {
            25
        } else {
            10
        };
        let pct = (z * 100.0).round() as i32;
        let next_pct = if dir > 0 {
            ((pct / step_pct) + 1) * step_pct
        } else if pct % step_pct == 0 {
            pct - step_pct
        } else {
            (pct / step_pct) * step_pct
        };
        z = (next_pct as f32 / 100.0).clamp(VIDEO_ZOOM_MIN, VIDEO_ZOOM_MAX);
    }
    z
}

fn clamp_video_pan(pan: Vec2, base_rect: Rect, stage_rect: Rect, zoom: f32) -> Vec2 {
    let z = zoom.clamp(VIDEO_ZOOM_MIN, VIDEO_ZOOM_MAX);
    if z <= VIDEO_ZOOM_MIN + 0.001 {
        return Vec2::ZERO;
    }
    let zoomed_size = base_rect.size() * z;
    let max_x = if zoomed_size.x > stage_rect.width() + 0.5 && zoomed_size.x > 1.0 {
        ((zoomed_size.x - stage_rect.width()) * 0.5) / zoomed_size.x
    } else {
        0.0
    };
    let max_y = if zoomed_size.y > stage_rect.height() + 0.5 && zoomed_size.y > 1.0 {
        ((zoomed_size.y - stage_rect.height()) * 0.5) / zoomed_size.y
    } else {
        0.0
    };
    Vec2::new(pan.x.clamp(-max_x, max_x), pan.y.clamp(-max_y, max_y))
}

fn compute_zoomed_video_rect(base_rect: Rect, stage_rect: Rect, zoom: f32, pan: Vec2) -> Rect {
    let z = zoom.clamp(VIDEO_ZOOM_MIN, VIDEO_ZOOM_MAX);
    let zoomed_size = base_rect.size() * z;
    let clamped_pan = clamp_video_pan(pan, base_rect, stage_rect, z);
    let offset = Vec2::new(clamped_pan.x * zoomed_size.x, clamped_pan.y * zoomed_size.y);
    Rect::from_center_size(stage_rect.center() + offset, zoomed_size)
}

fn zoom_pan_around_anchor(
    old_zoom: f32,
    old_pan: Vec2,
    new_zoom: f32,
    anchor: Pos2,
    base_rect: Rect,
    stage_rect: Rect,
) -> Vec2 {
    let nz = new_zoom.clamp(VIDEO_ZOOM_MIN, VIDEO_ZOOM_MAX);
    if nz <= VIDEO_ZOOM_MIN + 0.001 {
        return Vec2::ZERO;
    }
    let old_virtual = compute_zoomed_video_rect(base_rect, stage_rect, old_zoom, old_pan);
    if old_virtual.width() <= 1.0 || old_virtual.height() <= 1.0 {
        return Vec2::ZERO;
    }
    let u = ((anchor.x - old_virtual.left()) / old_virtual.width()).clamp(0.0, 1.0);
    let v = ((anchor.y - old_virtual.top()) / old_virtual.height()).clamp(0.0, 1.0);
    let new_size = base_rect.size() * nz;
    if new_size.x <= 1.0 || new_size.y <= 1.0 {
        return Vec2::ZERO;
    }
    let new_center_x = anchor.x - (u - 0.5) * new_size.x;
    let new_center_y = anchor.y - (v - 0.5) * new_size.y;
    let raw_pan = Vec2::new(
        (new_center_x - stage_rect.center().x) / new_size.x,
        (new_center_y - stage_rect.center().y) / new_size.y,
    );
    clamp_video_pan(raw_pan, base_rect, stage_rect, nz)
}

fn compute_video_paint_and_uv(virtual_rect: Rect, stage_rect: Rect) -> (Rect, [f32; 4]) {
    let paint_rect = virtual_rect.intersect(stage_rect);
    if !paint_rect.is_positive() || virtual_rect.width() <= 0.5 || virtual_rect.height() <= 0.5 {
        return (paint_rect, [0.0, 0.0, 1.0, 1.0]);
    }
    let u0 = ((paint_rect.left() - virtual_rect.left()) / virtual_rect.width()).clamp(0.0, 1.0);
    let v0 = ((paint_rect.top() - virtual_rect.top()) / virtual_rect.height()).clamp(0.0, 1.0);
    let u1 = ((paint_rect.right() - virtual_rect.left()) / virtual_rect.width()).clamp(0.0, 1.0);
    let v1 = ((paint_rect.bottom() - virtual_rect.top()) / virtual_rect.height()).clamp(0.0, 1.0);
    (paint_rect, [u0, v0, u1, v1])
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct WindowGeometry {
    inner_size: Vec2,
    outer_pos: Option<Pos2>,
    maximized: bool,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct PendingWindowRestore {
    geometry: WindowGeometry,
    wait_exit_fs_frames: u8,
    apply_frames_left: u8,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum RestoreStep {
    Wait,
    Apply(WindowGeometry),
    Done,
}

impl PendingWindowRestore {
    const INITIAL_APPLY_FRAMES: u8 = 4;

    fn new(geometry: WindowGeometry) -> Self {
        Self {
            geometry,
            wait_exit_fs_frames: 24,
            apply_frames_left: Self::INITIAL_APPLY_FRAMES,
        }
    }

    fn step(
        &mut self,
        vp_fullscreen: bool,
        vp_maximized: bool,
        vp_minimized: bool,
        vp_inner_size: Option<Vec2>,
    ) -> RestoreStep {
        if vp_fullscreen && self.wait_exit_fs_frames > 0 {
            self.wait_exit_fs_frames -= 1;
            return RestoreStep::Wait;
        }
        if self.apply_frames_left == 0 {
            return RestoreStep::Done;
        }
        if self.apply_frames_left < Self::INITIAL_APPLY_FRAMES && !vp_minimized {
            let size_ok = if self.geometry.maximized {
                vp_maximized
            } else {
                vp_inner_size.is_some_and(|s| {
                    (s.x - self.geometry.inner_size.x).abs() <= 6.0
                        && (s.y - self.geometry.inner_size.y).abs() <= 6.0
                })
            };
            if size_ok {
                self.apply_frames_left = 0;
                return RestoreStep::Done;
            }
        }
        self.apply_frames_left -= 1;
        RestoreStep::Apply(self.geometry)
    }
}

fn compute_mini_window_size(
    video_size: Option<(usize, usize)>,
    display_aspect: Option<f64>,
    aspect_ratio: AspectRatio,
) -> Vec2 {
    let Some((vw, vh)) = video_size.filter(|&(w, h)| w > 0 && h > 0) else {
        return MINI_AUDIO_SIZE;
    };
    let ar = aspect_ratio
        .ratio()
        .or_else(|| {
            display_aspect
                .filter(|&d| d.is_finite() && d > 0.1 && d < 10.0)
                .map(|d| d as f32)
        })
        .unwrap_or(vw as f32 / vh as f32)
        .clamp(0.55, 2.6);
    if ar >= 1.0 {
        let mut w = MINI_DEFAULT_WIDTH;
        let mut h = (w / ar).round();
        if h < 180.0 {
            h = 180.0;
            w = (h * ar).round().clamp(280.0, 520.0);
        } else if h > 340.0 {
            h = 340.0;
            w = (h * ar).round().clamp(280.0, 520.0);
        }
        Vec2::new(
            w.max(MINI_MIN_WINDOW_SIZE.x),
            h.max(MINI_MIN_WINDOW_SIZE.y),
        )
    } else {
        let h = 360.0;
        let w = (h * ar).round().clamp(MINI_MIN_WINDOW_SIZE.x, 420.0);
        Vec2::new(w, h)
    }
}

fn compute_mini_window_pos(
    mini_size: Vec2,
    outer_rect: Option<Rect>,
    monitor_size: Option<Vec2>,
) -> Option<Pos2> {
    if let Some(mon) = monitor_size {
        let on_primary = outer_rect.is_none_or(|r| {
            let c = r.center();
            c.x >= -16.0 && c.y >= -16.0 && c.x <= mon.x + 16.0 && c.y <= mon.y + 16.0
        });
        if on_primary {
            let x = (mon.x - mini_size.x - 28.0).max(16.0);
            let y = (mon.y - mini_size.y - 68.0).max(16.0);
            return Some(Pos2::new(x, y));
        }
    }
    outer_rect.map(|r| {
        Pos2::new(
            r.right() - mini_size.x - 24.0,
            r.bottom() - mini_size.y - 24.0,
        )
    })
}

fn resize_direction_at(rect: Rect, pos: Pos2, edge: f32) -> Option<egui::ResizeDirection> {
    let left = pos.x <= rect.left() + edge;
    let right = pos.x >= rect.right() - edge;
    let top = pos.y <= rect.top() + edge;
    let bottom = pos.y >= rect.bottom() - edge;

    match (left, right, top, bottom) {
        (true, _, true, _) => Some(egui::ResizeDirection::NorthWest),
        (_, true, true, _) => Some(egui::ResizeDirection::NorthEast),
        (true, _, _, true) => Some(egui::ResizeDirection::SouthWest),
        (_, true, _, true) => Some(egui::ResizeDirection::SouthEast),
        (true, _, _, _) => Some(egui::ResizeDirection::West),
        (_, true, _, _) => Some(egui::ResizeDirection::East),
        (_, _, true, _) => Some(egui::ResizeDirection::North),
        (_, _, _, true) => Some(egui::ResizeDirection::South),
        _ => None,
    }
}

#[derive(Default)]
struct BitmapSubtitleCache {
    key: Option<(u64, usize)>,
    canvas_w: u32,
    canvas_h: u32,
    rects: Vec<(egui::TextureHandle, i32, i32, u32, u32)>,
}

impl BitmapSubtitleCache {
    fn clear(&mut self) {
        self.key = None;
        self.canvas_w = 0;
        self.canvas_h = 0;
        self.rects.clear();
    }
}

struct CenterFeedback {
    kind: FeedbackKind,
    started: Instant,
}

#[derive(Clone, Copy)]
enum OsdIcon {
    AudioSync,
    SubtitleSync,
    ResetSync,
    Zoom,
    Resume,
    FrameBack,
    FrameForward,
    Screenshot,
}

struct OsdToast {
    icon: OsdIcon,
    label: String,
    value: String,
    started: Instant,
    duration_secs: f32,
}

struct ResumePrompt {
    position_secs: f64,
    shown_at: Instant,
}

pub struct MediaPlayerApp {
    player: Player,
    media_controls: SystemMediaControls,
    subtitles: SubtitleManager,
    bitmap_sub_cache: BitmapSubtitleCache,
    thumbnails: ThumbnailCache,
    playlist: Playlist,
    track_end_handled: bool,
    updater: UpdateManager,
    settings: AppSettings,
    resume_store: ResumeStore,
    resume_prompt: Option<ResumePrompt>,
    last_resume_save_at: Instant,
    last_resume_saved_pos: Option<f64>,
    osd_toast: Option<OsdToast>,
    settings_open: bool,
    settings_tab: SettingsTab,
    hud_popover: HudPopover,
    last_hud_popover: HudPopover,
    speed_drag: Option<f64>,
    image_controls: ImageControls,
    video_renderer: Arc<Mutex<Nv12GlRenderer>>,
    max_texture_side: Option<u32>,
    screenshot_rx: Option<std::sync::mpsc::Receiver<Result<ScreenshotResult, String>>>,
    video_size: Option<(usize, usize)>,
    video_blur_texture: Option<egui::TextureHandle>,
    ambient_texture: Option<egui::TextureHandle>,
    cover_texture: Option<egui::TextureHandle>,
    cover_palette: Option<[[f32; 3]; 3]>,
    last_video_rect: Option<Rect>,
    logo_texture: Option<egui::TextureHandle>,
    logo_small_texture: Option<egui::TextureHandle>,
    scrub_value: Option<f64>,
    fullscreen: bool,
    fullscreen_from_mini: bool,
    mini_player: bool,
    saved_normal_window: Option<WindowGeometry>,
    saved_mini_window: Option<WindowGeometry>,
    pending_mini_geometry: Option<PendingWindowRestore>,
    pending_normal_geometry: Option<PendingWindowRestore>,
    last_activity: Instant,
    last_pointer_pos: Option<Pos2>,
    hud_alpha: f32,
    hud_hovered: bool,
    vol_swiping: bool,
    vol_scroll_until: Option<Instant>,
    vol_scroll_accum: f32,
    zoom_scroll_accum: f32,
    play_morph: f32, // 0.0 = Play triangle, 1.0 = Pause bars
    audio_energy: f32,
    audio_bass: f32,
    audio_waveform: AudioWaveformState,
    feedback: Option<CenterFeedback>,
    home_enter_at: Option<Instant>,
    started_at: Instant,
}

impl MediaPlayerApp {
    pub fn new(
        ctx: &egui::Context,
        initial_files: Vec<PathBuf>,
        max_texture_side: Option<u32>,
        gpu_interop: bool,
        hwnd: Option<*mut std::ffi::c_void>,
    ) -> Self {
        let now = Instant::now();
        let settings = AppSettings::load();
        let mut player = Player::new();
        if let Some(max_side) = max_texture_side {
            player.set_max_texture_side(max_side);
        }
        player.set_hardware_acceleration(settings.hardware_acceleration);
        player.set_gpu_interop(gpu_interop);
        player.set_volume(settings.default_volume);
        player.set_loop_playback(settings.loop_playback);
        let media_controls = SystemMediaControls::new(hwnd, ctx.clone());

        let (logo_texture, logo_small_texture) =
            if let Ok(img) = image::load_from_memory(crate::APP_ICON_PNG) {
                let load_resized = |name: &str, px: u32| {
                    let resized = img
                        .resize_exact(px, px, image::imageops::FilterType::Lanczos3)
                        .to_rgba8();
                    let size = [resized.width() as usize, resized.height() as usize];
                    let color_image = egui::ColorImage::from_rgba_unmultiplied(size, &resized);
                    ctx.load_texture(
                        name,
                        color_image,
                        egui::TextureOptions::LINEAR
                            .with_mipmap_mode(Some(egui::TextureFilter::Linear)),
                    )
                };
                (
                    Some(load_resized("kino_logo", 152)),
                    Some(load_resized("kino_logo_small", 40)),
                )
            } else {
                (None, None)
            };
        let mut updater = UpdateManager::new();
        updater.check_for_updates(true);
        let initial_repeat = if settings.loop_playback {
            RepeatMode::All
        } else {
            RepeatMode::Off
        };
        let mut video_renderer = Nv12GlRenderer::new();
        video_renderer.set_tone_mapping(settings.hdr_tone_mapping);
        let mut app = Self {
            player,
            media_controls,
            subtitles: SubtitleManager::new(),
            bitmap_sub_cache: BitmapSubtitleCache::default(),
            thumbnails: ThumbnailCache::new(),
            playlist: Playlist::new(initial_repeat),
            track_end_handled: false,
            updater,
            settings,
            resume_store: ResumeStore::load(),
            resume_prompt: None,
            last_resume_save_at: now,
            last_resume_saved_pos: None,
            osd_toast: None,
            settings_open: false,
            settings_tab: SettingsTab::Playback,
            hud_popover: HudPopover::None,
            last_hud_popover: HudPopover::None,
            speed_drag: None,
            image_controls: ImageControls::default(),
            video_renderer: Arc::new(Mutex::new(video_renderer)),
            max_texture_side,
            screenshot_rx: None,
            video_size: None,
            video_blur_texture: None,
            ambient_texture: None,
            cover_texture: None,
            cover_palette: None,
            last_video_rect: None,
            logo_texture,
            logo_small_texture,
            scrub_value: None,
            fullscreen: false,
            fullscreen_from_mini: false,
            mini_player: false,
            saved_normal_window: None,
            saved_mini_window: None,
            pending_mini_geometry: None,
            pending_normal_geometry: None,
            last_activity: now,
            last_pointer_pos: None,
            hud_alpha: 1.0,
            hud_hovered: false,
            vol_swiping: false,
            vol_scroll_until: None,
            vol_scroll_accum: 0.0,
            zoom_scroll_accum: 0.0,
            play_morph: 0.0,
            audio_energy: 0.0,
            audio_bass: 0.0,
            audio_waveform: AudioWaveformState::default(),
            feedback: None,
            home_enter_at: None,
            started_at: now,
        };
        if !initial_files.is_empty() {
            app.open_paths(initial_files, false);
        }
        app
    }

    fn current_glass_backdrop(&self) -> Option<GlassBackdrop> {
        if !self.settings.frosted_blur {
            return None;
        }
        Some(GlassBackdrop {
            blur_tex_id: self.video_blur_texture.as_ref()?.id(),
            video_rect: self.last_video_rect?,
        })
    }

    fn trigger_feedback(&mut self, kind: FeedbackKind) {
        if self.settings.show_center_feedback && self.video_size.is_some() {
            self.feedback = Some(CenterFeedback {
                kind,
                started: Instant::now(),
            });
        }
        self.last_activity = Instant::now();
    }

    fn show_osd_toast(
        &mut self,
        icon: OsdIcon,
        label: impl Into<String>,
        value: impl Into<String>,
        duration_secs: f32,
    ) {
        self.osd_toast = Some(OsdToast {
            icon,
            label: label.into(),
            value: value.into(),
            started: Instant::now(),
            duration_secs,
        });
    }

    fn adjust_audio_delay_with_osd(&mut self, delta_secs: f64) {
        let Some(info) = self.player.media() else {
            return;
        };
        if info.video.is_none() || info.audio.is_none() {
            return;
        }
        let delay = self.player.adjust_audio_delay(delta_secs);
        self.show_osd_toast(
            OsdIcon::AudioSync,
            "Audio sync",
            format_delay_ms(delay),
            OSD_SYNC_DURATION_SECS,
        );
    }

    fn adjust_subtitle_delay_with_osd(&mut self, delta_secs: f64) {
        if self.player.media().is_none() {
            return;
        }
        let delay = self.subtitles.adjust_delay_secs(delta_secs);
        self.bitmap_sub_cache.clear();
        self.show_osd_toast(
            OsdIcon::SubtitleSync,
            "Subtitle sync",
            format_delay_ms(delay),
            OSD_SYNC_DURATION_SECS,
        );
    }

    fn reset_sync_with_osd(&mut self) {
        if self.player.media().is_none() {
            return;
        }
        let had_audio = self.player.audio_delay_secs().abs() > 1e-4;
        let had_sub = self.subtitles.delay_secs().abs() > 1e-4;
        if !had_audio && !had_sub {
            return;
        }
        self.player.set_audio_delay(0.0);
        self.subtitles.set_delay_secs(0.0);
        self.bitmap_sub_cache.clear();
        self.show_osd_toast(
            OsdIcon::ResetSync,
            "Sync reset",
            "0 ms",
            OSD_SYNC_DURATION_SECS,
        );
    }

    fn show_zoom_osd(&mut self) {
        let pct = (self.image_controls.zoom * 100.0).round() as i32;
        self.show_osd_toast(
            OsdIcon::Zoom,
            "Zoom",
            format!("{pct}%"),
            OSD_ZOOM_DURATION_SECS,
        );
    }

    fn reset_video_zoom_with_osd(&mut self) {
        if self.video_size.is_none() || !self.image_controls.is_zoomed() {
            return;
        }
        self.image_controls.reset_zoom();
        self.zoom_scroll_accum = 0.0;
        self.show_zoom_osd();
    }

    fn step_frame_forward(&mut self) {
        if self.video_size.is_none() {
            return;
        }
        self.player.step_forward();
        self.bitmap_sub_cache.clear();
        self.last_activity = Instant::now();
    }

    fn step_frame_backward(&mut self) {
        if self.video_size.is_none() {
            return;
        }
        self.player.step_backward();
        self.bitmap_sub_cache.clear();
        self.last_activity = Instant::now();
    }

    fn capture_clean_screenshot(&mut self, ctx: &egui::Context) {
        let Some((frame_w, frame_h)) = self.video_size else {
            return;
        };
        if self.screenshot_rx.is_some() {
            return;
        }
        let media_path = self.player.media().map(|m| m.path.clone());
        let display_aspect = self
            .player
            .media()
            .and_then(|m| m.video.as_ref())
            .and_then(|v| v.display_aspect);
        let pts = self
            .player
            .current_frame_pts()
            .unwrap_or_else(|| self.player.position_secs());
        let (out_w, out_h) = compute_screenshot_dimensions(
            frame_w as u32,
            frame_h as u32,
            display_aspect,
            self.max_texture_side,
        );
        let dir = screenshots_dir(media_path.as_deref());
        let target_path = build_screenshot_path(&dir, media_path.as_deref(), pts);

        let (gl_tx, gl_rx) = std::sync::mpsc::sync_channel::<Result<CapturedFrame, String>>(1);
        let (done_tx, done_rx) =
            std::sync::mpsc::sync_channel::<Result<ScreenshotResult, String>>(1);
        self.video_renderer
            .lock()
            .unwrap()
            .request_screenshot(out_w, out_h, gl_tx);

        std::thread::spawn(move || {
            let outcome = match gl_rx.recv() {
                Ok(Ok(captured)) => save_screenshot_png(captured, target_path),
                Ok(Err(err)) => Err(err),
                Err(_) => Err("Capture canceled.".to_owned()),
            };
            let _ = done_tx.send(outcome);
        });

        self.screenshot_rx = Some(done_rx);
        ctx.request_repaint();
    }

    fn pan_video_by_pixels(&mut self, stage_rect: Rect, base_rect: Rect, delta: Vec2) {
        if !self.image_controls.is_zoomed() {
            return;
        }
        let zoomed_size = base_rect.size() * self.image_controls.zoom;
        if zoomed_size.x <= 1.0 || zoomed_size.y <= 1.0 {
            return;
        }
        let next_pan = self.image_controls.pan
            + Vec2::new(delta.x / zoomed_size.x, delta.y / zoomed_size.y);
        self.image_controls.pan =
            clamp_video_pan(next_pan, base_rect, stage_rect, self.image_controls.zoom);
    }

    fn handle_video_zoom_input(
        &mut self,
        ctx: &egui::Context,
        stage_rect: Rect,
        base_rect: Rect,
    ) {
        if self.video_size.is_none() || self.settings_open {
            self.zoom_scroll_accum = 0.0;
            return;
        }
        if self.hud_popover != HudPopover::None && self.hud_hovered {
            return;
        }

        let mut wheel_steps: i32 = 0;
        let mut pinch_factor: f32 = 1.0;
        let mut saw_zoom_input = false;
        let mut pointer_pos: Option<Pos2> = None;

        ctx.input(|i| {
            pointer_pos = i.pointer.hover_pos();
            for ev in &i.events {
                match ev {
                    egui::Event::MouseWheel {
                        unit,
                        delta,
                        modifiers,
                    } => {
                        let ctrl_held = if cfg!(target_os = "macos") {
                            modifiers.command || modifiers.ctrl
                        } else {
                            modifiers.ctrl
                        };
                        if !ctrl_held || modifiers.alt || delta.y.abs() <= f32::EPSILON {
                            continue;
                        }
                        saw_zoom_input = true;
                        match unit {
                            egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                                self.zoom_scroll_accum = 0.0;
                                wheel_steps += if delta.y > 0.0 { 1 } else { -1 };
                            }
                            egui::MouseWheelUnit::Point => {
                                if self.zoom_scroll_accum != 0.0
                                    && self.zoom_scroll_accum.signum() != delta.y.signum()
                                {
                                    self.zoom_scroll_accum = 0.0;
                                }
                                self.zoom_scroll_accum += delta.y;
                                const POINT_STEP: f32 = 24.0;
                                while self.zoom_scroll_accum >= POINT_STEP {
                                    self.zoom_scroll_accum -= POINT_STEP;
                                    wheel_steps += 1;
                                }
                                while self.zoom_scroll_accum <= -POINT_STEP {
                                    self.zoom_scroll_accum += POINT_STEP;
                                    wheel_steps -= 1;
                                }
                            }
                        }
                    }
                    egui::Event::Zoom(factor) if factor.is_finite() && *factor > 0.0 => {
                        if (*factor - 1.0).abs() > 1e-4 {
                            saw_zoom_input = true;
                            pinch_factor *= *factor;
                        }
                    }
                    _ => {}
                }
            }
        });

        if !saw_zoom_input {
            return;
        }

        let old_zoom = self.image_controls.zoom;
        let old_pan = self.image_controls.pan;
        let mut new_zoom = old_zoom;
        if wheel_steps != 0 {
            new_zoom = step_video_zoom(new_zoom, wheel_steps);
        }
        if (pinch_factor - 1.0).abs() > 1e-4 {
            new_zoom = (new_zoom * pinch_factor).clamp(VIDEO_ZOOM_MIN, VIDEO_ZOOM_MAX);
            if new_zoom < VIDEO_ZOOM_MIN + 0.01 {
                new_zoom = VIDEO_ZOOM_MIN;
            }
        }

        if wheel_steps != 0 || (pinch_factor - 1.0).abs() > 1e-4 {
            let anchor = pointer_pos
                .filter(|p| stage_rect.contains(*p))
                .unwrap_or_else(|| stage_rect.center());
            self.image_controls.pan = zoom_pan_around_anchor(
                old_zoom,
                old_pan,
                new_zoom,
                anchor,
                base_rect,
                stage_rect,
            );
            self.image_controls.zoom = new_zoom;
            self.show_zoom_osd();
            ctx.request_repaint();
        }
    }

    fn save_resume_position(&mut self, force: bool) {
        if self.settings.resume_playback == ResumePlaybackMode::Off {
            return;
        }
        // Non sovrascrivere la posizione salvata finché il banner di ripresa è in attesa di risposta
        if self.resume_prompt.is_some() {
            return;
        }
        let Some((path, dur)) = self.player.media().and_then(|m| {
            let dur = m.duration_secs?;
            (m.video.is_some() && dur > MIN_RESUME_DURATION_SECS).then(|| (m.path.clone(), dur))
        }) else {
            return;
        };
        if matches!(self.player.state(), PlayerState::Idle | PlayerState::Error(_)) {
            return;
        }
        let pos = self.player.position_secs();
        let now = Instant::now();
        if !force {
            if now.duration_since(self.last_resume_save_at).as_secs_f32()
                < RESUME_AUTOSAVE_INTERVAL_SECS
            {
                return;
            }
            if let Some(prev) = self.last_resume_saved_pos {
                if (pos - prev).abs() < 2.0 {
                    return;
                }
            }
        }
        self.last_resume_save_at = now;
        self.last_resume_saved_pos = Some(pos);
        if self.resume_store.record(&path, pos, dur) {
            self.resume_store.save();
        }
    }

    fn clear_current_resume_position(&mut self) {
        if let Some(path) = self.player.media().map(|m| m.path.clone()) {
            if self.resume_store.clear(&path) {
                self.resume_store.save();
            }
        }
        self.last_resume_saved_pos = None;
    }

    fn accept_resume_prompt(&mut self) {
        let Some(prompt) = self.resume_prompt.take() else {
            return;
        };
        let target = prompt.position_secs;
        self.player.seek(target);
        self.last_resume_saved_pos = Some(target);
        self.last_resume_save_at = Instant::now();
        self.show_osd_toast(
            OsdIcon::Resume,
            "Resumed at",
            format_time(target),
            OSD_RESUME_DURATION_SECS,
        );
        self.last_activity = Instant::now();
    }

    fn dismiss_resume_prompt(&mut self, clear_saved: bool) {
        if self.resume_prompt.take().is_none() {
            return;
        }
        if clear_saved {
            self.clear_current_resume_position();
        }
        self.last_resume_save_at = Instant::now();
        self.last_activity = Instant::now();
    }

    fn seek_and_track(&mut self, target_secs: f64) {
        self.resume_prompt = None;
        self.player.seek(target_secs);
        self.save_resume_position(true);
    }

    fn sync_loop_playback(&mut self) {
        self.player
            .set_loop_playback(self.playlist.should_loop_current_track());
    }

    fn open_paths(&mut self, paths: Vec<PathBuf>, append: bool) {
        let items = expand_paths(&paths);
        if items.is_empty() {
            return;
        }
        if append && !self.playlist.is_empty() {
            self.playlist.append_items(items);
            self.sync_loop_playback();
            self.last_activity = Instant::now();
            return;
        }
        let first_path = items[0].path.clone();
        self.playlist.set_items(items, 0);
        self.open_media_file(first_path);
    }

    fn open_media_file(&mut self, path: PathBuf) {
        self.save_resume_position(true);
        self.resume_prompt = None;
        self.osd_toast = None;
        self.last_resume_saved_pos = None;
        self.last_resume_save_at = Instant::now();
        self.home_enter_at = None;
        self.video_size = None;
        self.video_renderer.lock().unwrap().clear();
        self.video_blur_texture = None;
        self.ambient_texture = None;
        self.cover_texture = None;
        self.cover_palette = None;
        self.bitmap_sub_cache.clear();
        self.thumbnails.reset();
        self.image_controls.aspect_ratio = AspectRatio::Auto;
        self.image_controls.reset_zoom();
        self.zoom_scroll_accum = 0.0;
        if self.hud_popover == HudPopover::Chapters {
            self.hud_popover = HudPopover::None;
        }
        self.last_video_rect = None;
        self.scrub_value = None;
        self.audio_waveform.reset();
        self.track_end_handled = false;
        self.last_activity = Instant::now();

        let auto_resume_pos = if self.settings.resume_playback == ResumePlaybackMode::Auto {
            self.resume_store.peek(&path)
        } else {
            None
        };
        self.player.open_at(
            path,
            auto_resume_pos.unwrap_or(0.0),
            self.settings.autoplay_on_open,
        );
        if let Some(info) = self.player.media().cloned() {
            self.cover_palette = info.cover_art.as_ref().map(|c| c.palette);
            self.subtitles.reset_for_media(&info);
            self.media_controls.update_media(Some(&info));
            self.playlist
                .update_current_metadata(info.header_label(), info.duration_secs);
            if info.video.is_some() {
                if let Some(dur) = info.duration_secs.filter(|&d| d > 0.0) {
                    self.thumbnails.set_media(Some(&info.path), dur);
                    if dur > MIN_RESUME_DURATION_SECS {
                        match self.settings.resume_playback {
                            ResumePlaybackMode::Auto => {
                                if let Some(saved) = auto_resume_pos {
                                    let actual = self.player.position_secs();
                                    if actual >= 4.0 {
                                        self.last_resume_saved_pos = Some(actual);
                                        self.show_osd_toast(
                                            OsdIcon::Resume,
                                            "Resumed at",
                                            format_time(saved),
                                            OSD_RESUME_DURATION_SECS,
                                        );
                                    }
                                }
                            }
                            ResumePlaybackMode::Ask => {
                                if let Some(saved) = self.resume_store.get(&info.path, dur) {
                                    self.resume_prompt = Some(ResumePrompt {
                                        position_secs: saved,
                                        shown_at: Instant::now(),
                                    });
                                }
                            }
                            ResumePlaybackMode::Off => {}
                        }
                    } else if auto_resume_pos.is_some() {
                        self.player.seek(0.0);
                        if self.resume_store.clear(&info.path) {
                            self.resume_store.save();
                        }
                    }
                }
            } else if self.hud_popover == HudPopover::Image {
                self.hud_popover = HudPopover::None;
            }
        } else {
            self.subtitles.clear();
            self.media_controls.update_media(None);
        }
        self.sync_loop_playback();
        self.play_morph = if self.player.is_playing() { 1.0 } else { 0.0 };
    }

    fn open_file(&mut self, path: PathBuf) {
        self.open_paths(vec![path], false);
    }

    fn play_playlist_index(&mut self, idx: usize) {
        if let Some(path) = self.playlist.select(idx) {
            self.open_media_file(path);
        }
    }

    fn play_next_track(&mut self) {
        if let Some(path) = self.playlist.next_manual() {
            self.open_media_file(path);
        }
    }

    fn play_prev_track(&mut self) {
        if let Some(path) = self.playlist.prev_manual() {
            self.open_media_file(path);
        }
    }

    fn return_to_home(&mut self, ctx: &egui::Context) {
        self.save_resume_position(true);
        self.resume_prompt = None;
        self.osd_toast = None;
        self.last_resume_saved_pos = None;
        self.player.close();
        self.media_controls.update_media(None);
        self.subtitles.clear();
        self.bitmap_sub_cache.clear();
        self.thumbnails.reset();
        self.playlist.clear();
        self.track_end_handled = false;
        self.video_size = None;
        self.image_controls = ImageControls::default();
        self.zoom_scroll_accum = 0.0;
        {
            let mut r = self.video_renderer.lock().unwrap();
            r.set_image_adjust(0.0, 1.0);
            r.clear();
        }
        self.video_blur_texture = None;
        self.ambient_texture = None;
        self.cover_texture = None;
        self.cover_palette = None;
        self.last_video_rect = None;
        self.scrub_value = None;
        self.speed_drag = None;
        self.hud_popover = HudPopover::None;
        self.last_hud_popover = HudPopover::None;
        self.feedback = None;
        self.play_morph = 0.0;
        self.audio_energy = 0.0;
        self.audio_bass = 0.0;
        self.audio_waveform.reset();
        self.hud_hovered = false;
        self.hud_alpha = 1.0;
        self.home_enter_at = Some(Instant::now());
        if self.fullscreen {
            self.exit_fullscreen(ctx);
        }
        if self.mini_player {
            self.exit_mini_player(ctx);
        }
    }

    fn pick_and_open_file(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Kino — Open media or playlist")
            .pick_files()
        {
            if !paths.is_empty() {
                self.open_paths(paths, false);
            }
        }
    }

    fn pick_and_add_to_playlist(&mut self) {
        if let Some(paths) = rfd::FileDialog::new()
            .set_title("Kino — Add to playlist")
            .pick_files()
        {
            if !paths.is_empty() {
                self.open_paths(paths, true);
            }
        }
    }

    fn pick_and_save_playlist(&mut self) {
        if self.playlist.is_empty() {
            return;
        }
        if let Some(mut path) = rfd::FileDialog::new()
            .set_title("Kino — Save playlist")
            .add_filter("M3U8 Playlist", &["m3u8"])
            .set_file_name("playlist.m3u8")
            .save_file()
        {
            if path.extension().is_none() {
                path.set_extension("m3u8");
            }
            let _ = save_m3u8(&path, self.playlist.items());
            self.last_activity = Instant::now();
        }
    }

    fn pick_and_load_subtitle(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .set_title("Kino — Load subtitle file")
            .add_filter("Subtitles", &["srt", "vtt", "ass", "ssa", "sup", "idx"])
            .pick_file()
        {
            let media_path = self.player.media().map(|m| m.path.as_path());
            let _ = self.subtitles.load_external_file(path, media_path);
            self.bitmap_sub_cache.clear();
            self.last_activity = Instant::now();
        }
    }

    fn toggle_play_pause_with_feedback(&mut self) {
        if self.player.media().is_none() {
            return;
        }
        self.player.toggle_play_pause();
        if !self.player.is_playing() {
            self.save_resume_position(true);
        }
        let kind = if self.player.is_playing() {
            FeedbackKind::Play
        } else {
            FeedbackKind::Pause
        };
        self.trigger_feedback(kind);
    }

    fn seek_relative_with_feedback(&mut self, delta: f64) {
        if self.player.media().is_none() {
            return;
        }
        self.resume_prompt = None;
        self.player.seek_relative(delta);
        self.save_resume_position(true);
        self.trigger_feedback(if delta < 0.0 {
            FeedbackKind::SkipBack
        } else {
            FeedbackKind::SkipForward
        });
    }

    fn jump_prev_chapter(&mut self) {
        let Some(chapters) = self.player.media().map(|m| m.chapters.clone()) else {
            return;
        };
        if chapters.is_empty() {
            return;
        }
        let pos = self.player.position_secs();
        let cur = chapter_index_at(&chapters, pos);
        let target_idx = match cur {
            Some(i) if pos - chapters[i].start_secs > 3.0 => i,
            Some(i) if i > 0 => i - 1,
            _ => 0,
        };
        self.seek_and_track(chapters[target_idx].start_secs);
        self.last_activity = Instant::now();
    }

    fn jump_next_chapter(&mut self) {
        let Some(chapters) = self.player.media().map(|m| m.chapters.clone()) else {
            return;
        };
        if chapters.is_empty() {
            return;
        }
        let pos = self.player.position_secs();
        let next_idx = match chapter_index_at(&chapters, pos) {
            Some(i) => i + 1,
            None => 0,
        };
        if let Some(ch) = chapters.get(next_idx) {
            self.seek_and_track(ch.start_secs);
            self.last_activity = Instant::now();
        }
    }

    fn apply_image_controls(&mut self) {
        self.video_renderer
            .lock()
            .unwrap()
            .set_image_adjust(self.image_controls.brightness, self.image_controls.contrast);
    }

    fn normal_restore_geometry(&self) -> WindowGeometry {
        let mut restore = self.saved_normal_window.unwrap_or(WindowGeometry {
            inner_size: Vec2::new(1100.0, 700.0),
            outer_pos: None,
            maximized: false,
        });
        restore.inner_size = restore.inner_size.max(NORMAL_MIN_WINDOW_SIZE);
        restore
    }

    fn apply_normal_window_geometry(&self, ctx: &egui::Context, restore: WindowGeometry) {
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::Normal,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
            NORMAL_MIN_WINDOW_SIZE,
        ));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(
            restore.inner_size.max(NORMAL_MIN_WINDOW_SIZE),
        ));
        if restore.maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(true));
        } else if let Some(pos) = restore.outer_pos {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
    }

    fn exit_fullscreen(&mut self, ctx: &egui::Context) {
        if !self.fullscreen {
            return;
        }
        self.fullscreen = false;
        self.last_activity = Instant::now();
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        if self.fullscreen_from_mini {
            // Entrando in fullscreen dalla mini mode, il WM ha salvato le dimensioni mini come
            // geometria pre-fullscreen: appena esce dal fullscreen ripristiniamo la finestra normale.
            self.fullscreen_from_mini = false;
            let restore = self.normal_restore_geometry();
            self.pending_normal_geometry = Some(PendingWindowRestore::new(restore));
            ctx.request_repaint();
        }
    }

    fn toggle_fullscreen(&mut self, ctx: &egui::Context) {
        if self.fullscreen {
            self.exit_fullscreen(ctx);
            return;
        }
        let from_mini = self.mini_player;
        if from_mini {
            self.save_mini_window_geometry(ctx);
            self.mini_player = false;
            self.pending_mini_geometry = None;
            ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                egui::WindowLevel::Normal,
            ));
            ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
                NORMAL_MIN_WINDOW_SIZE,
            ));
        }
        self.pending_normal_geometry = None;
        self.fullscreen = true;
        self.fullscreen_from_mini = from_mini;
        self.last_activity = Instant::now();
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(true));
    }

    fn save_mini_window_geometry(&mut self, ctx: &egui::Context) {
        let (inner_rect, outer_rect) = ctx.input(|i| {
            let vp = i.viewport();
            (vp.inner_rect, vp.outer_rect)
        });
        if let Some(ir) = inner_rect {
            self.saved_mini_window = Some(WindowGeometry {
                inner_size: ir.size().max(MINI_MIN_WINDOW_SIZE),
                outer_pos: outer_rect.map(|r| r.min),
                maximized: false,
            });
        }
    }

    fn toggle_mini_player(&mut self, ctx: &egui::Context) {
        if self.mini_player {
            self.exit_mini_player(ctx);
        } else {
            self.enter_mini_player(ctx);
        }
    }

    fn enter_mini_player(&mut self, ctx: &egui::Context) {
        if self.mini_player {
            return;
        }
        let (inner_rect, outer_rect, maximized, monitor_size) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.inner_rect,
                vp.outer_rect,
                vp.maximized.unwrap_or(false),
                vp.monitor_size,
            )
        });

        let was_fullscreen = self.fullscreen;
        if !was_fullscreen {
            let inner_size = inner_rect
                .map(|r| r.size())
                .unwrap_or(Vec2::new(1100.0, 700.0));
            self.saved_normal_window = Some(WindowGeometry {
                inner_size: inner_size.max(NORMAL_MIN_WINDOW_SIZE),
                outer_pos: outer_rect.map(|r| r.min),
                maximized,
            });
        }

        if was_fullscreen {
            self.fullscreen = false;
            self.fullscreen_from_mini = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
        if maximized {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(false));
        }
        self.pending_normal_geometry = None;

        self.settings_open = false;
        self.hud_popover = HudPopover::None;
        self.last_hud_popover = HudPopover::None;
        self.speed_drag = None;

        let display_aspect = self
            .player
            .media()
            .and_then(|m| m.video.as_ref())
            .and_then(|v| v.display_aspect);
        let default_size =
            compute_mini_window_size(self.video_size, display_aspect, self.image_controls.aspect_ratio);
        let (target_size, target_pos) = if let Some(saved) = self.saved_mini_window {
            let size = saved.inner_size.max(MINI_MIN_WINDOW_SIZE);
            let pos = saved
                .outer_pos
                .or_else(|| compute_mini_window_pos(size, outer_rect, monitor_size));
            (size, pos)
        } else {
            let pos = compute_mini_window_pos(default_size, outer_rect, monitor_size);
            (default_size, pos)
        };

        self.mini_player = true;
        self.last_activity = Instant::now();
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(MINI_MIN_WINDOW_SIZE));
        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(target_size));
        if let Some(pos) = target_pos {
            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(pos));
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
            egui::WindowLevel::AlwaysOnTop,
        ));
        if was_fullscreen || maximized {
            self.pending_mini_geometry = Some(PendingWindowRestore::new(WindowGeometry {
                inner_size: target_size,
                outer_pos: target_pos,
                maximized: false,
            }));
            ctx.request_repaint();
        }
    }

    fn exit_mini_player(&mut self, ctx: &egui::Context) {
        if !self.mini_player {
            return;
        }
        self.save_mini_window_geometry(ctx);
        self.mini_player = false;
        self.fullscreen_from_mini = false;
        self.pending_mini_geometry = None;
        self.pending_normal_geometry = None;
        self.last_activity = Instant::now();

        let restore = self.normal_restore_geometry();
        self.apply_normal_window_geometry(ctx, restore);
    }

    fn handle_media_control_events(&mut self, ctx: &egui::Context) {
        for event in self.media_controls.poll_events() {
            match event {
                MediaControlEvent::Play => {
                    let was_playing = self.player.is_playing();
                    self.player.play();
                    if !was_playing && self.player.is_playing() {
                        self.trigger_feedback(FeedbackKind::Play);
                    }
                }
                MediaControlEvent::Pause => {
                    let was_playing = self.player.is_playing();
                    self.player.pause();
                    if was_playing && !self.player.is_playing() {
                        self.save_resume_position(true);
                        self.trigger_feedback(FeedbackKind::Pause);
                    }
                }
                MediaControlEvent::Toggle => {
                    self.toggle_play_pause_with_feedback();
                }
                MediaControlEvent::Stop => {
                    self.return_to_home(ctx);
                }
                MediaControlEvent::Next => {
                    if self.playlist.len() > 1 {
                        self.play_next_track();
                    } else {
                        self.seek_relative_with_feedback(self.settings.seek_step_secs);
                    }
                }
                MediaControlEvent::Previous => {
                    if self.playlist.len() > 1 {
                        if self.player.position_secs() > 3.0 {
                            self.seek_and_track(0.0);
                        } else {
                            self.play_prev_track();
                        }
                    } else {
                        self.seek_relative_with_feedback(-self.settings.seek_step_secs);
                    }
                }
                MediaControlEvent::Seek(SeekDirection::Forward) => {
                    self.seek_relative_with_feedback(self.settings.seek_step_secs);
                }
                MediaControlEvent::Seek(SeekDirection::Backward) => {
                    self.seek_relative_with_feedback(-self.settings.seek_step_secs);
                }
                MediaControlEvent::SeekBy(direction, duration) => {
                    let delta = duration.as_secs_f64();
                    let signed = match direction {
                        SeekDirection::Forward => delta,
                        SeekDirection::Backward => -delta,
                    };
                    self.seek_relative_with_feedback(signed);
                }
                MediaControlEvent::SetPosition(MediaPosition(pos)) => {
                    self.seek_and_track(pos.as_secs_f64());
                }
                MediaControlEvent::SetVolume(vol) => {
                    self.player.set_volume(vol.clamp(0.0, 1.0) as f32);
                }
                MediaControlEvent::OpenUri(uri) => {
                    if let Some(path) = file_uri_to_path(&uri) {
                        if path.is_file() {
                            self.open_file(path);
                        }
                    }
                }
                MediaControlEvent::Raise => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
                }
                MediaControlEvent::Quit => {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                _ => {}
            }
        }
    }

    fn handle_drag_and_drop(&mut self, ctx: &egui::Context) {
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if dropped.is_empty() {
            return;
        }
        if dropped.len() == 1 && self.player.media().is_some() && is_subtitle_file(&dropped[0]) {
            let media_path = self.player.media().map(|m| m.path.as_path());
            let _ = self
                .subtitles
                .load_external_file(dropped[0].clone(), media_path);
            self.bitmap_sub_cache.clear();
            self.last_activity = Instant::now();
        } else {
            let append = ctx.input(|i| i.modifiers.shift);
            self.open_paths(dropped, append);
        }
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.wants_keyboard_input() || is_capturing_shortcut(ctx) {
            return;
        }
        let mut toggle_play = false;
        let mut seek_delta: Option<f64> = None;
        let mut frame_step_dir: Option<FrameStepDirection> = None;
        let mut take_screenshot = false;
        let mut vol_delta: Option<f32> = None;
        let mut toggle_mute = false;
        let mut toggle_subtitles = false;
        let mut audio_delay_delta: Option<f64> = None;
        let mut sub_delay_delta: Option<f64> = None;
        let mut reset_sync = false;
        let mut accept_resume = false;
        let mut dismiss_resume = false;
        let mut toggle_playlist = false;
        let mut prev_chapter = false;
        let mut next_chapter = false;
        let mut cycle_aspect = false;
        let mut reset_zoom = false;
        let mut prev_track = false;
        let mut next_track = false;
        let mut toggle_fs = false;
        let mut toggle_mini = false;
        let mut open_dialog = false;
        let mut toggle_settings = false;
        let mut close_settings = false;
        let mut close_window = false;
        let step = self.settings.seek_step_secs;
        let sc = &self.settings.shortcuts;

        ctx.input(|i| {
            if cfg!(target_os = "macos")
                && i.modifiers.command
                && (i.key_pressed(egui::Key::Q) || i.key_pressed(egui::Key::W))
            {
                close_window = true;
                return;
            }
            if shortcut_pressed(i, &sc.settings) {
                toggle_settings = true;
            }
            if i.key_pressed(egui::Key::Escape) {
                if self.settings_open {
                    close_settings = true;
                } else if self.resume_prompt.is_some() {
                    dismiss_resume = true;
                } else if self.hud_popover != HudPopover::None {
                    self.hud_popover = HudPopover::None;
                } else if self.fullscreen {
                    toggle_fs = true;
                } else if self.mini_player {
                    toggle_mini = true;
                }
            }
            if self.settings_open {
                return;
            }
            if self.resume_prompt.is_some()
                && i.key_pressed(egui::Key::Enter)
                && !i.modifiers.ctrl
                && !i.modifiers.alt
                && !i.modifiers.shift
            {
                accept_resume = true;
            }
            if shortcut_pressed(i, &sc.play_pause) {
                toggle_play = true;
            }
            if shortcut_pressed(i, &sc.seek_back) {
                seek_delta = Some(-step);
            }
            if shortcut_pressed(i, &sc.seek_forward) {
                seek_delta = Some(step);
            }
            if shortcut_pressed(i, &sc.frame_back) {
                frame_step_dir = Some(FrameStepDirection::Backward);
            }
            if shortcut_pressed(i, &sc.frame_forward) {
                frame_step_dir = Some(FrameStepDirection::Forward);
            }
            if shortcut_pressed_no_repeat(i, &sc.screenshot) {
                take_screenshot = true;
            }
            if shortcut_pressed(i, &sc.volume_up) {
                vol_delta = Some(0.05);
            }
            if shortcut_pressed(i, &sc.volume_down) {
                vol_delta = Some(-0.05);
            }
            if shortcut_pressed(i, &sc.mute) {
                toggle_mute = true;
            }
            if shortcut_pressed(i, &sc.subtitles) {
                toggle_subtitles = true;
            }
            if shortcut_pressed(i, &sc.audio_delay_plus) {
                audio_delay_delta = Some(AUDIO_DELAY_STEP_SECS);
            }
            if shortcut_pressed(i, &sc.audio_delay_minus) {
                audio_delay_delta = Some(-AUDIO_DELAY_STEP_SECS);
            }
            if shortcut_pressed(i, &sc.subtitle_delay_plus) {
                sub_delay_delta = Some(SUBTITLE_DELAY_STEP_SECS);
            }
            if shortcut_pressed(i, &sc.subtitle_delay_minus) {
                sub_delay_delta = Some(-SUBTITLE_DELAY_STEP_SECS);
            }
            if shortcut_pressed(i, &sc.reset_sync) {
                reset_sync = true;
            }
            if shortcut_pressed(i, &sc.playlist) {
                toggle_playlist = true;
            }
            if shortcut_pressed(i, &sc.prev_chapter) {
                prev_chapter = true;
            }
            if shortcut_pressed(i, &sc.next_chapter) {
                next_chapter = true;
            }
            if shortcut_pressed(i, &sc.aspect_ratio) {
                cycle_aspect = true;
            }
            let ctrl_held = if cfg!(target_os = "macos") {
                i.modifiers.command || i.modifiers.ctrl
            } else {
                i.modifiers.ctrl
            };
            if ctrl_held && !i.modifiers.alt && !i.modifiers.shift && i.key_pressed(egui::Key::Num0) {
                reset_zoom = true;
            }
            if shortcut_pressed(i, &sc.next_track) {
                next_track = true;
            }
            if shortcut_pressed(i, &sc.prev_track) {
                prev_track = true;
            }
            if shortcut_pressed(i, &sc.fullscreen) {
                toggle_fs = true;
            }
            if shortcut_pressed(i, &sc.mini_player) {
                toggle_mini = true;
            }
            if shortcut_pressed(i, &sc.open_file) {
                open_dialog = true;
            }
        });

        if close_window {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if close_settings {
            self.settings_open = false;
            return;
        }
        if toggle_settings {
            if !self.settings_open && self.mini_player {
                self.exit_mini_player(ctx);
            }
            self.settings_open = !self.settings_open;
            if self.settings_open {
                self.hud_popover = HudPopover::None;
            }
            self.last_activity = Instant::now();
            return;
        }
        if toggle_play {
            self.toggle_play_pause_with_feedback();
        }
        if let Some(d) = seek_delta {
            self.seek_relative_with_feedback(d);
        }
        match frame_step_dir {
            Some(FrameStepDirection::Backward) => self.step_frame_backward(),
            Some(FrameStepDirection::Forward) => self.step_frame_forward(),
            None => {}
        }
        if take_screenshot {
            self.capture_clean_screenshot(ctx);
        }
        if let Some(dv) = vol_delta {
            let v = (self.player.volume() + dv).clamp(0.0, 1.0);
            self.player.set_volume(v);
            self.trigger_feedback(FeedbackKind::Volume(v));
        }
        if toggle_mute {
            self.player.toggle_mute();
            let eff = if self.player.is_muted() {
                0.0
            } else {
                self.player.volume()
            };
            self.trigger_feedback(FeedbackKind::Volume(eff));
        }
        if toggle_subtitles && self.player.media().is_some() {
            self.subtitles.toggle();
            self.bitmap_sub_cache.clear();
            self.last_activity = Instant::now();
        }
        if let Some(delta) = audio_delay_delta {
            self.adjust_audio_delay_with_osd(delta);
        }
        if let Some(delta) = sub_delay_delta {
            self.adjust_subtitle_delay_with_osd(delta);
        }
        if reset_sync {
            self.reset_sync_with_osd();
        }
        if accept_resume {
            self.accept_resume_prompt();
        }
        if dismiss_resume {
            self.dismiss_resume_prompt(false);
        }
        if toggle_playlist && self.player.media().is_some() {
            self.hud_popover = if self.hud_popover == HudPopover::Playlist {
                HudPopover::None
            } else {
                HudPopover::Playlist
            };
            self.last_activity = Instant::now();
        }
        if prev_chapter {
            self.jump_prev_chapter();
        }
        if next_chapter {
            self.jump_next_chapter();
        }
        if cycle_aspect && self.video_size.is_some() {
            self.image_controls.aspect_ratio = self.image_controls.aspect_ratio.next();
            self.last_activity = Instant::now();
        }
        if reset_zoom {
            self.reset_video_zoom_with_osd();
        }
        if next_track {
            self.play_next_track();
        }
        if prev_track {
            self.play_prev_track();
        }
        if toggle_fs {
            self.toggle_fullscreen(ctx);
        }
        if toggle_mini {
            self.toggle_mini_player(ctx);
        }
        if open_dialog {
            self.pick_and_open_file();
        }
    }

    fn update_animations(&mut self, ctx: &egui::Context) -> bool {
        let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.08);

        // 1. Auto-hide HUD
        let pointer_pos = ctx.input(|i| i.pointer.hover_pos());
        if pointer_pos != self.last_pointer_pos {
            self.last_pointer_pos = pointer_pos;
            if pointer_pos.is_some() {
                self.last_activity = Instant::now();
            }
        }

        let has_video = self.player.media().is_some_and(|m| m.video.is_some());
        let pointer_in_window = pointer_pos.is_some();
        let hide_delay = self.settings.hud_hide_delay_secs;
        let keep_visible = if self.mini_player {
            if self.player.media().is_none() || !self.player.is_playing() {
                true
            } else if !pointer_in_window {
                false
            } else {
                let mini_delay = if hide_delay <= 0.0 {
                    f32::INFINITY
                } else {
                    hide_delay.min(1.5)
                };
                self.hud_hovered
                    || self.scrub_value.is_some()
                    || self.last_activity.elapsed().as_secs_f32() < mini_delay
            }
        } else {
            !has_video
                || !self.player.is_playing()
                || self.hud_hovered
                || self.settings_open
                || self.hud_popover != HudPopover::None
                || self.scrub_value.is_some()
                || hide_delay <= 0.0
                || self.last_activity.elapsed().as_secs_f32() < hide_delay
        };

        let target_hud = if keep_visible { 1.0 } else { 0.0 };
        let dur = if target_hud > self.hud_alpha {
            HUD_FADE_IN_SECS
        } else {
            HUD_FADE_OUT_SECS
        };
        let step = dt / dur;
        if self.hud_alpha < target_hud {
            self.hud_alpha = (self.hud_alpha + step).min(target_hud);
        } else if self.hud_alpha > target_hud {
            self.hud_alpha = (self.hud_alpha - step).max(target_hud);
        }

        // 2. Morph Play <-> Pause (fluido ~180ms)
        let target_morph = if self.player.is_playing() { 1.0 } else { 0.0 };
        self.play_morph += (target_morph - self.play_morph) * (dt * 14.0).min(1.0);
        if (target_morph - self.play_morph).abs() < 0.005 {
            self.play_morph = target_morph;
        }

        // 2b. Livelli audio reattivi (attacco veloce, rilascio morbido)
        let audio_mode = self.is_audio_mode();
        let bands = if audio_mode && self.player.is_playing() {
            self.player.audio_bands()
        } else {
            AudioBands::default()
        };
        if audio_mode {
            self.audio_waveform
                .update(dt, self.player.is_playing(), bands);
        } else {
            self.audio_waveform.reset();
        }
        self.audio_energy = self.audio_waveform.level;
        self.audio_bass = self.audio_waveform.bass;

        // 3. Scadenza feedback centrale, OSD toast, banner ripresa e transizione ritorno alla home
        if let Some(fb) = &self.feedback {
            if fb.started.elapsed().as_secs_f32() >= FEEDBACK_DURATION_SECS {
                self.feedback = None;
            }
        }
        if let Some(toast) = &self.osd_toast {
            if toast.started.elapsed().as_secs_f32() >= toast.duration_secs {
                self.osd_toast = None;
            }
        }
        if let Some(prompt) = &self.resume_prompt {
            if prompt.shown_at.elapsed().as_secs_f32() >= RESUME_PROMPT_DURATION_SECS {
                self.resume_prompt = None;
            }
        }
        if let Some(started) = self.home_enter_at {
            if started.elapsed().as_secs_f32() >= HOME_ENTER_DURATION_SECS {
                self.home_enter_at = None;
            }
        }

        target_hud == 0.0 && self.hud_alpha <= 0.05 && self.resume_prompt.is_none()
    }

    fn is_audio_mode(&self) -> bool {
        self.player.media().is_some_and(|m| m.video.is_none())
            && !matches!(self.player.state(), PlayerState::Error(_))
    }

    fn handle_volume_icon_scroll(&mut self, ctx: &egui::Context, now: Instant) {
        let mut steps: i32 = 0;
        ctx.input(|i| {
            for ev in &i.events {
                if let egui::Event::MouseWheel {
                    unit,
                    delta,
                    modifiers,
                } = ev
                {
                    let ctrl_held = if cfg!(target_os = "macos") {
                        modifiers.command || modifiers.ctrl
                    } else {
                        modifiers.ctrl
                    };
                    if ctrl_held || delta.y.abs() <= f32::EPSILON {
                        continue;
                    }
                    match unit {
                        egui::MouseWheelUnit::Line | egui::MouseWheelUnit::Page => {
                            self.vol_scroll_accum = 0.0;
                            steps += if delta.y > 0.0 { 1 } else { -1 };
                        }
                        egui::MouseWheelUnit::Point => {
                            if self.vol_scroll_accum != 0.0
                                && self.vol_scroll_accum.signum() != delta.y.signum()
                            {
                                self.vol_scroll_accum = 0.0;
                            }
                            self.vol_scroll_accum += delta.y;
                            const POINT_STEP: f32 = 24.0;
                            while self.vol_scroll_accum >= POINT_STEP {
                                self.vol_scroll_accum -= POINT_STEP;
                                steps += 1;
                            }
                            while self.vol_scroll_accum <= -POINT_STEP {
                                self.vol_scroll_accum += POINT_STEP;
                                steps -= 1;
                            }
                        }
                    }
                }
            }
        });

        if steps != 0 {
            let new_vol = step_volume_by_five_percent(
                self.player.volume(),
                self.player.is_muted(),
                steps,
            );
            self.player.set_volume(new_vol);
            let hold = Duration::from_secs_f32(VOL_SCROLL_HOLD_SECS);
            self.vol_scroll_until = Some(now + hold);
            self.last_activity = now;
            ctx.request_repaint_after(hold);
        }
    }

    fn is_animating(&self) -> bool {
        let hud_anim = self.hud_alpha > 0.0 && self.hud_alpha < 1.0;
        let morph_anim = self.play_morph > 0.01 && self.play_morph < 0.99;
        let audio_anim =
            self.audio_energy > 0.0 || self.audio_bass > 0.0 || self.audio_waveform.reactivity > 0.0;
        let feedback_anim = self.feedback.is_some();
        let osd_anim = self.osd_toast.is_some() || self.resume_prompt.is_some();
        let home_anim = self.home_enter_at.is_some();
        hud_anim || morph_anim || audio_anim || feedback_anim || osd_anim || home_anim
    }

    fn render_viewport(&mut self, ctx: &egui::Context) {
        let is_hovering_file = ctx.input(|i| !i.raw.hovered_files.is_empty());
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let corner_radius = if self.fullscreen || is_maximized {
            CornerRadius::ZERO
        } else if cfg!(target_os = "windows") {
            CornerRadius::same(8)
        } else {
            CornerRadius::same(14)
        };
        let border_stroke = if self.fullscreen || is_maximized {
            Stroke::NONE
        } else if self.mini_player {
            let rim_alpha = (smoothstep(self.hud_alpha) * 28.0).round() as u8;
            if rim_alpha > 0 {
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, rim_alpha))
            } else {
                Stroke::NONE
            }
        } else {
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 24))
        };

        let on_resize_edge = !self.fullscreen
            && !is_maximized
            && ctx.input(|i| i.pointer.hover_pos()).is_some_and(|pos| {
                let edge = if self.mini_player { 6.0 } else { 5.0 };
                resize_direction_at(ctx.screen_rect(), pos, edge).is_some()
            });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ctx, |ui| {
                let outer_rect = ui.max_rect();
                ui.painter().rect_filled(outer_rect, corner_radius, BG_CINEMA);

                let is_audio_only = self.player.media().is_some()
                    && self.video_size.is_none()
                    && !matches!(self.player.state(), PlayerState::Error(_));
                if is_audio_only {
                    self.paint_audio_ambient_gradients(ui, ctx, outer_rect, corner_radius);
                }

                let stage_top = if self.fullscreen || self.mini_player {
                    outer_rect.top()
                } else {
                    outer_rect.top() + 36.0
                };
                let full_rect = Rect::from_min_max(
                    Pos2::new(outer_rect.left(), stage_top),
                    outer_rect.right_bottom(),
                );

                let base_video_rect = self.video_size.map(|(vw, vh)| {
                    let display_aspect = self
                        .player
                        .media()
                        .and_then(|m| m.video.as_ref())
                        .and_then(|v| v.display_aspect);
                    compute_video_rect(
                        full_rect,
                        vw,
                        vh,
                        display_aspect,
                        self.image_controls.aspect_ratio,
                    )
                });

                if let Some(base_rect) = base_video_rect {
                    self.handle_video_zoom_input(ctx, full_rect, base_rect);
                }

                // Interazione stage:
                // - In mini player: trascinamento per spostare la finestra, doppio click per uscire, click per Play/Pausa
                // - In finestra normale/fullscreen: trascinamento (quando zoomato) per spostare l'inquadratura,
                //   click centrale per azzerare lo zoom, click = Play/Pausa, doppio click = Fullscreen
                if self.mini_player && !self.hud_hovered && !self.settings_open && !on_resize_edge {
                    let bg_resp = ui.interact(
                        full_rect,
                        ui.id().with("video_stage_mini"),
                        Sense::click_and_drag(),
                    );
                    if bg_resp.drag_started() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                    } else if bg_resp.middle_clicked() && self.image_controls.is_zoomed() {
                        self.reset_video_zoom_with_osd();
                    } else if bg_resp.double_clicked() {
                        self.exit_mini_player(ctx);
                    } else if bg_resp.clicked() && self.player.media().is_some() {
                        self.toggle_play_pause_with_feedback();
                    }
                } else if self.player.media().is_some() && !self.hud_hovered && !self.settings_open
                {
                    let can_pan = base_video_rect.is_some()
                        && self.image_controls.is_zoomed()
                        && !on_resize_edge;
                    let sense = if can_pan {
                        Sense::click_and_drag()
                    } else {
                        Sense::click()
                    };
                    let bg_resp = ui.interact(full_rect, ui.id().with("video_stage"), sense);
                    let actively_panning = can_pan
                        && bg_resp.dragged_by(egui::PointerButton::Primary)
                        && ctx.input(|i| i.pointer.is_decidedly_dragging());
                    if actively_panning {
                        if let Some(base_rect) = base_video_rect {
                            let delta = bg_resp.drag_delta();
                            if delta != Vec2::ZERO {
                                self.pan_video_by_pixels(full_rect, base_rect, delta);
                            }
                        }
                        ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
                    } else if can_pan && bg_resp.middle_clicked() {
                        self.reset_video_zoom_with_osd();
                    } else if bg_resp.double_clicked() {
                        self.toggle_fullscreen(ctx);
                    } else if bg_resp.clicked() {
                        self.toggle_play_pause_with_feedback();
                    }
                }

                self.last_video_rect = None;
                let mut visible_video_rect = full_rect;
                if let PlayerState::Error(err) = self.player.state().clone() {
                    self.render_error_card(ctx, &err);
                } else if let Some(base_rect) = base_video_rect {
                    self.image_controls.pan = clamp_video_pan(
                        self.image_controls.pan,
                        base_rect,
                        full_rect,
                        self.image_controls.zoom,
                    );
                    let virtual_rect = compute_zoomed_video_rect(
                        base_rect,
                        full_rect,
                        self.image_controls.zoom,
                        self.image_controls.pan,
                    );
                    let (paint_rect, uv_rect) =
                        compute_video_paint_and_uv(virtual_rect, full_rect);
                    self.last_video_rect = Some(virtual_rect);
                    visible_video_rect = paint_rect;
                    if paint_rect.is_positive() {
                        let renderer = Arc::clone(&self.video_renderer);
                        ui.painter().add(egui::PaintCallback {
                            rect: paint_rect,
                            callback: Arc::new(eframe::egui_glow::CallbackFn::new(
                                move |_info, painter| {
                                    renderer
                                        .lock()
                                        .unwrap()
                                        .paint_with_uv(painter.gl(), uv_rect);
                                },
                            )),
                        });
                    }
                } else if let Some(info) = self.player.media().cloned() {
                    if self.mini_player {
                        self.render_mini_audio_stage(ctx, &info);
                    } else {
                        self.render_audio_stage(ctx, &info);
                    }
                } else if self.mini_player {
                    self.render_mini_welcome_stage(ctx);
                } else {
                    self.render_welcome_stage(ctx);
                }

                // Overlay sottotitoli sopra il video (spostato in alto quando l'HUD è visibile)
                if self.video_size.is_some() {
                    self.render_subtitles_overlay(ctx, ui, visible_video_rect);
                }

                // Title bar trasparente sopra ai gradienti dell'app (nascosta in fullscreen e mini player)
                if !self.fullscreen && !self.mini_player {
                    self.render_title_bar_in(ui, ctx, outer_rect, is_maximized);
                }

                // Animazione feedback centrale solo su video (in solo audio c'è già la card centrale)
                if self.video_size.is_some() {
                    if let Some(fb) = &self.feedback {
                        let scale = if self.mini_player {
                            (full_rect.height() / 360.0).clamp(0.62, 1.0)
                        } else {
                            1.0
                        };
                        draw_center_feedback(ui.painter(), full_rect.center(), fb, scale);
                    }
                }

                if is_hovering_file {
                    self.render_drop_overlay(ui, full_rect);
                }

                if border_stroke != Stroke::NONE {
                    ui.painter().rect_stroke(
                        outer_rect,
                        corner_radius,
                        border_stroke,
                        StrokeKind::Inside,
                    );
                }
            });
    }

    fn render_welcome_stage(&mut self, ctx: &egui::Context) {
        let mut open_clicked = false;
        let enter_t = self.home_enter_at.map_or(1.0, |started| {
            let raw =
                (started.elapsed().as_secs_f32() / HOME_ENTER_DURATION_SECS).clamp(0.0, 1.0);
            ease_out_cubic(raw)
        });
        let slide_y = (1.0 - enter_t) * 22.0;
        let y_offset = if self.fullscreen { 0.0 } else { 18.0 } + slide_y;

        egui::Area::new(Id::new("kino_welcome_card"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::new(0.0, y_offset))
            .fade_in(false)
            .show(ctx, |ui| {
                ui.multiply_opacity(enter_t);
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(18, 20, 27, 240))
                    .stroke(Stroke::new(
                        1.0_f32,
                        Color32::from_rgba_unmultiplied(255, 255, 255, 28),
                    ))
                    .corner_radius(CornerRadius::same(32))
                    .inner_margin(egui::Margin::symmetric(44, 36))
                    .show(ui, |ui| {
                        ui.set_width(370.0);
                        ui.vertical_centered(|ui| {
                            if let Some(logo) = &self.logo_texture {
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::splat(76.0), Sense::hover());
                                let logo_side = lerp(64.0, 76.0, enter_t);
                                let logo_rect =
                                    Rect::from_center_size(rect.center(), Vec2::splat(logo_side));
                                ui.put(
                                    logo_rect,
                                    egui::Image::new(egui::load::SizedTexture::new(
                                        logo.id(),
                                        logo_rect.size(),
                                    )),
                                );
                            } else {
                                draw_kino_emblem(ui, lerp(56.0, 66.0, enter_t), 0.0);
                            }
                            ui.add_space(16.0);
                            ui.label(
                                egui::RichText::new("Kino")
                                    .font(font_semibold(30.0))
                                    .color(ACCENT_ICE),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                egui::RichText::new("Play any audio or video format")
                                    .size(13.5)
                                    .color(TEXT_MUTED),
                            );
                            ui.add_space(20.0);

                            if pill_primary_button(ui, "Open a file").clicked() {
                                open_clicked = true;
                            }

                            ui.add_space(18.0);
                            ui.label(
                                egui::RichText::new(
                                    "or drag and drop files, folders, or a playlist into this window",
                                )
                                .size(12.0)
                                .color(Color32::from_rgb(122, 130, 150)),
                            );
                        });
                    });
            });

        if open_clicked {
            self.pick_and_open_file();
        }
    }

    fn render_mini_welcome_stage(&mut self, ctx: &egui::Context) {
        let mut open_clicked = false;
        let screen = ctx.screen_rect();
        egui::Area::new(Id::new("kino_mini_welcome_card"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .fade_in(false)
            .show(ctx, |ui| {
                ui.set_max_width((screen.width() - 32.0).max(180.0));
                ui.vertical_centered(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if let Some(logo) = &self.logo_small_texture {
                            let (r, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                            ui.put(
                                r,
                                egui::Image::new(egui::load::SizedTexture::new(
                                    logo.id(),
                                    r.size(),
                                )),
                            );
                        }
                        ui.label(
                            egui::RichText::new("Kino Mini")
                                .font(font_semibold(16.0))
                                .color(ACCENT_ICE),
                        );
                    });
                    ui.add_space(10.0);
                    if pill_primary_button(ui, "Open a file").clicked() {
                        open_clicked = true;
                    }
                });
            });

        if open_clicked {
            self.pick_and_open_file();
        }
    }

    fn render_mini_audio_stage(&mut self, ctx: &egui::Context, info: &crate::probe::MediaInfo) {
        if self.cover_texture.is_none() {
            if let Some(cover) = &info.cover_art {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [cover.width as usize, cover.height as usize],
                    &cover.rgba,
                );
                let handle = ctx.load_texture(
                    "kino_cover_art",
                    img,
                    egui::TextureOptions::LINEAR
                        .with_mipmap_mode(Some(egui::TextureFilter::Linear)),
                );
                self.cover_texture = Some(handle);
            }
        }
        let cover_tex = self.cover_texture.as_ref().map(|h| h.id());
        let cover_dims = info.cover_art.as_ref().map(|c| (c.width, c.height));
        let artist_line = info
            .metadata
            .display_artist()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let screen = ctx.screen_rect();
        let hud_t = smoothstep(self.hud_alpha);
        let y_shift = -hud_t * 24.0;
        let content_w = (screen.width() - 32.0).clamp(210.0, 440.0);
        let art_side = (screen.height() * 0.44).clamp(54.0, 88.0);

        egui::Area::new(Id::new("kino_mini_audio_stage"))
            .interactable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::new(0.0, y_shift))
            .show(ctx, |ui| {
                ui.set_width(content_w);
                if let (Some(tex_id), Some((cw, ch))) = (cover_tex, cover_dims) {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        let draw_size = Vec2::splat(art_side);
                        let uv_rect = if cw > ch {
                            let frac = ch as f32 / cw.max(1) as f32;
                            let pad = (1.0 - frac) * 0.5;
                            Rect::from_min_max(Pos2::new(pad, 0.0), Pos2::new(1.0 - pad, 1.0))
                        } else if ch > cw {
                            let frac = cw as f32 / ch.max(1) as f32;
                            let pad = (1.0 - frac) * 0.5;
                            Rect::from_min_max(Pos2::new(0.0, pad), Pos2::new(1.0, 1.0 - pad))
                        } else {
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
                        };
                        let cover_r = CornerRadius::same(12);
                        let (slot, _) = ui.allocate_exact_size(draw_size, Sense::hover());
                        let drop_shadow = Shadow {
                            offset: [0, 6],
                            blur: 16,
                            spread: 0,
                            color: Color32::from_rgba_unmultiplied(0, 0, 0, 120),
                        };
                        ui.painter()
                            .add(egui::Shape::Rect(drop_shadow.as_shape(slot, cover_r)));
                        ui.put(
                            slot,
                            egui::Image::new(egui::load::SizedTexture::new(tex_id, draw_size))
                                .uv(uv_rect)
                                .corner_radius(cover_r),
                        );
                        ui.painter().rect_stroke(
                            slot,
                            cover_r,
                            Stroke::new(
                                0.75_f32,
                                Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                            ),
                            StrokeKind::Inside,
                        );

                        let text_w = (content_w - art_side - 18.0).max(90.0);
                        ui.vertical(|ui| {
                            ui.set_max_width(text_w);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(info.display_title())
                                        .font(font_semibold(14.5))
                                        .color(ACCENT_ICE),
                                )
                                .truncate(),
                            );
                            if let Some(artist) = artist_line {
                                ui.add_space(2.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(artist)
                                            .font(font_medium(12.0))
                                            .color(TEXT_MUTED),
                                    )
                                    .truncate(),
                                );
                            }
                        });
                    });
                } else {
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(info.display_title())
                                    .font(font_semibold(14.5))
                                    .color(ACCENT_ICE),
                            )
                            .truncate(),
                        );
                        if let Some(artist) = artist_line {
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(artist)
                                        .font(font_medium(12.0))
                                        .color(TEXT_MUTED),
                                )
                                .truncate(),
                            );
                        }
                    });
                }
            });
    }

    fn paint_audio_ambient_gradients(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        rect: Rect,
        corner_radius: CornerRadius,
    ) {
        let needs_redraw = self.ambient_texture.is_none()
            || self.player.is_playing()
            || self.audio_energy > 0.0
            || self.audio_bass > 0.0;
        if !needs_redraw {
            if let Some(tex) = &self.ambient_texture {
                ui.put(
                    rect,
                    egui::Image::new(egui::load::SizedTexture::new(tex.id(), rect.size()))
                        .corner_radius(corner_radius),
                );
                return;
            }
        }

        let t = self.started_at.elapsed().as_secs_f32();
        let energy = self.audio_energy;
        let bass = self.audio_bass;
        let mix = (bass * 0.65 + energy * 0.35).clamp(0.0, 1.0);

        // 4 forme astratte fluide in movimento ampio (in coordinate normalizzate 0..1)
        let [c0, c1, c2] = self
            .cover_palette
            .unwrap_or(crate::probe::DEFAULT_AMBIENT_PALETTE);
        let c3 = [
            (c0[0] * 0.65 + 255.0 * 0.35).clamp(0.0, 255.0),
            (c0[1] * 0.65 + 215.0 * 0.35).clamp(0.0, 255.0),
            (c0[2] * 0.65 + 170.0 * 0.35).clamp(0.0, 255.0),
        ];
        let blobs = [
            (
                0.5 + ((t * 0.38).sin() * 0.34 + (t * 0.17).cos() * 0.08),
                0.5 + ((t * 0.27).cos() * 0.28 + (t * 0.13).sin() * 0.07),
                0.38 + bass * 0.16,
                0.24 + energy * 0.12,
                t * 0.25,
                t * 0.9,
                c0,
                0.08 + bass * 0.19,
            ),
            (
                0.5 + (t * 0.31 + 2.2).cos() * 0.33,
                0.5 + (t * 0.41 + 1.1).sin() * 0.26,
                0.42 + energy * 0.15,
                0.26 + bass * 0.10,
                -t * 0.21 + 0.8,
                t * 0.75 + 1.9,
                c1,
                0.07 + energy * 0.16,
            ),
            (
                0.5 + (t * 0.26 + 4.3).sin() * 0.30,
                0.5 + (t * 0.35 + 2.8).cos() * 0.24,
                0.36 + mix * 0.13,
                0.22 + energy * 0.10,
                t * 0.18 + 2.1,
                t * 0.65 + 3.4,
                c2,
                0.05 + energy * 0.13,
            ),
            (
                0.5 + (t * 0.29).sin() * 0.12,
                0.5 + (t * 0.23).cos() * 0.10,
                0.30 + mix * 0.14,
                0.20 + bass * 0.10,
                t * 0.33 + 1.2,
                t * 1.1 + 0.7,
                c3,
                0.04 + mix * 0.12,
            ),
        ];

        let w = 160usize;
        let h = 100usize;
        let bg_r = BG_CINEMA.r() as f32;
        let bg_g = BG_CINEMA.g() as f32;
        let bg_b = BG_CINEMA.b() as f32;
        let mut pixels = vec![BG_CINEMA; w * h];
        let trig = blobs.map(|b| b.4.sin_cos());

        for py in 0..h {
            let v = (py as f32 + 0.5) / h as f32;
            let row = py * w;
            for px in 0..w {
                let u = (px as f32 + 0.5) / w as f32;
                let mut r = bg_r;
                let mut g = bg_g;
                let mut b_col = bg_b;

                for (idx, b) in blobs.iter().enumerate() {
                    let dx = u - b.0;
                    let dy = v - b.1;
                    let (rs, rc) = trig[idx];
                    let lx = (dx * rc + dy * rs) / b.2;
                    let ly = (-dx * rs + dy * rc) / b.3;
                    let theta = ly.atan2(lx);
                    let deform = 1.0
                        + 0.24 * (2.0 * theta + b.5).sin()
                        + 0.14 * (3.0 * theta - b.5 * 0.7).cos();
                    let d2 = (lx * lx + ly * ly) / (deform * deform);
                    if d2 < 4.5 {
                        let a = ((-d2 * 1.9).exp() * b.7).clamp(0.0, 1.0);
                        r += (b.6[0] - r) * a;
                        g += (b.6[1] - g) * a;
                        b_col += (b.6[2] - b_col) * a;
                    }
                }

                // Interleaved gradient noise per eliminare il banding a 8-bit sulle sfumature scure
                let ign = (52.982_918 * (0.067_110_56 * px as f32 + 0.005_837_15 * py as f32).fract())
                    .fract();
                let dither = (ign - 0.5) * 1.25;
                pixels[row + px] = Color32::from_rgb(
                    (r + dither).round().clamp(0.0, 255.0) as u8,
                    (g + dither).round().clamp(0.0, 255.0) as u8,
                    (b_col + dither).round().clamp(0.0, 255.0) as u8,
                );
            }
        }

        let img = egui::ColorImage {
            size: [w, h],
            pixels,
        };
        let tex = match &mut self.ambient_texture {
            Some(tex) => {
                tex.set(img, egui::TextureOptions::LINEAR);
                tex.id()
            }
            None => {
                let handle = ctx.load_texture("kino_audio_ambient", img, egui::TextureOptions::LINEAR);
                let id = handle.id();
                self.ambient_texture = Some(handle);
                id
            }
        };

        ui.put(
            rect,
            egui::Image::new(egui::load::SizedTexture::new(tex, rect.size()))
                .corner_radius(corner_radius),
        );
    }

    fn render_audio_stage(&mut self, ctx: &egui::Context, info: &crate::probe::MediaInfo) {
        let playing = self.player.is_playing();
        let bass = self.audio_bass;

        if self.cover_texture.is_none() {
            if let Some(cover) = &info.cover_art {
                let img = egui::ColorImage::from_rgba_unmultiplied(
                    [cover.width as usize, cover.height as usize],
                    &cover.rgba,
                );
                let handle = ctx.load_texture(
                    "kino_cover_art",
                    img,
                    egui::TextureOptions::LINEAR
                        .with_mipmap_mode(Some(egui::TextureFilter::Linear)),
                );
                self.cover_texture = Some(handle);
            }
        }
        let cover_tex = self.cover_texture.as_ref().map(|h| h.id());
        let cover_dims = info.cover_art.as_ref().map(|c| (c.width, c.height));
        let glow_rgb = self
            .cover_palette
            .map(|p| p[0])
            .unwrap_or([ACCENT_ORANGE.r() as f32, ACCENT_ORANGE.g() as f32, ACCENT_ORANGE.b() as f32]);

        let mut meta_parts: Vec<&str> = Vec::new();
        if let Some(album) = info.metadata.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            meta_parts.push(album);
        }
        if let Some(year) = info.metadata.year.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            meta_parts.push(year);
        }
        if let Some(genre) = info.metadata.genre.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            meta_parts.push(genre);
        }
        let meta_line = meta_parts.join("  •  ");
        let artist_line = info
            .metadata
            .display_artist()
            .map(str::trim)
            .filter(|s| !s.is_empty());

        let has_cover = cover_tex.is_some() && cover_dims.is_some();
        let cover_side = (ctx.screen_rect().height() - 340.0).clamp(160.0, 252.0);
        let (card_r, card_px, card_py, card_w) = if has_cover {
            (26, 24, 24, (cover_side + 88.0).max(340.0))
        } else {
            (30, 36, 30, 390.0)
        };

        egui::Area::new(Id::new("kino_audio_card"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::new(0.0, -8.0))
            .show(ctx, |ui| {
                show_frosted_glass_pill(
                    ui,
                    card_r,
                    card_px,
                    card_py,
                    1.0,
                    self.settings.glass_intensity,
                    None,
                    |ui| {
                        ui.set_width(card_w);
                        ui.vertical_centered(|ui| {
                            if let (Some(tex_id), Some((cw, ch))) = (cover_tex, cover_dims) {
                                let draw_size = Vec2::splat(cover_side);
                                let uv_rect = if cw > ch {
                                    let frac = ch as f32 / cw.max(1) as f32;
                                    let pad = (1.0 - frac) * 0.5;
                                    Rect::from_min_max(
                                        Pos2::new(pad, 0.0),
                                        Pos2::new(1.0 - pad, 1.0),
                                    )
                                } else if ch > cw {
                                    let frac = cw as f32 / ch.max(1) as f32;
                                    let pad = (1.0 - frac) * 0.5;
                                    Rect::from_min_max(
                                        Pos2::new(0.0, pad),
                                        Pos2::new(1.0, 1.0 - pad),
                                    )
                                } else {
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0))
                                };
                                let cover_r = CornerRadius::same(16);
                                let (slot, _) = ui.allocate_exact_size(draw_size, Sense::hover());

                                let drop_shadow = Shadow {
                                    offset: [0, 10],
                                    blur: 24,
                                    spread: 0,
                                    color: Color32::from_rgba_unmultiplied(0, 0, 0, 125),
                                };
                                ui.painter()
                                    .add(egui::Shape::Rect(drop_shadow.as_shape(slot, cover_r)));

                                let glow_alpha = if playing {
                                    (36.0 + bass * 36.0).round().clamp(36.0, 72.0) as u8
                                } else {
                                    28
                                };
                                let glow_shadow = Shadow {
                                    offset: [0, 0],
                                    blur: 26,
                                    spread: 0,
                                    color: Color32::from_rgba_unmultiplied(
                                        glow_rgb[0].round().clamp(0.0, 255.0) as u8,
                                        glow_rgb[1].round().clamp(0.0, 255.0) as u8,
                                        glow_rgb[2].round().clamp(0.0, 255.0) as u8,
                                        glow_alpha,
                                    ),
                                };
                                ui.painter()
                                    .add(egui::Shape::Rect(glow_shadow.as_shape(slot, cover_r)));

                                ui.put(
                                    slot,
                                    egui::Image::new(egui::load::SizedTexture::new(tex_id, draw_size))
                                        .uv(uv_rect)
                                        .corner_radius(cover_r),
                                );
                                ui.painter().rect_stroke(
                                    slot,
                                    cover_r,
                                    Stroke::new(
                                        0.75_f32,
                                        Color32::from_rgba_unmultiplied(255, 255, 255, 26),
                                    ),
                                    StrokeKind::Inside,
                                );
                                ui.add_space(16.0);
                            }

                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(info.display_title())
                                        .size(18.0)
                                        .strong()
                                        .color(ACCENT_ICE),
                                )
                                .wrap(),
                            );
                            if let Some(artist) = artist_line {
                                ui.add_space(3.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(artist)
                                            .size(14.0)
                                            .color(TEXT_PRIMARY),
                                    )
                                    .wrap(),
                                );
                            }
                            if !meta_line.is_empty() {
                                ui.add_space(3.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(meta_line)
                                            .size(12.5)
                                            .color(TEXT_MUTED),
                                    )
                                    .wrap(),
                                );
                            }
                            ui.add_space(6.0);
                            if let Some(a) = &info.audio {
                                ui.label(
                                    egui::RichText::new(format_audio_summary(info, a))
                                        .size(11.5)
                                        .color(Color32::from_rgb(138, 146, 166)),
                                );
                            }
                        });
                    },
                );
            });
    }

    fn render_error_card(&self, ctx: &egui::Context, err: &str) {
        egui::Area::new(Id::new("kino_error_card"))
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                show_frosted_glass_pill(
                    ui,
                    26,
                    30,
                    24,
                    1.0,
                    self.settings.glass_intensity,
                    None,
                    |ui| {
                        ui.set_width(400.0);
                        ui.vertical_centered(|ui| {
                            ui.label(
                                egui::RichText::new("Unable to play file")
                                    .size(17.0)
                                    .strong()
                                    .color(ERROR_CORAL),
                            );
                            ui.add_space(8.0);
                            ui.label(egui::RichText::new(err).size(12.5).color(TEXT_MUTED));
                        });
                    },
                );
            });
    }

    fn render_drop_overlay(&self, ui: &mut egui::Ui, rect: Rect) {
        let p = ui.painter();
        p.rect_filled(rect, 0.0, Color32::from_rgba_unmultiplied(10, 14, 24, 185));
        let inner = rect.shrink(28.0);
        p.rect_stroke(
            inner,
            CornerRadius::same(28),
            Stroke::new(2.0_f32, ACCENT_ORANGE),
            StrokeKind::Inside,
        );
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Drop file to play in Kino",
            font_medium(22.0),
            ACCENT_ICE,
        );
    }

    fn render_floating_hud(&mut self, ctx: &egui::Context) {
        if self.mini_player {
            self.render_mini_hud(ctx);
            return;
        }
        // Sulla Home Screen non mostriamo le pillole floating (niente overlap!)
        let Some(info) = self.player.media().cloned() else {
            self.hud_hovered = false;
            return;
        };

        let alpha = smoothstep(self.hud_alpha);
        if alpha <= 0.0 {
            self.hud_hovered = false;
            return;
        }

        let screen = ctx.screen_rect();
        let mut hovered = false;

        // Offset verticale sincronizzato con l'opacità
        let slide = (1.0 - alpha) * 8.0;
        let glass_intensity = self.settings.glass_intensity;
        let show_badges = self.settings.show_codec_badges;
        let mut go_home = false;
        let mut open_file = false;
        let mut toggle_playlist = false;
        let pl_len = self.playlist.len();
        let pl_pos = self.playlist.current_index().map(|i| i + 1).unwrap_or(1);

        // --- Pillola Superiore (Frosted Glass, stessa distanza dai bordi della pillola inferiore) ---
        let edge_margin = 22.0;
        let top_resp = egui::Area::new(Id::new("kino_top_pill"))
            .order(egui::Order::Middle)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, edge_margin - slide))
            .show(ctx, |ui| {
                let max_w = if self.fullscreen {
                    (screen.width() - 40.0).clamp(260.0, 680.0)
                } else {
                    (screen.width() - 380.0).clamp(240.0, 680.0)
                };
                let backdrop = self.current_glass_backdrop();
                show_frosted_glass_pill(ui, 22, 12, 6, alpha, glass_intensity, backdrop, |ui| {
                    ui.set_max_width(max_w - 24.0);
                    ui.set_height(30.0);
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        if icon_circle_button(
                            ui,
                            Id::new("btn_home"),
                            28.0,
                            false,
                            alpha,
                            |p, r, c| draw_home_icon(p, r, c),
                        )
                        .on_hover_text("Back to home")
                        .clicked()
                        {
                            go_home = true;
                        }

                        let open_tip = format_tooltip_with_shortcut(
                            "Open file",
                            &self.settings.shortcuts.open_file,
                        );
                        if icon_circle_button(
                            ui,
                            Id::new("btn_open"),
                            28.0,
                            false,
                            alpha,
                            |p, r, c| draw_folder_icon(p, r, c),
                        )
                        .on_hover_text(open_tip)
                        .clicked()
                        {
                            open_file = true;
                        }

                        let pl_reserve = if pl_len > 1 { 52.0 } else { 0.0 };
                        let badge_reserve = if show_badges {
                            let v_w = if let Some(v) = &info.video {
                                108.0 + if v.hdr_badge().is_some() { 58.0 } else { 0.0 }
                            } else {
                                0.0
                            };
                            let a_w = if info.audio.is_some() { 54.0 } else { 0.0 };
                            v_w + a_w
                        } else {
                            0.0
                        };
                        let name_max_w = (max_w - 24.0 - 76.0 - badge_reserve - pl_reserve).max(90.0);
                        ui.scope(|ui| {
                            ui.set_max_width(name_max_w);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(info.header_label())
                                        .size(13.0)
                                        .strong()
                                        .color(with_alpha(TEXT_PRIMARY, alpha)),
                                )
                                .truncate(),
                            )
                            .on_hover_text(info.metadata_tooltip());
                        });

                        if pl_len > 1 {
                            let label = format!("{pl_pos}/{pl_len}");
                            let active = self.hud_popover == HudPopover::Playlist;
                            let font = font_medium(11.0);
                            let galley = ui.painter().layout_no_wrap(
                                label.clone(),
                                font.clone(),
                                with_alpha(TEXT_PRIMARY, alpha),
                            );
                            let w = (galley.size().x + 16.0).ceil().max(36.0);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
                            let hover_t = ui.ctx().animate_bool_with_time(
                                Id::new("top_pl_count_h"),
                                resp.hovered(),
                                0.14,
                            );
                            let active_t = ui.ctx().animate_bool_with_time(
                                Id::new("top_pl_count_a"),
                                active,
                                0.16,
                            );
                            let idle_fill = Color32::from_rgba_unmultiplied(
                                255,
                                255,
                                255,
                                (18.0 + hover_t * 20.0) as u8,
                            );
                            let act_fill = Color32::from_rgba_unmultiplied(
                                ACCENT_ORANGE.r(),
                                ACCENT_ORANGE.g(),
                                ACCENT_ORANGE.b(),
                                (56.0 + hover_t * 24.0) as u8,
                            );
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(11),
                                with_alpha(lerp_color_rgba(idle_fill, act_fill, active_t), alpha),
                            );
                            let text_col = with_alpha(
                                lerp_color_rgb(
                                    lerp_color_rgb(TEXT_MUTED, TEXT_PRIMARY, hover_t),
                                    ACCENT_ICE,
                                    active_t,
                                ),
                                alpha,
                            );
                            paint_ink_centered_text(
                                ui.painter(),
                                rect.translate(Vec2::new(0.0, -1.0)),
                                egui::Align2::CENTER_CENTER,
                                label,
                                font,
                                text_col,
                            );
                            let pl_toggle_tip = format_tooltip_with_shortcut(
                                "Toggle playlist",
                                &self.settings.shortcuts.playlist,
                            );
                            if resp.on_hover_text(pl_toggle_tip).clicked() {
                                toggle_playlist = true;
                            }
                        }

                        if show_badges {
                            if let Some(v) = &info.video {
                                if let Some(hdr_label) = v.hdr_badge() {
                                    hdr_badge_pill(
                                        ui,
                                        hdr_label,
                                        &v.color_info,
                                        self.settings.hdr_tone_mapping,
                                        alpha,
                                    );
                                }
                                badge_pill(
                                    ui,
                                    &format!(
                                        "{} {}x{}",
                                        v.codec_name.to_uppercase(),
                                        v.width,
                                        v.height
                                    ),
                                    alpha,
                                );
                            }
                            if let Some(a) = &info.audio {
                                badge_pill(ui, &a.codec_name.to_uppercase(), alpha);
                            }
                        }
                    });
                });
            });

        if go_home {
            self.return_to_home(ctx);
            return;
        }
        if open_file {
            self.pick_and_open_file();
        }
        if toggle_playlist {
            self.hud_popover = if self.hud_popover == HudPopover::Playlist {
                HudPopover::None
            } else {
                HudPopover::Playlist
            };
            self.last_activity = Instant::now();
        }

        if top_resp.response.contains_pointer() {
            hovered = true;
        }

        // --- Pillola Inferiore (Frosted Glass) ---
        let mut timeline_hover: Option<TimelineHover> = None;
        let bot_resp = egui::Area::new(Id::new("kino_bottom_pill"))
            .order(egui::Order::Middle)
            .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -edge_margin + slide))
            .show(ctx, |ui| {
                let pill_w = (screen.width() - 40.0).clamp(460.0, 820.0);
                let backdrop = self.current_glass_backdrop();
                let bg_idx = ui.painter().add(egui::Shape::Noop);
                let inner = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(20, 12))
                    .show(ui, |ui| {
                        let inner_w = pill_w - 40.0;
                        ui.set_width(inner_w);
                        ui.vertical(|ui| {
                            timeline_hover = self.render_timeline_row(ui, inner_w, alpha);
                            ui.add_space(6.0);
                            self.render_transport_row(ctx, ui, inner_w, alpha);
                        });
                    });
                let shapes = build_frosted_glass_shapes(
                    inner.response.rect,
                    28.0,
                    alpha,
                    glass_intensity,
                    backdrop,
                );
                ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
            });

        let bot_rect = bot_resp.response.rect;
        if bot_resp.response.contains_pointer() {
            hovered = true;
        }

        if let Some(th) = timeline_hover {
            self.render_timeline_preview(ctx, th, bot_rect, alpha, glass_intensity);
        }

        if self.hud_popover != HudPopover::None {
            self.last_hud_popover = self.hud_popover;
        }

        let speed_pop_t = ctx.animate_bool_with_time(
            Id::new("kino_pop_speed_open"),
            self.hud_popover == HudPopover::Speed,
            0.15,
        );
        let eq_pop_t = ctx.animate_bool_with_time(
            Id::new("kino_pop_eq_open"),
            self.hud_popover == HudPopover::Equalizer,
            0.15,
        );
        let img_pop_t = ctx.animate_bool_with_time(
            Id::new("kino_pop_img_open"),
            self.hud_popover == HudPopover::Image,
            0.15,
        );
        let ch_pop_t = ctx.animate_bool_with_time(
            Id::new("kino_pop_ch_open"),
            self.hud_popover == HudPopover::Chapters,
            0.15,
        );
        let sub_pop_t = ctx.animate_bool_with_time(
            Id::new("kino_pop_sub_open"),
            self.hud_popover == HudPopover::Subtitles,
            0.15,
        );
        let pl_pop_t = ctx.animate_bool_with_time(
            Id::new("kino_pop_pl_open"),
            self.hud_popover == HudPopover::Playlist,
            0.15,
        );

        let visible_popover = if self.hud_popover != HudPopover::None {
            self.hud_popover
        } else {
            self.last_hud_popover
        };
        let pop_t = match visible_popover {
            HudPopover::Speed => speed_pop_t,
            HudPopover::Equalizer => eq_pop_t,
            HudPopover::Image => img_pop_t,
            HudPopover::Chapters => ch_pop_t,
            HudPopover::Subtitles => sub_pop_t,
            HudPopover::Playlist => pl_pop_t,
            HudPopover::None => 0.0,
        };

        if visible_popover != HudPopover::None && pop_t > 0.01 {
            let interactive = self.hud_popover == visible_popover;
            let pop_resp = self.render_hud_popover(
                ctx,
                visible_popover,
                bot_rect,
                alpha,
                pop_t,
                interactive,
                glass_intensity,
            );
            if interactive && pop_resp.contains_pointer() {
                hovered = true;
            }
            if interactive {
                if let Some(click_pos) = ctx.input(|i| {
                    i.pointer
                        .primary_clicked()
                        .then(|| i.pointer.interact_pos())
                        .flatten()
                }) {
                    if !pop_resp.rect.contains(click_pos) && !bot_rect.contains(click_pos) {
                        self.hud_popover = HudPopover::None;
                        self.speed_drag = None;
                    }
                }
            }
        } else if self.hud_popover == HudPopover::None {
            self.last_hud_popover = HudPopover::None;
        }

        self.hud_hovered = hovered;
    }

    fn render_mini_hud(&mut self, ctx: &egui::Context) {
        let alpha = smoothstep(self.hud_alpha);
        if alpha <= 0.0 {
            self.hud_hovered = false;
            return;
        }

        let screen = ctx.screen_rect();
        let mut hovered = false;
        let slide = (1.0 - alpha) * 6.0;
        let glass_intensity = self.settings.glass_intensity;
        let backdrop = self.current_glass_backdrop();

        let mut exit_mini = false;
        let mut close_win = false;
        let mut enter_fs = false;

        let mini_key = format_shortcut_display(&self.settings.shortcuts.mini_player);
        let exit_tip = if mini_key == "Unbound" {
            "Exit mini player (Esc)".to_owned()
        } else {
            format!("Exit mini player ({mini_key} / Esc)")
        };

        // --- Pillola top-right: Esci dal Mini Player + Chiudi ---
        let top_resp = egui::Area::new(Id::new("kino_mini_top_pill"))
            .order(egui::Order::Middle)
            .anchor(egui::Align2::RIGHT_TOP, Vec2::new(-10.0, 10.0 - slide * 0.5))
            .show(ctx, |ui| {
                show_frosted_glass_pill(ui, 16, 6, 4, alpha, glass_intensity, backdrop, |ui| {
                    ui.set_height(26.0);
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;

                        if icon_circle_button(
                            ui,
                            Id::new("btn_mini_exit"),
                            26.0,
                            false,
                            alpha,
                            |p, r, c| draw_mini_player_icon(p, r, c, true),
                        )
                        .on_hover_text(exit_tip)
                        .clicked()
                        {
                            exit_mini = true;
                        }

                        // Pulsante chiusura compatto con hover rosso coerente con la title bar
                        let (close_rect, close_resp) =
                            ui.allocate_exact_size(Vec2::splat(26.0), Sense::click());
                        let close_hov = ui.ctx().animate_bool_with_time(
                            Id::new("btn_mini_close_h"),
                            close_resp.hovered(),
                            0.12,
                        );
                        let p = ui.painter();
                        if close_hov > 0.01 {
                            p.circle_filled(
                                close_rect.center(),
                                13.0,
                                with_alpha(Color32::from_rgb(232, 72, 85), close_hov * alpha),
                            );
                        }
                        let close_col = with_alpha(
                            lerp_color_rgb(TEXT_PRIMARY, ACCENT_ICE, close_hov),
                            alpha,
                        );
                        draw_close_icon(p, close_rect, close_col);
                        if close_resp.on_hover_text("Close").clicked() {
                            close_win = true;
                        }
                    });
                });
            });

        if top_resp.response.contains_pointer() {
            hovered = true;
        }

        // --- Pillola inferiore compatta per i controlli media ---
        if self.player.media().is_some() {
            let bot_resp = egui::Area::new(Id::new("kino_mini_bottom_pill"))
                .order(egui::Order::Middle)
                .anchor(egui::Align2::CENTER_BOTTOM, Vec2::new(0.0, -10.0 + slide * 0.6))
                .show(ctx, |ui| {
                    let pill_w = (screen.width() - 20.0).clamp(220.0, 420.0);
                    let pad_x: i8 = 12;
                    let inner_w = (pill_w - (pad_x as f32) * 2.0).max(196.0);
                    let bg_idx = ui.painter().add(egui::Shape::Noop);
                    let inner = egui::Frame::NONE
                        .inner_margin(egui::Margin::symmetric(pad_x, 7))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            ui.vertical(|ui| {
                                // Timeline compatta
                                let duration = self.player.duration_secs();
                                let current = self.player.position_secs();
                                let display_pos = self.scrub_value.unwrap_or(current);
                                let frac = if duration > 0.0 {
                                    (display_pos / duration).clamp(0.0, 1.0) as f32
                                } else {
                                    0.0
                                };
                                let show_times = inner_w >= 285.0;
                                let time_w = if duration >= 3600.0 { 48.0 } else { 34.0 };
                                let bar_w = if show_times {
                                    (inner_w - time_w * 2.0 - 12.0).max(80.0)
                                } else {
                                    inner_w
                                };
                                let audio_mode = self.is_audio_mode();
                                let row_h = if audio_mode { 20.0 } else { 16.0 };
                                ui.allocate_ui_with_layout(
                                    Vec2::new(inner_w, row_h),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 6.0;
                                        if show_times {
                                            let (cur_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(time_w, row_h),
                                                Sense::hover(),
                                            );
                                            paint_ink_centered_text(
                                                ui.painter(),
                                                cur_rect,
                                                egui::Align2::CENTER_CENTER,
                                                format_time(display_pos),
                                                font_medium(11.0),
                                                with_alpha(TEXT_PRIMARY, alpha),
                                            );
                                        }
                                        let (new_frac, dragging, released, _) = if audio_mode {
                                            waveform_progress_bar(
                                                ui,
                                                Id::new("mini_timeline_bar"),
                                                bar_w,
                                                row_h,
                                                frac,
                                                duration > 0.0,
                                                alpha,
                                                if duration > 0.0 { Some(duration) } else { None },
                                                &[],
                                                &self.audio_waveform,
                                                true,
                                            )
                                        } else {
                                            pill_progress_bar(
                                                ui,
                                                Id::new("mini_timeline_bar"),
                                                bar_w,
                                                row_h,
                                                frac,
                                                duration > 0.0,
                                                alpha,
                                                if duration > 0.0 { Some(duration) } else { None },
                                                &[],
                                            )
                                        };
                                        if duration > 0.0 {
                                            if dragging {
                                                self.scrub_value =
                                                    Some((new_frac as f64) * duration);
                                            } else if released {
                                                self.scrub_value = None;
                                                self.seek_and_track((new_frac as f64) * duration);
                                            }
                                        }
                                        if show_times {
                                            let (dur_rect, _) = ui.allocate_exact_size(
                                                Vec2::new(time_w, row_h),
                                                Sense::hover(),
                                            );
                                            paint_ink_centered_text(
                                                ui.painter(),
                                                dur_rect,
                                                egui::Align2::CENTER_CENTER,
                                                format_time(duration),
                                                font_medium(11.0),
                                                with_alpha(TEXT_MUTED, alpha),
                                            );
                                        }
                                    },
                                );

                                ui.add_space(4.0);

                                // Riga trasporto compatta a 3 colonne simmetriche
                                let row_h = 34.0;
                                let side_w = 32.0;
                                let center_w = (inner_w - side_w * 2.0).max(110.0);
                                let show_track_nav =
                                    self.playlist.len() > 1 && center_w >= 166.0;

                                ui.allocate_ui_with_layout(
                                    Vec2::new(inner_w, row_h),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.spacing_mut().item_spacing.x = 0.0;

                                        // Sinistra: Mute + scroll volume
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(side_w, row_h),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                let muted = self.player.is_muted();
                                                let vol = self.player.volume();
                                                let now = Instant::now();
                                                if let Some(until) = self.vol_scroll_until {
                                                    if now >= until {
                                                        self.vol_scroll_until = None;
                                                    } else {
                                                        ctx.request_repaint_after(
                                                            until.saturating_duration_since(now),
                                                        );
                                                    }
                                                }
                                                let eff_vol = if muted { 0.0 } else { vol };
                                                let show_vol_num =
                                                    self.vol_scroll_until.is_some();
                                                let num_t = ctx.animate_bool_with_time(
                                                    Id::new("mini_vol_num_fade"),
                                                    show_vol_num,
                                                    0.06,
                                                );
                                                let icon_alpha =
                                                    (1.0 - num_t / 0.45).clamp(0.0, 1.0);
                                                let num_alpha =
                                                    ((num_t - 0.55) / 0.45).clamp(0.0, 1.0);
                                                let pct_text =
                                                    format!("{}", (eff_vol * 100.0).round() as u32);

                                                let mute_resp = icon_circle_button(
                                                    ui,
                                                    Id::new("btn_mini_mute"),
                                                    26.0,
                                                    false,
                                                    alpha,
                                                    |p, r, c| {
                                                        if icon_alpha > 0.01 {
                                                            draw_volume_icon(
                                                                p,
                                                                r,
                                                                with_alpha(c, icon_alpha),
                                                                eff_vol,
                                                            );
                                                        }
                                                        if num_alpha > 0.01 {
                                                            paint_ink_centered_text(
                                                                p,
                                                                r,
                                                                egui::Align2::CENTER_CENTER,
                                                                pct_text.clone(),
                                                                font_semibold(11.0),
                                                                with_alpha(c, num_alpha),
                                                            );
                                                        }
                                                    },
                                                )
                                                .on_hover_text(format!(
                                                    "{} • Scroll to adjust volume",
                                                    format_tooltip_with_shortcut(
                                                        "Mute",
                                                        &self.settings.shortcuts.mute,
                                                    )
                                                ));
                                                if mute_resp.clicked() {
                                                    self.player.toggle_mute();
                                                }
                                                if mute_resp.hovered() {
                                                    self.handle_volume_icon_scroll(ctx, now);
                                                } else {
                                                    self.vol_scroll_accum = 0.0;
                                                }
                                            },
                                        );

                                        // Centro: [Prev], Back, Play/Pause, Fwd, [Next]
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(center_w, row_h),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                let spacing =
                                                    if show_track_nav { 5.0 } else { 8.0 };
                                                ui.spacing_mut().item_spacing.x = spacing;
                                                let controls_w = if show_track_nav {
                                                    24.0 + spacing
                                                        + 26.0
                                                        + spacing
                                                        + 32.0
                                                        + spacing
                                                        + 26.0
                                                        + spacing
                                                        + 24.0
                                                } else {
                                                    26.0 + spacing + 32.0 + spacing + 26.0
                                                };
                                                ui.add_space(
                                                    ((center_w - controls_w) * 0.5).max(0.0),
                                                );

                                                if show_track_nav {
                                                    let has_prev = self.playlist.has_prev();
                                                    let prev_tip = format_tooltip_with_shortcut(
                                                        "Previous track",
                                                        &self.settings.shortcuts.prev_track,
                                                    );
                                                    if icon_circle_button(
                                                        ui,
                                                        Id::new("btn_mini_prev"),
                                                        24.0,
                                                        false,
                                                        if has_prev {
                                                            alpha
                                                        } else {
                                                            alpha * 0.35
                                                        },
                                                        |p, r, c| {
                                                            draw_track_nav_icon(p, r, c, false)
                                                        },
                                                    )
                                                    .on_hover_text(prev_tip)
                                                    .clicked()
                                                        && has_prev
                                                    {
                                                        self.play_prev_track();
                                                    }
                                                }

                                                let step = self.settings.seek_step_secs;
                                                let step_lbl = step as u32;
                                                let back_tip = format_tooltip_with_shortcut(
                                                    &format!("Back {step_lbl}s"),
                                                    &self.settings.shortcuts.seek_back,
                                                );
                                                if icon_circle_button(
                                                    ui,
                                                    Id::new("btn_mini_back"),
                                                    26.0,
                                                    false,
                                                    alpha,
                                                    |p, r, c| draw_skip_icon(p, r, c, false),
                                                )
                                                .on_hover_text(back_tip)
                                                .clicked()
                                                {
                                                    self.seek_relative_with_feedback(-step);
                                                }

                                                let morph = self.play_morph;
                                                let tip = format_tooltip_with_shortcut(
                                                    if self.player.is_playing() {
                                                        "Pause"
                                                    } else {
                                                        "Play"
                                                    },
                                                    &self.settings.shortcuts.play_pause,
                                                );
                                                if icon_circle_button(
                                                    ui,
                                                    Id::new("btn_mini_play"),
                                                    32.0,
                                                    true,
                                                    alpha,
                                                    |p, r, c| draw_morph_play_pause(p, r, c, morph),
                                                )
                                                .on_hover_text(tip)
                                                .clicked()
                                                {
                                                    self.toggle_play_pause_with_feedback();
                                                }

                                                let fwd_tip = format_tooltip_with_shortcut(
                                                    &format!("Forward {step_lbl}s"),
                                                    &self.settings.shortcuts.seek_forward,
                                                );
                                                if icon_circle_button(
                                                    ui,
                                                    Id::new("btn_mini_fwd"),
                                                    26.0,
                                                    false,
                                                    alpha,
                                                    |p, r, c| draw_skip_icon(p, r, c, true),
                                                )
                                                .on_hover_text(fwd_tip)
                                                .clicked()
                                                {
                                                    self.seek_relative_with_feedback(step);
                                                }

                                                if show_track_nav {
                                                    let has_next = self.playlist.has_next();
                                                    let next_tip = format_tooltip_with_shortcut(
                                                        "Next track",
                                                        &self.settings.shortcuts.next_track,
                                                    );
                                                    if icon_circle_button(
                                                        ui,
                                                        Id::new("btn_mini_next"),
                                                        24.0,
                                                        false,
                                                        if has_next {
                                                            alpha
                                                        } else {
                                                            alpha * 0.35
                                                        },
                                                        |p, r, c| {
                                                            draw_track_nav_icon(p, r, c, true)
                                                        },
                                                    )
                                                    .on_hover_text(next_tip)
                                                    .clicked()
                                                        && has_next
                                                    {
                                                        self.play_next_track();
                                                    }
                                                }
                                            },
                                        );

                                        // Destra: Fullscreen
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(side_w, row_h),
                                            Layout::right_to_left(Align::Center),
                                            |ui| {
                                                let mini_fs_tip = format_tooltip_with_shortcut(
                                                    "Fullscreen",
                                                    &self.settings.shortcuts.fullscreen,
                                                );
                                                if icon_circle_button(
                                                    ui,
                                                    Id::new("btn_mini_fs"),
                                                    26.0,
                                                    false,
                                                    alpha,
                                                    |p, r, c| draw_fullscreen_icon(p, r, c, false),
                                                )
                                                .on_hover_text(mini_fs_tip)
                                                .clicked()
                                                {
                                                    enter_fs = true;
                                                }
                                            },
                                        );
                                    },
                                );
                            });
                        });
                    let shapes = build_frosted_glass_shapes(
                        inner.response.rect,
                        20.0,
                        alpha,
                        glass_intensity,
                        backdrop,
                    );
                    ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
                });

            if bot_resp.response.contains_pointer() {
                hovered = true;
            }
        }

        self.hud_hovered = hovered;

        if close_win {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if exit_mini {
            self.exit_mini_player(ctx);
        } else if enter_fs {
            self.toggle_fullscreen(ctx);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_hud_popover(
        &mut self,
        ctx: &egui::Context,
        popover: HudPopover,
        bot_rect: Rect,
        alpha: f32,
        pop_t: f32,
        interactive: bool,
        glass_intensity: f32,
    ) -> egui::Response {
        let backdrop = self.current_glass_backdrop();
        let eased = ease_out_cubic(pop_t);
        let pop_alpha = alpha * eased;
        let pop_slide = (1.0 - eased) * 8.0;
        egui::Area::new(Id::new("kino_hud_popover"))
            .order(egui::Order::Foreground)
            .interactable(interactive)
            .pivot(egui::Align2::RIGHT_BOTTOM)
            .fixed_pos(Pos2::new(bot_rect.right(), bot_rect.top() - 10.0 + pop_slide))
            .show(ctx, |ui| {
                let bg_idx = ui.painter().add(egui::Shape::Noop);
                let inner = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(16, 14))
                    .show(ui, |ui| match popover {
                        HudPopover::Speed => self.render_speed_popover(ui, pop_alpha),
                        HudPopover::Equalizer => self.render_eq_popover(ui, pop_alpha),
                        HudPopover::Image => self.render_image_popover(ui, pop_alpha),
                        HudPopover::Chapters => self.render_chapters_popover(ui, pop_alpha),
                        HudPopover::Subtitles => self.render_subtitles_popover(ui, pop_alpha),
                        HudPopover::Playlist => self.render_playlist_popover(ui, pop_alpha),
                        HudPopover::None => {}
                    });
                let mut shapes = build_frosted_glass_shapes(
                    inner.response.rect,
                    20.0,
                    pop_alpha,
                    glass_intensity,
                    backdrop,
                );
                shapes.push(egui::Shape::rect_filled(
                    inner.response.rect,
                    CornerRadius::same(20),
                    with_alpha(Color32::from_rgba_unmultiplied(10, 12, 18, 92), pop_alpha),
                ));
                ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
            })
            .response
    }

    fn render_speed_popover(&mut self, ui: &mut egui::Ui, alpha: f32) {
        let card_w = 240.0;
        ui.set_width(card_w);
        let current = self.speed_drag.unwrap_or_else(|| self.player.speed());
        let is_default = (current - 1.0).abs() < 0.01;
        let active_t = ui
            .ctx()
            .animate_bool_with_time(Id::new("spd_nondefault"), !is_default, 0.14);
        let slide_t = ease_out_cubic(active_t);
        let val_col = with_alpha(lerp_color_rgb(TEXT_MUTED, ACCENT_GLOW, active_t), alpha);

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let (title_rect, _) = ui.allocate_exact_size(Vec2::new(56.0, 24.0), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    title_rect,
                    egui::Align2::LEFT_CENTER,
                    "Speed".to_owned(),
                    font_semibold(13.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    if slide_t > 0.005 {
                        let slot_w = (46.0 + 8.0) * slide_t;
                        let (slot_rect, _) =
                            ui.allocate_exact_size(Vec2::new(slot_w, 24.0), Sense::hover());
                        if !is_default {
                            let chip_rect = Rect::from_min_size(
                                Pos2::new(slot_rect.right() - 46.0, slot_rect.top()),
                                Vec2::new(46.0, 24.0),
                            );
                            let mut chip_ui = ui.new_child(
                                egui::UiBuilder::new()
                                    .max_rect(chip_rect)
                                    .layout(Layout::left_to_right(Align::Center)),
                            );
                            if compact_chip(
                                &mut chip_ui,
                                Id::new("spd_reset"),
                                "Reset",
                                false,
                                alpha * (slide_t * slide_t),
                                46.0,
                            )
                            .clicked()
                            {
                                self.speed_drag = None;
                                self.player.set_speed(1.0);
                                self.last_activity = Instant::now();
                            }
                        }
                    }
                    let val_text = format_speed(current);
                    let val_font = font_semibold(12.5);
                    let val_w = ui
                        .painter()
                        .layout_no_wrap(val_text.clone(), val_font.clone(), val_col)
                        .size()
                        .x
                        .ceil()
                        .max(24.0);
                    let (val_rect, _) =
                        ui.allocate_exact_size(Vec2::new(val_w, 24.0), Sense::hover());
                    paint_ink_centered_text(
                        ui.painter(),
                        val_rect,
                        egui::Align2::RIGHT_CENTER,
                        val_text,
                        val_font,
                        val_col,
                    );
                });
            },
        );

        ui.add_space(6.0);

        let target_frac = ((current - MIN_SPEED) / (MAX_SPEED - MIN_SPEED)).clamp(0.0, 1.0) as f32;
        let anim_frac = ui.ctx().animate_value_with_time(
            Id::new("speed_slider_pos"),
            target_frac,
            if self.speed_drag.is_some() { 0.0 } else { 0.18 },
        );
        let (new_frac, dragging, released, _) = pill_progress_bar(
            ui,
            Id::new("speed_slider"),
            card_w,
            20.0,
            anim_frac,
            true,
            alpha,
            None,
            &[],
        );
        let raw_speed = MIN_SPEED + (new_frac as f64) * (MAX_SPEED - MIN_SPEED);
        let snapped = (raw_speed * 20.0).round() / 20.0;
        if dragging {
            self.speed_drag = Some(snapped.clamp(MIN_SPEED, MAX_SPEED));
            self.last_activity = Instant::now();
        } else if released {
            self.speed_drag = None;
            self.player.set_speed(snapped.clamp(MIN_SPEED, MAX_SPEED));
            self.last_activity = Instant::now();
        }

        ui.add_space(6.0);

        let chip_w = (card_w - 18.0) / 4.0;
        let rows = [[0.5_f64, 0.75, 1.0, 1.25], [1.5, 2.0, 3.0, 4.0]];
        for (row_idx, row) in rows.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for &preset in row {
                    let active = (current - preset).abs() < 0.02;
                    if compact_chip(
                        ui,
                        Id::new(("spd_chip", (preset * 100.0) as i32)),
                        &format_speed(preset),
                        active,
                        alpha,
                        chip_w,
                    )
                    .clicked()
                    {
                        self.speed_drag = None;
                        self.player.set_speed(preset);
                        self.last_activity = Instant::now();
                    }
                }
            });
            if row_idx == 0 {
                ui.add_space(6.0);
            }
        }
    }

    fn render_eq_popover(&mut self, ui: &mut egui::Ui, alpha: f32) {
        let card_w = 256.0;
        ui.set_width(card_w);
        let mut eq = self.player.eq();
        let mut changed = false;
        let reset_t = ui
            .ctx()
            .animate_bool_with_time(Id::new("eq_nonflat"), !eq.is_flat(), 0.18);

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let (title_rect, _) = ui.allocate_exact_size(Vec2::new(76.0, 24.0), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    title_rect,
                    egui::Align2::LEFT_CENTER,
                    "Equalizer".to_owned(),
                    font_semibold(13.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !eq.is_flat()
                        && compact_chip(
                            ui,
                            Id::new("eq_reset"),
                            "Reset",
                            false,
                            alpha * reset_t.max(0.25),
                            46.0,
                        )
                        .clicked()
                    {
                        eq = EqBands::default();
                        changed = true;
                    }
                });
            },
        );

        ui.add_space(6.0);

        let presets: [(&str, EqBands); 4] = [
            ("Flat", EqBands { bass_db: 0.0, mid_db: 0.0, treble_db: 0.0 }),
            ("Bass", EqBands { bass_db: 6.0, mid_db: 0.0, treble_db: 1.5 }),
            ("Vocal", EqBands { bass_db: -2.0, mid_db: 4.5, treble_db: 2.0 }),
            ("Cinema", EqBands { bass_db: 4.5, mid_db: 1.0, treble_db: 3.5 }),
        ];
        let chip_w = (card_w - 18.0) / 4.0;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for (name, preset) in presets {
                let active = (eq.bass_db - preset.bass_db).abs() < 0.25
                    && (eq.mid_db - preset.mid_db).abs() < 0.25
                    && (eq.treble_db - preset.treble_db).abs() < 0.25;
                if compact_chip(ui, Id::new(("eq_preset", name)), name, active, alpha, chip_w)
                    .clicked()
                {
                    eq = preset;
                    changed = true;
                }
            }
        });

        ui.add_space(8.0);

        if eq_band_row(ui, "eq_bass", "Bass", &mut eq.bass_db, card_w, alpha) {
            changed = true;
        }
        ui.add_space(4.0);
        if eq_band_row(ui, "eq_mid", "Mid", &mut eq.mid_db, card_w, alpha) {
            changed = true;
        }
        ui.add_space(4.0);
        if eq_band_row(ui, "eq_treble", "Treble", &mut eq.treble_db, card_w, alpha) {
            changed = true;
        }

        if changed {
            self.player.set_eq(eq);
            self.last_activity = Instant::now();
        }

        if self.player.media().is_some_and(|m| m.video.is_some() && m.audio.is_some()) {
            let cur_delay = self.player.audio_delay_secs();
            if let Some(new_delay) = sync_delay_row(
                ui,
                Id::new("eq_audio_sync"),
                "Audio sync",
                cur_delay,
                AUDIO_DELAY_STEP_SECS,
                &self.settings.shortcuts.reset_sync,
                card_w,
                alpha,
            ) {
                let applied = self.player.set_audio_delay(new_delay);
                self.show_osd_toast(
                    OsdIcon::AudioSync,
                    "Audio sync",
                    format_delay_ms(applied),
                    OSD_SYNC_DURATION_SECS,
                );
                self.last_activity = Instant::now();
            }
        }
    }

    fn render_image_popover(&mut self, ui: &mut egui::Ui, alpha: f32) {
        let card_w = 276.0;
        ui.set_width(card_w);
        let mut img = self.image_controls;
        let mut changed = false;
        let reset_t = ui
            .ctx()
            .animate_bool_with_time(Id::new("img_nondef"), !img.is_default(), 0.18);

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let (title_rect, _) = ui.allocate_exact_size(Vec2::new(96.0, 24.0), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    title_rect,
                    egui::Align2::LEFT_CENTER,
                    "Picture".to_owned(),
                    font_semibold(13.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if !img.is_default()
                        && compact_chip(
                            ui,
                            Id::new("img_reset"),
                            "Reset",
                            false,
                            alpha * reset_t.max(0.25),
                            46.0,
                        )
                        .clicked()
                    {
                        img = ImageControls::default();
                        changed = true;
                    }
                });
            },
        );

        ui.add_space(8.0);

        if image_slider_row(
            ui,
            "img_brightness",
            "\u{e3ab}",
            "Brightness",
            &mut img.brightness,
            -0.5,
            0.5,
            0.0,
            0.01,
            |v| {
                let pct = (v * 100.0).round() as i32;
                if pct == 0 {
                    "0%".to_string()
                } else {
                    format!("{pct:+}%")
                }
            },
            card_w,
            alpha,
        ) {
            changed = true;
        }
        ui.add_space(5.0);
        if image_slider_row(
            ui,
            "img_contrast",
            "\u{eb37}",
            "Contrast",
            &mut img.contrast,
            0.5,
            1.5,
            1.0,
            0.01,
            |v| format!("{}%", (v * 100.0).round() as i32),
            card_w,
            alpha,
        ) {
            changed = true;
        }
        ui.add_space(5.0);
        if image_slider_row(
            ui,
            "img_zoom",
            "\u{e8ff}",
            "Zoom",
            &mut img.zoom,
            VIDEO_ZOOM_MIN,
            VIDEO_ZOOM_MAX,
            VIDEO_ZOOM_MIN,
            0.05,
            |v| format!("{}%", (v * 100.0).round() as i32),
            card_w,
            alpha,
        ) {
            if !img.is_zoomed() {
                img.pan = Vec2::ZERO;
            }
            changed = true;
        }

        ui.add_space(10.0);

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 20.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (ico_rect, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
                draw_aspect_ratio_icon(ui.painter(), ico_rect, with_alpha(TEXT_MUTED, alpha));
                let (lbl_rect, _) =
                    ui.allocate_exact_size(Vec2::new(110.0, 20.0), Sense::hover());
                paint_cap_centered_text(
                    ui.painter(),
                    lbl_rect,
                    egui::Align2::LEFT_CENTER,
                    "Aspect ratio".to_owned(),
                    font_medium(12.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
            },
        );
        ui.add_space(5.0);

        let chip_w = (card_w - 12.0) / 3.0;
        for row in AspectRatio::ALL.chunks(3) {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for &ar in row {
                    if compact_chip(
                        ui,
                        Id::new(("img_ar", ar.label())),
                        ar.label(),
                        img.aspect_ratio == ar,
                        alpha,
                        chip_w,
                    )
                    .clicked()
                    {
                        img.aspect_ratio = ar;
                        changed = true;
                    }
                }
            });
            ui.add_space(5.0);
        }

        if changed {
            self.image_controls = img;
            self.apply_image_controls();
            self.last_activity = Instant::now();
        }

        let hdr_color = self
            .player
            .media()
            .and_then(|m| m.video.as_ref())
            .filter(|v| v.is_hdr())
            .map(|v| (v.hdr_badge().unwrap_or("HDR"), v.color_info));

        if let Some((hdr_label, hdr_info)) = hdr_color {
            ui.add_space(5.0);
            ui.allocate_ui_with_layout(
                Vec2::new(card_w, 20.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    let (lbl_rect, _) =
                        ui.allocate_exact_size(Vec2::new(140.0, 20.0), Sense::hover());
                    paint_cap_centered_text(
                        ui.painter(),
                        lbl_rect,
                        egui::Align2::LEFT_CENTER,
                        "HDR tone mapping".to_owned(),
                        font_medium(12.0),
                        with_alpha(TEXT_PRIMARY, alpha),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let meta = if hdr_info.peak_nits > 203.0 {
                            format!("{hdr_label} · {} nits", hdr_info.peak_nits.round() as u32)
                        } else {
                            hdr_label.to_owned()
                        };
                        let (meta_rect, _) =
                            ui.allocate_exact_size(Vec2::new(124.0, 20.0), Sense::hover());
                        paint_cap_centered_text(
                            ui.painter(),
                            meta_rect,
                            egui::Align2::RIGHT_CENTER,
                            meta,
                            font_medium(11.0),
                            with_alpha(ACCENT_GLOW, alpha * 0.9),
                        );
                    });
                },
            );
            ui.add_space(5.0);
            let tm_chip_w = (card_w - 18.0) / 4.0;
            let mut tm_changed = false;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                for mode in ToneMappingMode::ALL {
                    if compact_chip(
                        ui,
                        Id::new(("img_hdr_tm", mode.label())),
                        mode.label(),
                        self.settings.hdr_tone_mapping == mode,
                        alpha,
                        tm_chip_w,
                    )
                    .on_hover_text(mode.description())
                    .clicked()
                    {
                        if self.settings.hdr_tone_mapping != mode {
                            self.settings.hdr_tone_mapping = mode;
                            tm_changed = true;
                        }
                    }
                }
            });
            if tm_changed {
                self.video_renderer
                    .lock()
                    .unwrap()
                    .set_tone_mapping(self.settings.hdr_tone_mapping);
                self.settings.save();
                self.last_activity = Instant::now();
                ui.ctx().request_repaint();
            }
        }
    }

    fn render_chapters_popover(&mut self, ui: &mut egui::Ui, alpha: f32) {
        let card_w = 296.0;
        ui.set_width(card_w);
        let chapters: Vec<Chapter> = self
            .player
            .media()
            .map(|m| m.chapters.clone())
            .unwrap_or_default();
        let pos = self.scrub_value.unwrap_or_else(|| self.player.position_secs());
        let active_idx = chapter_index_at(&chapters, pos);
        let mut seek_to: Option<f64> = None;
        let mut go_prev = false;
        let mut go_next = false;

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let (title_rect, _) =
                    ui.allocate_exact_size(Vec2::new(130.0, 24.0), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    title_rect,
                    egui::Align2::LEFT_CENTER,
                    format!("Chapters ({})", chapters.len()),
                    font_semibold(13.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let next_ch_tip = format_tooltip_with_shortcut(
                        "Next chapter",
                        &self.settings.shortcuts.next_chapter,
                    );
                    if compact_chip(ui, Id::new("ch_next_btn"), "Next", false, alpha, 44.0)
                        .on_hover_text(next_ch_tip)
                        .clicked()
                    {
                        go_next = true;
                    }
                    let prev_ch_tip = format_tooltip_with_shortcut(
                        "Previous chapter",
                        &self.settings.shortcuts.prev_chapter,
                    );
                    if compact_chip(ui, Id::new("ch_prev_btn"), "Prev", false, alpha, 44.0)
                        .on_hover_text(prev_ch_tip)
                        .clicked()
                    {
                        go_prev = true;
                    }
                });
            },
        );

        ui.add_space(8.0);

        egui::ScrollArea::vertical()
            .id_salt("kino_chapters_scroll")
            .max_height(250.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(card_w);
                ui.spacing_mut().item_spacing.y = 4.0;
                for (idx, ch) in chapters.iter().enumerate() {
                    let is_active = active_idx == Some(idx);
                    let row_id = Id::new(("ch_row", idx));
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(card_w, 30.0), Sense::click());
                    let hover_t = ui
                        .ctx()
                        .animate_bool_with_time(row_id.with("h"), resp.hovered(), 0.12);
                    let active_t = ui
                        .ctx()
                        .animate_bool_with_time(row_id.with("a"), is_active, 0.14);
                    let p = ui.painter();

                    let idle_fill = Color32::from_rgba_unmultiplied(
                        255,
                        255,
                        255,
                        (10.0 + hover_t * 18.0) as u8,
                    );
                    let act_fill = Color32::from_rgba_unmultiplied(
                        ACCENT_ORANGE.r(),
                        ACCENT_ORANGE.g(),
                        ACCENT_ORANGE.b(),
                        (54.0 + hover_t * 22.0) as u8,
                    );
                    p.rect_filled(
                        rect,
                        CornerRadius::same(10),
                        with_alpha(lerp_color_rgba(idle_fill, act_fill, active_t), alpha),
                    );
                    if active_t > 0.01 {
                        p.rect_stroke(
                            rect,
                            CornerRadius::same(10),
                            Stroke::new(
                                1.0_f32,
                                with_alpha(
                                    Color32::from_rgba_unmultiplied(
                                        ACCENT_GLOW.r(),
                                        ACCENT_GLOW.g(),
                                        ACCENT_GLOW.b(),
                                        (130.0 * active_t) as u8,
                                    ),
                                    alpha,
                                ),
                            ),
                            StrokeKind::Inside,
                        );
                    }

                    let ts_text = format_time(ch.start_secs);
                    let ts_w = if ch.start_secs >= 3600.0 { 54.0 } else { 42.0 };
                    let text_col = with_alpha(
                        lerp_color_rgb(
                            lerp_color_rgb(TEXT_PRIMARY, ACCENT_ICE, hover_t),
                            ACCENT_ICE,
                            active_t,
                        ),
                        alpha,
                    );
                    let mut job = egui::text::LayoutJob::single_section(
                        format!("{}. {}", idx + 1, ch.title),
                        egui::TextFormat {
                            font_id: if is_active {
                                font_semibold(12.0)
                            } else {
                                font_medium(12.0)
                            },
                            color: text_col,
                            ..Default::default()
                        },
                    );
                    job.wrap = egui::text::TextWrapping {
                        max_width: (card_w - 22.0 - ts_w).max(60.0),
                        max_rows: 1,
                        break_anywhere: true,
                        overflow_character: Some('…'),
                    };
                    let galley = p.layout_job(job);
                    let text_y = rect.center().y - galley.mesh_bounds.center().y;
                    p.galley(Pos2::new(rect.left() + 10.0, text_y), galley, text_col);

                    let ts_rect = Rect::from_min_max(
                        Pos2::new(rect.right() - ts_w - 8.0, rect.top()),
                        Pos2::new(rect.right() - 10.0, rect.bottom()),
                    );
                    paint_ink_centered_text(
                        p,
                        ts_rect,
                        egui::Align2::RIGHT_CENTER,
                        ts_text,
                        font_medium(11.0),
                        with_alpha(
                            lerp_color_rgb(TEXT_MUTED, ACCENT_ICE, active_t),
                            alpha,
                        ),
                    );

                    if resp.clicked() {
                        seek_to = Some(ch.start_secs);
                    }
                }
            });

        if go_prev {
            self.jump_prev_chapter();
        } else if go_next {
            self.jump_next_chapter();
        } else if let Some(target) = seek_to {
            self.seek_and_track(target);
            self.last_activity = Instant::now();
        }
    }

    fn render_subtitles_overlay(&mut self, ctx: &egui::Context, ui: &mut egui::Ui, stage_rect: Rect) {
        let pos = self.scrub_value.unwrap_or_else(|| self.player.position_secs());

        if let Some((key, cue)) = self.subtitles.active_bitmap(pos) {
            if self.bitmap_sub_cache.key != Some(key) {
                self.bitmap_sub_cache.key = Some(key);
                self.bitmap_sub_cache.canvas_w = cue.canvas_w.max(1);
                self.bitmap_sub_cache.canvas_h = cue.canvas_h.max(1);
                self.bitmap_sub_cache.rects.clear();
                for (i, r) in cue.rects.iter().enumerate() {
                    let rgba = r.decode_rgba();
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [r.width as usize, r.height as usize],
                        &rgba,
                    );
                    let tex = ctx.load_texture(
                        format!("kino_bsub_{i}"),
                        img,
                        egui::TextureOptions::LINEAR,
                    );
                    self.bitmap_sub_cache
                        .rects
                        .push((tex, r.x, r.y, r.width, r.height));
                }
            }

            let cw = self.bitmap_sub_cache.canvas_w.max(1) as f32;
            let ch = self.bitmap_sub_cache.canvas_h.max(1) as f32;
            let sx = stage_rect.width() / cw;
            let sy = stage_rect.height() / ch;
            let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            for (tex, x, y, w, h) in &self.bitmap_sub_cache.rects {
                let dst = Rect::from_min_size(
                    Pos2::new(stage_rect.left() + (*x as f32) * sx, stage_rect.top() + (*y as f32) * sy),
                    Vec2::new((*w as f32) * sx, (*h as f32) * sy),
                );
                ui.painter().image(tex.id(), dst, uv, Color32::WHITE);
            }
            return;
        }

        let Some(text) = self.subtitles.active_text(pos) else {
            return;
        };

        let base_size = if self.mini_player {
            (stage_rect.height() * 0.056).clamp(11.0, 22.0)
        } else {
            (stage_rect.height() * 0.042).clamp(16.0, 34.0)
        };
        let font_size = if self.mini_player {
            (base_size * self.settings.subtitle_size).clamp(10.0, 28.0)
        } else {
            (base_size * self.settings.subtitle_size).clamp(13.0, 44.0)
        };
        let max_w = (stage_rect.width() * 0.86).max(160.0);

        let mut job = egui::text::LayoutJob::default();
        job.halign = Align::Center;
        job.wrap.max_width = max_w;
        job.append(
            &text,
            0.0,
            egui::TextFormat {
                font_id: font_semibold(font_size),
                color: ACCENT_ICE,
                ..Default::default()
            },
        );

        let painter = ui.painter();
        let galley = painter.layout_job(job);
        let text_size = galley.size();
        let pad = if self.mini_player {
            Vec2::new(10.0, 4.0)
        } else {
            Vec2::new(14.0, 7.0)
        };
        let box_size = text_size + pad * 2.0;

        let base_margin = if self.mini_player {
            (stage_rect.height() * 0.045).clamp(10.0, 22.0)
        } else {
            (stage_rect.height() * 0.055).clamp(22.0, 52.0)
        };
        let hud_lift = smoothstep(self.hud_alpha) * if self.mini_player { 68.0 } else { 104.0 };
        let min_hud_pad = if self.mini_player { 12.0 } else { 18.0 };
        let bottom_y = (stage_rect.bottom() - base_margin.max(min_hud_pad + hud_lift))
            .max(stage_rect.top() + box_size.y + 8.0);
        let center_x = stage_rect.center().x;
        let bg_rect = Rect::from_min_size(
            Pos2::new(center_x - box_size.x * 0.5, bottom_y - box_size.y),
            box_size,
        );

        painter.rect_filled(
            bg_rect,
            CornerRadius::same(10),
            Color32::from_rgba_unmultiplied(8, 10, 15, 192),
        );
        // LayoutJob con halign=Center posiziona il testo rispetto a pos.x come asse centrale
        let text_pos = Pos2::new(center_x, bg_rect.top() + pad.y);
        painter.galley(text_pos, galley, ACCENT_ICE);
    }

    fn render_subtitles_popover(&mut self, ui: &mut egui::Ui, alpha: f32) {
        let card_w = 248.0;
        ui.set_width(card_w);
        let mut load_clicked = false;
        let mut selected: Option<Option<usize>> = None;

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                let (title_rect, _) = ui.allocate_exact_size(Vec2::new(90.0, 24.0), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    title_rect,
                    egui::Align2::LEFT_CENTER,
                    "Subtitles".to_owned(),
                    font_semibold(13.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if compact_chip(ui, Id::new("sub_load_btn"), "Load...", false, alpha, 56.0)
                        .clicked()
                    {
                        load_clicked = true;
                    }
                });
            },
        );

        ui.add_space(8.0);

        let active_idx = self.subtitles.active_index();
        let is_loading = self.subtitles.is_loading();
        let track_labels: Vec<(usize, String)> = self
            .subtitles
            .tracks()
            .iter()
            .enumerate()
            .map(|(i, t)| (i, t.label.clone()))
            .collect();

        egui::ScrollArea::vertical()
            .id_salt("kino_sub_tracks_scroll")
            .max_height(210.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(card_w);
                ui.spacing_mut().item_spacing.y = 4.0;

                if subtitle_track_row(
                    ui,
                    Id::new("sub_track_off"),
                    "Off",
                    active_idx.is_none(),
                    false,
                    card_w,
                    alpha,
                )
                .clicked()
                {
                    selected = Some(None);
                }

                for (idx, label) in &track_labels {
                    let is_active = active_idx == Some(*idx);
                    let row_loading = is_active && is_loading;
                    if subtitle_track_row(
                        ui,
                        Id::new(("sub_track", *idx)),
                        label,
                        is_active,
                        row_loading,
                        card_w,
                        alpha,
                    )
                    .clicked()
                    {
                        selected = Some(Some(*idx));
                    }
                }
            });

        if track_labels.is_empty() {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(
                    "No subtitle tracks detected.\nLoad or drop .srt, .vtt, .ass, .sup or .idx",
                )
                .size(11.5)
                .color(with_alpha(TEXT_MUTED, alpha)),
            );
        }

        if let Some(err) = self.subtitles.last_error() {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new(err)
                    .size(11.5)
                    .color(with_alpha(ERROR_CORAL, alpha)),
            );
        }

        if let Some(choice) = selected {
            self.subtitles.select_track(choice);
            self.bitmap_sub_cache.clear();
            self.last_activity = Instant::now();
        }
        if load_clicked {
            self.pick_and_load_subtitle();
        }

        let cur_sub_delay = self.subtitles.delay_secs();
        if let Some(new_delay) = sync_delay_row(
            ui,
            Id::new("sub_sync_row"),
            "Subtitle sync",
            cur_sub_delay,
            SUBTITLE_DELAY_STEP_SECS,
            &self.settings.shortcuts.reset_sync,
            card_w,
            alpha,
        ) {
            let applied = self.subtitles.set_delay_secs(new_delay);
            self.bitmap_sub_cache.clear();
            self.show_osd_toast(
                OsdIcon::SubtitleSync,
                "Subtitle sync",
                format_delay_ms(applied),
                OSD_SYNC_DURATION_SECS,
            );
            self.last_activity = Instant::now();
        }
    }

    fn render_playlist_popover(&mut self, ui: &mut egui::Ui, alpha: f32) {
        let card_w = 304.0;
        ui.set_width(card_w);
        let mut add_clicked = false;
        let mut save_clicked = false;
        let mut clear_clicked = false;
        let mut toggle_shuffle = false;
        let mut cycle_repeat = false;
        let mut play_idx: Option<usize> = None;
        let mut remove_idx: Option<usize> = None;
        let mut move_op: Option<(usize, usize)> = None;

        let shuffle_on = self.playlist.shuffle();
        let repeat_mode = self.playlist.repeat();
        let pl_len = self.playlist.len();
        let cur_idx = self.playlist.current_index();

        ui.allocate_ui_with_layout(
            Vec2::new(card_w, 24.0),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (title_rect, _) = ui.allocate_exact_size(Vec2::new(82.0, 24.0), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    title_rect,
                    egui::Align2::LEFT_CENTER,
                    format!("Playlist ({pl_len})"),
                    font_semibold(13.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if compact_chip(ui, Id::new("pl_add_btn"), "+ Add", false, alpha, 48.0)
                        .on_hover_text("Add files or playlists")
                        .clicked()
                    {
                        add_clicked = true;
                    }
                    if pl_len > 0
                        && compact_chip(ui, Id::new("pl_save_btn"), "Save", false, alpha, 42.0)
                            .on_hover_text("Save playlist as .m3u8")
                            .clicked()
                    {
                        save_clicked = true;
                    }
                    if pl_len > 1
                        && compact_chip(ui, Id::new("pl_clear_btn"), "Clear", false, alpha, 44.0)
                            .on_hover_text("Keep only current track")
                            .clicked()
                    {
                        clear_clicked = true;
                    }

                    let rep_active = repeat_mode != RepeatMode::Off;
                    let rep_tip = match repeat_mode {
                        RepeatMode::Off => "Repeat: Off",
                        RepeatMode::All => "Repeat: All",
                        RepeatMode::One => "Repeat: One",
                    };
                    if icon_circle_button(
                        ui,
                        Id::new("pl_repeat_btn"),
                        24.0,
                        false,
                        alpha,
                        |p, r, c| {
                            let col = if rep_active {
                                with_alpha(ACCENT_GLOW, alpha)
                            } else {
                                c
                            };
                            draw_repeat_icon(p, r, col, repeat_mode == RepeatMode::One);
                        },
                    )
                    .on_hover_text(rep_tip)
                    .clicked()
                    {
                        cycle_repeat = true;
                    }

                    if icon_circle_button(
                        ui,
                        Id::new("pl_shuffle_btn"),
                        24.0,
                        false,
                        alpha,
                        |p, r, c| {
                            let col = if shuffle_on {
                                with_alpha(ACCENT_GLOW, alpha)
                            } else {
                                c
                            };
                            draw_shuffle_icon(p, r, col);
                        },
                    )
                    .on_hover_text(if shuffle_on {
                        "Shuffle: On"
                    } else {
                        "Shuffle: Off"
                    })
                    .clicked()
                    {
                        toggle_shuffle = true;
                    }
                });
            },
        );

        ui.add_space(8.0);

        let items_snapshot: Vec<(usize, String, Option<u64>)> = self
            .playlist
            .items()
            .iter()
            .enumerate()
            .map(|(i, it)| (i, it.title.clone(), it.duration_secs))
            .collect();

        egui::ScrollArea::vertical()
            .id_salt("kino_playlist_scroll")
            .max_height(250.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.set_width(card_w);
                ui.spacing_mut().item_spacing.y = 4.0;
                for (idx, title, dur) in &items_snapshot {
                    let is_active = cur_idx == Some(*idx);
                    let row_id = Id::new(("pl_row", *idx));
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(card_w, 30.0), Sense::click());
                    let hover_t = ui
                        .ctx()
                        .animate_bool_with_time(row_id.with("h"), resp.hovered(), 0.12);
                    let active_t = ui
                        .ctx()
                        .animate_bool_with_time(row_id.with("a"), is_active, 0.14);
                    let p = ui.painter();

                    let idle_fill = Color32::from_rgba_unmultiplied(
                        255,
                        255,
                        255,
                        (10.0 + hover_t * 18.0) as u8,
                    );
                    let act_fill = Color32::from_rgba_unmultiplied(
                        ACCENT_ORANGE.r(),
                        ACCENT_ORANGE.g(),
                        ACCENT_ORANGE.b(),
                        (54.0 + hover_t * 22.0) as u8,
                    );
                    p.rect_filled(
                        rect,
                        CornerRadius::same(10),
                        with_alpha(lerp_color_rgba(idle_fill, act_fill, active_t), alpha),
                    );
                    if active_t > 0.01 {
                        p.rect_stroke(
                            rect,
                            CornerRadius::same(10),
                            Stroke::new(
                                1.0_f32,
                                with_alpha(
                                    Color32::from_rgba_unmultiplied(
                                        ACCENT_GLOW.r(),
                                        ACCENT_GLOW.g(),
                                        ACCENT_GLOW.b(),
                                        (130.0 * active_t) as u8,
                                    ),
                                    alpha,
                                ),
                            ),
                            StrokeKind::Inside,
                        );
                    }

                    let row_hovered = ui.rect_contains_pointer(rect);
                    let right_reserve = if row_hovered { 68.0 } else if dur.is_some() { 46.0 } else { 12.0 };
                    let text_col = with_alpha(
                        lerp_color_rgb(
                            lerp_color_rgb(TEXT_PRIMARY, ACCENT_ICE, hover_t),
                            ACCENT_ICE,
                            active_t,
                        ),
                        alpha,
                    );
                    let mut job = egui::text::LayoutJob::single_section(
                        format!("{}. {title}", idx + 1),
                        egui::TextFormat {
                            font_id: if is_active {
                                font_semibold(12.0)
                            } else {
                                font_medium(12.0)
                            },
                            color: text_col,
                            ..Default::default()
                        },
                    );
                    job.wrap = egui::text::TextWrapping {
                        max_width: (card_w - 14.0 - right_reserve).max(60.0),
                        max_rows: 1,
                        break_anywhere: true,
                        overflow_character: Some('…'),
                    };
                    let galley = p.layout_job(job);
                    let text_y = rect.center().y - galley.mesh_bounds.center().y;
                    p.galley(Pos2::new(rect.left() + 10.0, text_y), galley, text_col);

                    let mut action_clicked = false;
                    if row_hovered {
                        let btns_rect = Rect::from_min_max(
                            Pos2::new(rect.right() - 66.0, rect.top()),
                            Pos2::new(rect.right() - 4.0, rect.bottom()),
                        );
                        let mut b_ui = ui.new_child(
                            egui::UiBuilder::new()
                                .max_rect(btns_rect)
                                .layout(Layout::right_to_left(Align::Center)),
                        );
                        b_ui.spacing_mut().item_spacing.x = 2.0;

                        let rm_r = Rect::from_center_size(
                            Pos2::new(btns_rect.right() - 10.0, rect.center().y),
                            Vec2::splat(18.0),
                        );
                        let rm_resp = b_ui.interact(rm_r, row_id.with("rm"), Sense::click());
                        draw_close_icon(
                            b_ui.painter(),
                            Rect::from_center_size(rm_r.center(), Vec2::splat(10.0)),
                            if rm_resp.hovered() {
                                ERROR_CORAL
                            } else {
                                with_alpha(TEXT_MUTED, alpha)
                            },
                        );
                        if rm_resp.on_hover_text("Remove").clicked() {
                            remove_idx = Some(*idx);
                            action_clicked = true;
                        }

                        if *idx + 1 < pl_len {
                            let dn_r = Rect::from_center_size(
                                Pos2::new(btns_rect.right() - 30.0, rect.center().y),
                                Vec2::splat(18.0),
                            );
                            let dn_resp = b_ui.interact(dn_r, row_id.with("dn"), Sense::click());
                            draw_chevron_icon(
                                b_ui.painter(),
                                Rect::from_center_size(dn_r.center(), Vec2::splat(10.0)),
                                if dn_resp.hovered() {
                                    ACCENT_ICE
                                } else {
                                    with_alpha(TEXT_MUTED, alpha)
                                },
                                false,
                            );
                            if dn_resp.on_hover_text("Move down").clicked() {
                                move_op = Some((*idx, *idx + 1));
                                action_clicked = true;
                            }
                        }

                        if *idx > 0 {
                            let up_r = Rect::from_center_size(
                                Pos2::new(btns_rect.right() - 50.0, rect.center().y),
                                Vec2::splat(18.0),
                            );
                            let up_resp = b_ui.interact(up_r, row_id.with("up"), Sense::click());
                            draw_chevron_icon(
                                b_ui.painter(),
                                Rect::from_center_size(up_r.center(), Vec2::splat(10.0)),
                                if up_resp.hovered() {
                                    ACCENT_ICE
                                } else {
                                    with_alpha(TEXT_MUTED, alpha)
                                },
                                true,
                            );
                            if up_resp.on_hover_text("Move up").clicked() {
                                move_op = Some((*idx, *idx - 1));
                                action_clicked = true;
                            }
                        }
                    } else if let Some(d) = dur {
                        let d_rect = Rect::from_min_max(
                            Pos2::new(rect.right() - 48.0, rect.top()),
                            Pos2::new(rect.right() - 10.0, rect.bottom()),
                        );
                        paint_ink_centered_text(
                            p,
                            d_rect,
                            egui::Align2::RIGHT_CENTER,
                            format_time(*d as f64),
                            font_medium(11.0),
                            with_alpha(TEXT_MUTED, alpha),
                        );
                    }

                    if !action_clicked && resp.clicked() {
                        play_idx = Some(*idx);
                    }
                }
            });

        if items_snapshot.is_empty() {
            ui.add_space(6.0);
            ui.label(
                egui::RichText::new("Queue is empty.\nAdd files, folders, or .m3u/.m3u8/.pls")
                    .size(11.5)
                    .color(with_alpha(TEXT_MUTED, alpha)),
            );
        }

        if toggle_shuffle {
            self.playlist.toggle_shuffle();
            self.last_activity = Instant::now();
        }
        if cycle_repeat {
            self.playlist.cycle_repeat();
            self.sync_loop_playback();
            self.last_activity = Instant::now();
        }
        if let Some((from, to)) = move_op {
            self.playlist.move_item(from, to);
            self.last_activity = Instant::now();
        }
        if let Some(idx) = remove_idx {
            match self.playlist.remove(idx) {
                RemoveOutcome::Unchanged => self.sync_loop_playback(),
                RemoveOutcome::CurrentChanged(path) => self.open_media_file(path),
                RemoveOutcome::BecameEmpty => {
                    self.hud_popover = HudPopover::None;
                }
            }
            self.last_activity = Instant::now();
        }
        if let Some(idx) = play_idx {
            self.play_playlist_index(idx);
        }
        if add_clicked {
            self.pick_and_add_to_playlist();
        }
        if save_clicked {
            self.pick_and_save_playlist();
        }
        if clear_clicked {
            if let Some(cur) = self.player.media().map(|m| m.path.clone()) {
                self.playlist.set_single(cur);
                if let Some(info) = self.player.media() {
                    self.playlist
                        .update_current_metadata(info.header_label(), info.duration_secs);
                }
                self.sync_loop_playback();
            } else {
                self.playlist.clear();
            }
            self.last_activity = Instant::now();
        }
    }

    fn render_timeline_row(&mut self, ui: &mut egui::Ui, row_w: f32, alpha: f32) -> Option<TimelineHover> {
        let duration = self.player.duration_secs();
        let current = self.player.position_secs();
        let display_pos = self.scrub_value.unwrap_or(current);
        let chapter_fracs: Vec<f32> = if duration > 0.0 {
            self.player
                .media()
                .map(|m| {
                    m.chapters
                        .iter()
                        .filter_map(|c| {
                            if c.start_secs > 0.1 && c.start_secs < duration - 0.1 {
                                Some((c.start_secs / duration).clamp(0.0, 1.0) as f32)
                            } else {
                                None
                            }
                        })
                        .collect()
                })
                .unwrap_or_default()
        } else {
            Vec::new()
        };
        let mut hover_out: Option<TimelineHover> = None;
        let audio_mode = self.is_audio_mode();
        let row_h = if audio_mode { 28.0 } else { 20.0 };

        ui.allocate_ui_with_layout(
            Vec2::new(row_w, row_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 10.0;

                let time_w = if duration >= 3600.0 { 54.0 } else { 38.0 };
                let (cur_rect, _) = ui.allocate_exact_size(Vec2::new(time_w, row_h), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    cur_rect,
                    egui::Align2::CENTER_CENTER,
                    format_time(display_pos),
                    font_medium(12.0),
                    with_alpha(TEXT_PRIMARY, alpha),
                );

                let bar_w = (row_w - time_w * 2.0 - 20.0).max(80.0);
                let frac = if duration > 0.0 {
                    (display_pos / duration).clamp(0.0, 1.0) as f32
                } else {
                    0.0
                };

                let (new_frac, dragging, released, hover) = if audio_mode {
                    waveform_progress_bar(
                        ui,
                        Id::new("timeline_bar"),
                        bar_w,
                        row_h,
                        frac,
                        duration > 0.0,
                        alpha,
                        if duration > 0.0 { Some(duration) } else { None },
                        &chapter_fracs,
                        &self.audio_waveform,
                        false,
                    )
                } else {
                    pill_progress_bar(
                        ui,
                        Id::new("timeline_bar"),
                        bar_w,
                        row_h,
                        frac,
                        duration > 0.0,
                        alpha,
                        if duration > 0.0 { Some(duration) } else { None },
                        &chapter_fracs,
                    )
                };
                hover_out = hover;

                if duration > 0.0 {
                    if dragging {
                        self.scrub_value = Some((new_frac as f64) * duration);
                    } else if released {
                        self.scrub_value = None;
                        self.seek_and_track((new_frac as f64) * duration);
                    }
                }

                let (dur_rect, _) = ui.allocate_exact_size(Vec2::new(time_w, row_h), Sense::hover());
                paint_ink_centered_text(
                    ui.painter(),
                    dur_rect,
                    egui::Align2::CENTER_CENTER,
                    format_time(duration),
                    font_medium(12.0),
                    with_alpha(TEXT_MUTED, alpha),
                );
            },
        );
        hover_out
    }

    fn render_timeline_preview(
        &mut self,
        ctx: &egui::Context,
        hover: TimelineHover,
        bot_rect: Rect,
        alpha: f32,
        glass_intensity: f32,
    ) {
        let preview_alpha = alpha * ease_out_cubic(hover.active_t);
        if preview_alpha <= 0.02 {
            return;
        }

        let has_video = self.video_size.is_some() && !self.thumbnails.unavailable();
        let thumb_tex = if has_video {
            self.thumbnails.thumbnail_for(ctx, hover.secs)
        } else {
            None
        };

        let chapter_title: Option<String> = self.player.media().and_then(|m| {
            chapter_index_at(&m.chapters, hover.secs).map(|i| m.chapters[i].title.clone())
        });

        let thumb_size = if let Some((tex, _)) = &thumb_tex {
            let s = tex.size_vec2();
            let max_w = 192.0_f32;
            let max_h = 112.0_f32;
            let scale = (max_w / s.x.max(1.0)).min(max_h / s.y.max(1.0)).min(1.0);
            Vec2::new((s.x * scale).round(), (s.y * scale).round())
        } else if has_video {
            let (vw, vh) = self.video_size.unwrap_or((16, 9));
            let dar = self
                .player
                .media()
                .and_then(|m| m.video.as_ref())
                .and_then(|v| v.display_aspect)
                .map(|d| d as f32)
                .unwrap_or_else(|| (vw as f32 / vh.max(1) as f32).clamp(0.5, 2.6));
            let max_w = 192.0_f32;
            let max_h = 112.0_f32;
            let w = max_w.min(max_h * dar);
            let h = (w / dar).min(max_h);
            Vec2::new(w.round(), h.round())
        } else {
            Vec2::ZERO
        };

        let time_label = format_time(hover.secs);
        let pad_x = if has_video { 8.0 } else { 10.0 };
        let pad_y = if has_video { 8.0 } else { 6.0 };
        let content_w = if has_video {
            thumb_size.x.max(132.0)
        } else {
            let time_w = if hover.secs >= 3600.0 { 56.0 } else { 44.0 };
            if chapter_title.is_some() {
                180.0_f32.max(time_w)
            } else {
                time_w
            }
        };
        let card_w = content_w + pad_x * 2.0;

        let screen = ctx.screen_rect();
        let half_w = card_w * 0.5;
        let center_x = hover
            .pointer_x
            .clamp(screen.left() + 12.0 + half_w, screen.right() - 12.0 - half_w);
        let bottom_y = (bot_rect.top() - 10.0).min(hover.bar_top - 12.0);
        let backdrop = self.current_glass_backdrop();

        egui::Area::new(Id::new("kino_timeline_preview"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .pivot(egui::Align2::CENTER_BOTTOM)
            .fixed_pos(Pos2::new(center_x, bottom_y))
            .show(ctx, |ui| {
                let bg_idx = ui.painter().add(egui::Shape::Noop);
                let inner = egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(pad_x as i8, pad_y as i8))
                    .show(ui, |ui| {
                        ui.set_width(content_w);
                        ui.vertical_centered(|ui| {
                            ui.spacing_mut().item_spacing.y = 5.0;
                            if has_video {
                                let (img_rect, _) =
                                    ui.allocate_exact_size(thumb_size, Sense::hover());
                                let p = ui.painter();
                                p.rect_filled(
                                    img_rect,
                                    CornerRadius::same(7),
                                    with_alpha(
                                        Color32::from_rgba_unmultiplied(12, 14, 20, 235),
                                        preview_alpha,
                                    ),
                                );
                                if let Some((tex, exact)) = &thumb_tex {
                                    let tint = if *exact {
                                        with_alpha(Color32::WHITE, preview_alpha)
                                    } else {
                                        with_alpha(
                                            Color32::from_rgba_unmultiplied(210, 210, 218, 255),
                                            preview_alpha,
                                        )
                                    };
                                    p.image(
                                        tex.id(),
                                        img_rect,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        tint,
                                    );
                                } else {
                                    paint_ink_centered_text(
                                        p,
                                        img_rect,
                                        egui::Align2::CENTER_CENTER,
                                        "…".to_owned(),
                                        font_semibold(16.0),
                                        with_alpha(TEXT_MUTED, preview_alpha),
                                    );
                                }
                                p.rect_stroke(
                                    img_rect,
                                    CornerRadius::same(7),
                                    Stroke::new(
                                        1.0_f32,
                                        with_alpha(
                                            Color32::from_rgba_unmultiplied(255, 255, 255, 34),
                                            preview_alpha,
                                        ),
                                    ),
                                    StrokeKind::Inside,
                                );
                            }

                            if let Some(title) = &chapter_title {
                                let mut job = egui::text::LayoutJob::single_section(
                                    title.clone(),
                                    egui::TextFormat {
                                        font_id: font_medium(11.5),
                                        color: with_alpha(TEXT_PRIMARY, preview_alpha),
                                        ..Default::default()
                                    },
                                );
                                job.halign = Align::Center;
                                job.wrap = egui::text::TextWrapping {
                                    max_width: content_w - 4.0,
                                    max_rows: 1,
                                    break_anywhere: true,
                                    overflow_character: Some('…'),
                                };
                                let galley = ui.painter().layout_job(job);
                                let (tr, _) = ui.allocate_exact_size(
                                    Vec2::new(content_w, 15.0),
                                    Sense::hover(),
                                );
                                let y = tr.center().y - galley.mesh_bounds.center().y;
                                ui.painter().galley(
                                    Pos2::new(tr.center().x, y),
                                    galley,
                                    with_alpha(TEXT_PRIMARY, preview_alpha),
                                );
                            }

                            let (time_rect, _) = ui.allocate_exact_size(
                                Vec2::new(content_w, 15.0),
                                Sense::hover(),
                            );
                            paint_ink_centered_text(
                                ui.painter(),
                                time_rect,
                                egui::Align2::CENTER_CENTER,
                                time_label.clone(),
                                font_semibold(11.5),
                                with_alpha(ACCENT_ICE, preview_alpha),
                            );
                        });
                    });

                let mut shapes = build_frosted_glass_shapes(
                    inner.response.rect,
                    12.0,
                    preview_alpha,
                    glass_intensity,
                    backdrop,
                );
                shapes.push(egui::Shape::rect_filled(
                    inner.response.rect,
                    CornerRadius::same(12),
                    with_alpha(
                        Color32::from_rgba_unmultiplied(10, 12, 18, 128),
                        preview_alpha,
                    ),
                ));
                ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
            });
    }

    fn render_transport_row(
        &mut self,
        ctx: &egui::Context,
        ui: &mut egui::Ui,
        row_w: f32,
        alpha: f32,
    ) {
        // Riga a 3 colonne con altezza fissa 42px e Align::Center perfetto su tutti gli elementi
        let row_h = 42.0;
        let show_track_nav = self.playlist.len() > 1;
        let min_center = if show_track_nav { 196.0 } else { 150.0 };
        let side_w = ((row_w - min_center) * 0.5).max(118.0);
        let center_w = row_w - side_w * 2.0;

        ui.allocate_ui_with_layout(
            Vec2::new(row_w, row_h),
            Layout::left_to_right(Align::Center),
            |ui| {
                ui.spacing_mut().item_spacing.x = 0.0;

                // Colonna sinistra: Mute + Volume (larghezza fissa side_w per centrare esattamente il Play)
                ui.allocate_ui_with_layout(
                    Vec2::new(side_w, row_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(side_w);
                        ui.spacing_mut().item_spacing.x = 8.0;

                        let muted = self.player.is_muted();
                        let vol = self.player.volume();
                        let now = Instant::now();
                        if let Some(until) = self.vol_scroll_until {
                            if now >= until {
                                self.vol_scroll_until = None;
                            } else {
                                ctx.request_repaint_after(until.saturating_duration_since(now));
                            }
                        }
                        let show_vol_num = self.vol_swiping || self.vol_scroll_until.is_some();
                        let eff_vol = if muted { 0.0 } else { vol };
                        let num_t = ctx.animate_bool_with_time(
                            Id::new("vol_num_fade"),
                            show_vol_num,
                            0.06,
                        );
                        let icon_alpha = (1.0 - num_t / 0.45).clamp(0.0, 1.0);
                        let num_alpha = ((num_t - 0.55) / 0.45).clamp(0.0, 1.0);
                        let pct_text = format!("{}", (eff_vol * 100.0).round() as u32);

                        let mute_resp = icon_circle_button(
                            ui,
                            Id::new("btn_mute"),
                            30.0,
                            false,
                            alpha,
                            |p, r, c| {
                                if icon_alpha > 0.01 {
                                    draw_volume_icon(p, r, with_alpha(c, icon_alpha), eff_vol);
                                }
                                if num_alpha > 0.01 {
                                    paint_ink_centered_text(
                                        p,
                                        r,
                                        egui::Align2::CENTER_CENTER,
                                        pct_text.clone(),
                                        font_semibold(12.0),
                                        with_alpha(c, num_alpha),
                                    );
                                }
                            },
                        )
                        .on_hover_text(format!(
                            "{} • Scroll to adjust volume",
                            format_tooltip_with_shortcut("Mute", &self.settings.shortcuts.mute)
                        ));
                        if mute_resp.clicked() {
                            self.player.toggle_mute();
                        }
                        if mute_resp.hovered() {
                            self.handle_volume_icon_scroll(ctx, now);
                        } else {
                            self.vol_scroll_accum = 0.0;
                        }

                        let (new_vol, dragging, released, _) = pill_progress_bar(
                            ui,
                            Id::new("vol_bar"),
                            78.0,
                            20.0,
                            eff_vol,
                            true,
                            alpha,
                            None,
                            &[],
                        );
                        self.vol_swiping = dragging;
                        if dragging || released {
                            self.player.set_volume(new_vol);
                        }
                    },
                );

                // Colonna centrale: [Prev,] -5s, Play/Pausa (morphing animato), +5s [, Next] — perfettamente centrati!
                ui.allocate_ui_with_layout(
                    Vec2::new(center_w, row_h),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_min_width(center_w);
                        let spacing = if show_track_nav { 8.0 } else { 12.0 };
                        ui.spacing_mut().item_spacing.x = spacing;
                        let controls_w = if show_track_nav {
                            28.0 + spacing + 32.0 + spacing + 40.0 + spacing + 32.0 + spacing + 28.0
                        } else {
                            32.0 + spacing + 40.0 + spacing + 32.0
                        };
                        ui.add_space(((center_w - controls_w) * 0.5).max(0.0));

                        if show_track_nav {
                            let has_prev = self.playlist.has_prev();
                            let prev_tip = format_tooltip_with_shortcut(
                                "Previous track",
                                &self.settings.shortcuts.prev_track,
                            );
                            if icon_circle_button(
                                ui,
                                Id::new("btn_prev_track"),
                                28.0,
                                false,
                                if has_prev { alpha } else { alpha * 0.35 },
                                |p, r, c| draw_track_nav_icon(p, r, c, false),
                            )
                            .on_hover_text(prev_tip)
                            .clicked()
                                && has_prev
                            {
                                self.play_prev_track();
                            }
                        }

                        let step = self.settings.seek_step_secs;
                        let step_lbl = step as u32;
                        let back_tip = format_tooltip_with_shortcut(
                            &format!("Back {step_lbl}s"),
                            &self.settings.shortcuts.seek_back,
                        );
                        if icon_circle_button(
                            ui,
                            Id::new("btn_back"),
                            32.0,
                            false,
                            alpha,
                            |p, r, c| draw_skip_icon(p, r, c, false),
                        )
                        .on_hover_text(back_tip)
                        .clicked()
                        {
                            self.seek_relative_with_feedback(-step);
                        }

                        let morph = self.play_morph;
                        let tip = format_tooltip_with_shortcut(
                            if self.player.is_playing() {
                                "Pause"
                            } else {
                                "Play"
                            },
                            &self.settings.shortcuts.play_pause,
                        );
                        if icon_circle_button(
                            ui,
                            Id::new("btn_play"),
                            40.0,
                            true,
                            alpha,
                            |p, r, c| draw_morph_play_pause(p, r, c, morph),
                        )
                        .on_hover_text(tip)
                        .clicked()
                        {
                            self.toggle_play_pause_with_feedback();
                        }

                        let fwd_tip = format_tooltip_with_shortcut(
                            &format!("Forward {step_lbl}s"),
                            &self.settings.shortcuts.seek_forward,
                        );
                        if icon_circle_button(
                            ui,
                            Id::new("btn_fwd"),
                            32.0,
                            false,
                            alpha,
                            |p, r, c| draw_skip_icon(p, r, c, true),
                        )
                        .on_hover_text(fwd_tip)
                        .clicked()
                        {
                            self.seek_relative_with_feedback(step);
                        }

                        if show_track_nav {
                            let has_next = self.playlist.has_next();
                            let next_tip = format_tooltip_with_shortcut(
                                "Next track",
                                &self.settings.shortcuts.next_track,
                            );
                            if icon_circle_button(
                                ui,
                                Id::new("btn_next_track"),
                                28.0,
                                false,
                                if has_next { alpha } else { alpha * 0.35 },
                                |p, r, c| draw_track_nav_icon(p, r, c, true),
                            )
                            .on_hover_text(next_tip)
                            .clicked()
                                && has_next
                            {
                                self.play_next_track();
                            }
                        }
                    },
                );

                // Colonna destra: Fullscreen + Playlist + Chapters + Subtitles + Picture + Equalizer + Speed
                let has_chapters = self
                    .player
                    .media()
                    .is_some_and(|m| !m.chapters.is_empty());
                let has_video = self.video_size.is_some();
                let btn_d = if side_w < 240.0 {
                    26.0
                } else if side_w < 284.0 {
                    28.0
                } else {
                    30.0
                };
                ui.allocate_ui_with_layout(
                    Vec2::new(side_w, row_h),
                    Layout::right_to_left(Align::Center),
                    |ui| {
                        ui.set_min_width(side_w);
                        ui.spacing_mut().item_spacing.x = if side_w < 240.0 {
                            2.0
                        } else if side_w < 284.0 {
                            3.0
                        } else {
                            4.0
                        };

                        let fs_tip = if self.fullscreen {
                            if parse_shortcut(&self.settings.shortcuts.fullscreen).is_some() {
                                format!(
                                    "Exit fullscreen ({} / Esc)",
                                    format_shortcut_display(&self.settings.shortcuts.fullscreen)
                                )
                            } else {
                                "Exit fullscreen (Esc)".to_owned()
                            }
                        } else {
                            format_tooltip_with_shortcut(
                                "Fullscreen",
                                &self.settings.shortcuts.fullscreen,
                            )
                        };
                        if icon_circle_button(
                            ui,
                            Id::new("btn_fs"),
                            btn_d,
                            false,
                            alpha,
                            |p, r, c| draw_fullscreen_icon(p, r, c, self.fullscreen),
                        )
                        .on_hover_text(fs_tip)
                        .clicked()
                        {
                            self.toggle_fullscreen(ctx);
                        }

                        let pl_active =
                            self.playlist.len() > 1 || self.hud_popover == HudPopover::Playlist;
                        let pl_act_t = ctx.animate_bool_with_time(
                            Id::new("btn_pl_act"),
                            pl_active,
                            0.16,
                        );
                        let pl_tip = format_tooltip_with_shortcut(
                            "Playlist",
                            &self.settings.shortcuts.playlist,
                        );
                        if icon_circle_button(
                            ui,
                            Id::new("btn_pl_hud"),
                            btn_d,
                            false,
                            alpha,
                            |p, r, c| {
                                let col = with_alpha(
                                    lerp_color_rgb(c, ACCENT_GLOW, pl_act_t),
                                    alpha,
                                );
                                draw_playlist_icon(p, r, col);
                            },
                        )
                        .on_hover_text(pl_tip)
                        .clicked()
                        {
                            self.hud_popover = if self.hud_popover == HudPopover::Playlist {
                                HudPopover::None
                            } else {
                                HudPopover::Playlist
                            };
                            self.last_activity = Instant::now();
                        }

                        if has_chapters {
                            let ch_active = self.hud_popover == HudPopover::Chapters;
                            let ch_act_t = ctx.animate_bool_with_time(
                                Id::new("btn_ch_act"),
                                ch_active,
                                0.16,
                            );
                            let ch_tip = format_tooltip_with_pair(
                                "Chapters",
                                &self.settings.shortcuts.prev_chapter,
                                &self.settings.shortcuts.next_chapter,
                            );
                            if icon_circle_button(
                                ui,
                                Id::new("btn_ch_hud"),
                                btn_d,
                                false,
                                alpha,
                                |p, r, c| {
                                    let col = with_alpha(
                                        lerp_color_rgb(c, ACCENT_GLOW, ch_act_t),
                                        alpha,
                                    );
                                    draw_chapters_icon(p, r, col);
                                },
                            )
                            .on_hover_text(ch_tip)
                            .clicked()
                            {
                                self.hud_popover = if self.hud_popover == HudPopover::Chapters {
                                    HudPopover::None
                                } else {
                                    HudPopover::Chapters
                                };
                                self.last_activity = Instant::now();
                            }
                        }

                        let sub_active = self.subtitles.active_index().is_some()
                            || self.subtitles.delay_secs().abs() > 1e-4
                            || self.hud_popover == HudPopover::Subtitles;
                        let sub_act_t = ctx.animate_bool_with_time(
                            Id::new("btn_sub_act"),
                            sub_active,
                            0.16,
                        );
                        let sub_head = format_tooltip_with_shortcut(
                            "Subtitles",
                            &self.settings.shortcuts.subtitles,
                        );
                        let sub_sync = format_tooltip_with_pair(
                            "sync",
                            &self.settings.shortcuts.subtitle_delay_plus,
                            &self.settings.shortcuts.subtitle_delay_minus,
                        );
                        let sub_tip = format!("{sub_head} & {sub_sync} • Right-click to toggle");
                        let sub_resp = icon_circle_button(
                            ui,
                            Id::new("btn_sub_hud"),
                            btn_d,
                            false,
                            alpha,
                            |p, r, c| {
                                let col = with_alpha(
                                    lerp_color_rgb(c, ACCENT_GLOW, sub_act_t),
                                    alpha,
                                );
                                draw_subtitles_icon(p, r, col);
                            },
                        )
                        .on_hover_text(sub_tip);
                        if sub_resp.clicked() {
                            self.hud_popover = if self.hud_popover == HudPopover::Subtitles {
                                HudPopover::None
                            } else {
                                HudPopover::Subtitles
                            };
                            self.last_activity = Instant::now();
                        } else if sub_resp.secondary_clicked() {
                            self.subtitles.toggle();
                            self.bitmap_sub_cache.clear();
                            self.last_activity = Instant::now();
                        }

                        if has_video {
                            let img_active = !self.image_controls.is_default()
                                || self.hud_popover == HudPopover::Image;
                            let img_act_t = ctx.animate_bool_with_time(
                                Id::new("btn_img_act"),
                                img_active,
                                0.16,
                            );
                            let zoom_mod = if cfg!(target_os = "macos") {
                                "⌘+Scroll"
                            } else {
                                "Ctrl+Scroll"
                            };
                            let img_tip = if parse_shortcut(&self.settings.shortcuts.aspect_ratio)
                                .is_some()
                            {
                                let ar_key = format_shortcut_display(
                                    &self.settings.shortcuts.aspect_ratio,
                                );
                                format!(
                                    "Picture controls ({ar_key}: aspect ratio, {zoom_mod}: zoom) • Right-click to reset"
                                )
                            } else {
                                format!(
                                    "Picture controls ({zoom_mod}: zoom) • Right-click to reset"
                                )
                            };
                            let img_resp = icon_circle_button(
                                ui,
                                Id::new("btn_img_hud"),
                                btn_d,
                                false,
                                alpha,
                                |p, r, c| {
                                    let col = with_alpha(
                                        lerp_color_rgb(c, ACCENT_GLOW, img_act_t),
                                        alpha,
                                    );
                                    draw_picture_icon(p, r, col);
                                },
                            )
                            .on_hover_text(img_tip);
                            if img_resp.clicked() {
                                self.hud_popover = if self.hud_popover == HudPopover::Image {
                                    HudPopover::None
                                } else {
                                    HudPopover::Image
                                };
                                self.last_activity = Instant::now();
                            } else if img_resp.secondary_clicked() {
                                self.image_controls = ImageControls::default();
                                self.apply_image_controls();
                                self.last_activity = Instant::now();
                            }
                        }

                        let eq_active = !self.player.eq().is_flat()
                            || self.player.audio_delay_secs().abs() > 1e-4
                            || self.hud_popover == HudPopover::Equalizer;
                        let eq_act_t = ctx.animate_bool_with_time(
                            Id::new("btn_eq_act"),
                            eq_active,
                            0.16,
                        );
                        let eq_tip = format_tooltip_with_pair(
                            "Equalizer & audio sync",
                            &self.settings.shortcuts.audio_delay_plus,
                            &self.settings.shortcuts.audio_delay_minus,
                        );
                        if icon_circle_button(
                            ui,
                            Id::new("btn_eq_hud"),
                            btn_d,
                            false,
                            alpha,
                            |p, r, c| {
                                let col = with_alpha(
                                    lerp_color_rgb(c, ACCENT_GLOW, eq_act_t),
                                    alpha,
                                );
                                draw_eq_icon(p, r, col);
                            },
                        )
                        .on_hover_text(eq_tip)
                        .clicked()
                        {
                            self.hud_popover = if self.hud_popover == HudPopover::Equalizer {
                                HudPopover::None
                            } else {
                                HudPopover::Equalizer
                            };
                            self.last_activity = Instant::now();
                        }

                        let speed = self.speed_drag.unwrap_or_else(|| self.player.speed());
                        let speed_active =
                            (speed - 1.0).abs() > 0.01 || self.hud_popover == HudPopover::Speed;
                        let spd_resp = speed_pill_button(
                            ui,
                            Id::new("btn_speed_hud"),
                            &format_speed(speed),
                            btn_d,
                            speed_active,
                            alpha,
                        )
                        .on_hover_text("Playback speed (0.5x – 4x) • Right-click to reset");
                        if spd_resp.clicked() {
                            self.hud_popover = if self.hud_popover == HudPopover::Speed {
                                HudPopover::None
                            } else {
                                HudPopover::Speed
                            };
                            self.last_activity = Instant::now();
                        } else if spd_resp.secondary_clicked() {
                            self.speed_drag = None;
                            self.player.set_speed(1.0);
                            self.last_activity = Instant::now();
                        }
                    },
                );
            },
        );
    }
    fn render_title_bar_in(
        &mut self,
        ui: &mut egui::Ui,
        ctx: &egui::Context,
        outer_rect: Rect,
        is_maximized: bool,
    ) {
        let bar_rect = Rect::from_min_size(
            outer_rect.left_top(),
            Vec2::new(outer_rect.width(), 36.0),
        );

        // Drag & doppio click sull'area vuota della barra
        let drag_resp = ui.interact(bar_rect, Id::new("title_bar_drag"), Sense::click_and_drag());
        if drag_resp.double_clicked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
        } else if drag_resp.drag_started() {
            ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
        }

        let inner_rect = bar_rect.shrink2(Vec2::new(14.0, 0.0));
        let mut bar_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );

        // Sinistra: logo + nome app
        bar_ui.spacing_mut().item_spacing.x = 8.0;
        if let Some(logo) = &self.logo_small_texture {
            let (r, _) = bar_ui.allocate_exact_size(Vec2::splat(20.0), Sense::hover());
            bar_ui.put(
                r,
                egui::Image::new(egui::load::SizedTexture::new(logo.id(), r.size())),
            );
        }
        bar_ui.label(
            egui::RichText::new("Kino")
                .font(font_medium(13.0))
                .color(TEXT_PRIMARY),
        );

        // Destra: controlli finestra (Chiudi, Massimizza/Ripristina, Minimizza)
        bar_ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            if window_ctrl_button(
                ui,
                Id::new("win_close"),
                Color32::from_rgb(232, 72, 85),
                draw_close_icon,
            )
            .on_hover_text("Close")
            .clicked()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }

            if window_ctrl_button(
                ui,
                Id::new("win_max"),
                Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                |p, r, c| draw_maximize_icon(p, r, c, is_maximized),
            )
            .on_hover_text(if is_maximized { "Restore" } else { "Maximize" })
            .clicked()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_maximized));
            }

            if window_ctrl_button(
                ui,
                Id::new("win_min"),
                Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                draw_minimize_icon,
            )
            .on_hover_text("Minimize")
            .clicked()
            {
                ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
            }

            ui.add_space(4.0);
            let settings_tip = format_tooltip_with_shortcut(
                "Settings & Credits",
                &self.settings.shortcuts.settings,
            );
            if window_ctrl_button(
                ui,
                Id::new("win_settings"),
                Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                draw_gear_icon,
            )
            .on_hover_text(settings_tip)
            .clicked()
            {
                self.settings_open = !self.settings_open;
                if self.settings_open {
                    self.hud_popover = HudPopover::None;
                }
                self.last_activity = Instant::now();
            }

            let mini_key = format_shortcut_display(&self.settings.shortcuts.mini_player);
            let mini_tip = if mini_key == "Unbound" {
                "Mini player (Always on top)".to_owned()
            } else {
                format!("Mini player ({mini_key})")
            };
            if window_ctrl_button(
                ui,
                Id::new("win_mini_player"),
                Color32::from_rgba_unmultiplied(255, 255, 255, 32),
                |p, r, c| draw_mini_player_icon(p, r, c, false),
            )
            .on_hover_text(mini_tip)
            .clicked()
            {
                self.toggle_mini_player(ctx);
            }

            let update_badge = match self.updater.state() {
                UpdateState::Available(info) => Some(format!("Update v{}", info.version)),
                UpdateState::Downloading { .. } => Some("Updating...".to_owned()),
                _ => None,
            };
            if let Some(label) = update_badge {
                let text_w = ui.fonts(|f| {
                    f.layout_no_wrap(label.clone(), font_semibold(11.5), ACCENT_ICE)
                        .size()
                        .x
                });
                let pill_w = (text_w + 18.0).max(76.0);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(pill_w, 22.0), Sense::click());
                let hov = ui
                    .ctx()
                    .animate_bool_with_time(Id::new("win_update_pill"), resp.hovered(), 0.12);
                let p = ui.painter();
                p.rect_filled(
                    rect,
                    CornerRadius::same(11),
                    lerp_color_rgb(ACCENT_ORANGE, ACCENT_GLOW, hov),
                );
                paint_ink_centered_text(
                    p,
                    rect,
                    egui::Align2::CENTER_CENTER,
                    label,
                    font_semibold(11.5),
                    ACCENT_ICE,
                );
                if resp.on_hover_text("Update Kino").clicked() {
                    self.settings_open = true;
                    self.settings_tab = SettingsTab::Credits;
                    self.hud_popover = HudPopover::None;
                    self.last_activity = Instant::now();
                }
            }
        });
    }

    fn handle_window_resize(&self, ctx: &egui::Context) {
        if self.fullscreen || ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let rect = ctx.screen_rect();
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        let edge = if self.mini_player { 6.0 } else { 5.0 };
        let dir = resize_direction_at(rect, pos, edge);

        if let Some(d) = dir {
            ctx.set_cursor_icon(match d {
                egui::ResizeDirection::North | egui::ResizeDirection::South => {
                    egui::CursorIcon::ResizeVertical
                }
                egui::ResizeDirection::East | egui::ResizeDirection::West => {
                    egui::CursorIcon::ResizeHorizontal
                }
                egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => {
                    egui::CursorIcon::ResizeNwSe
                }
                egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => {
                    egui::CursorIcon::ResizeNeSw
                }
            });
            if ctx.input(|i| i.pointer.primary_pressed()) {
                ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
            }
        }
    }

    fn render_resume_prompt(&mut self, ctx: &egui::Context) {
        if self.settings_open || (self.mini_player && ctx.screen_rect().width() < 380.0) {
            return;
        }
        let Some((pos, elapsed)) = self
            .resume_prompt
            .as_ref()
            .map(|p| (p.position_secs, p.shown_at.elapsed().as_secs_f32()))
        else {
            return;
        };

        let fade_in = ease_out_cubic((elapsed / 0.18).clamp(0.0, 1.0));
        let remaining = (RESUME_PROMPT_DURATION_SECS - elapsed).max(0.0);
        let fade_out = (remaining / 0.35).clamp(0.0, 1.0);
        let alpha = (fade_in * fade_out).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            return;
        }

        let hud_t = smoothstep(self.hud_alpha);
        let base_y = lerp(24.0, 74.0, hud_t) - (1.0 - fade_in) * 8.0;
        let backdrop = self.current_glass_backdrop();
        let glass_intensity = self.settings.glass_intensity;
        let time_str = format_time(pos);

        let mut accept = false;
        let mut restart = false;
        let mut dismiss = false;

        let area_resp = egui::Area::new(Id::new("kino_resume_prompt"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, base_y))
            .show(ctx, |ui| {
                show_frosted_glass_pill(ui, 22, 12, 7, alpha, glass_intensity, backdrop, |ui| {
                    ui.set_height(28.0);
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;

                        let (icon_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(16.0), Sense::hover());
                        draw_morph_play_pause(
                            ui.painter(),
                            icon_rect.shrink(2.0),
                            with_alpha(ACCENT_GLOW, alpha),
                            0.0,
                        );

                        ui.label(
                            egui::RichText::new("Resume from")
                                .font(font_medium(12.5))
                                .color(with_alpha(TEXT_MUTED, alpha)),
                        );
                        ui.label(
                            egui::RichText::new(&time_str)
                                .font(font_semibold(12.5))
                                .color(with_alpha(TEXT_PRIMARY, alpha)),
                        );

                        ui.add_space(2.0);

                        if compact_chip(
                            ui,
                            Id::new("resume_accept_btn"),
                            "Resume",
                            true,
                            alpha,
                            68.0,
                        )
                        .on_hover_text("Resume playback (Enter)")
                        .clicked()
                        {
                            accept = true;
                        }

                        if compact_chip(
                            ui,
                            Id::new("resume_restart_btn"),
                            "Start over",
                            false,
                            alpha,
                            76.0,
                        )
                        .on_hover_text("Play from beginning and clear saved position")
                        .clicked()
                        {
                            restart = true;
                        }

                        if icon_circle_button(
                            ui,
                            Id::new("resume_dismiss_btn"),
                            24.0,
                            false,
                            alpha,
                            |p, r, c| draw_close_icon(p, r, c),
                        )
                        .on_hover_text("Dismiss (Esc)")
                        .clicked()
                        {
                            dismiss = true;
                        }
                    });
                });
            });

        if area_resp.response.contains_pointer() {
            self.hud_hovered = true;
            if let Some(prompt) = &mut self.resume_prompt {
                if remaining < 3.0 {
                    prompt.shown_at = Instant::now()
                        - Duration::from_secs_f32((RESUME_PROMPT_DURATION_SECS - 3.0).max(0.0));
                }
            }
        }

        if accept {
            self.accept_resume_prompt();
        } else if restart {
            self.dismiss_resume_prompt(true);
        } else if dismiss {
            self.dismiss_resume_prompt(false);
        }
    }

    fn render_osd_toast(&self, ctx: &egui::Context) {
        if self.settings_open {
            return;
        }
        let Some(toast) = &self.osd_toast else {
            return;
        };
        let elapsed = toast.started.elapsed().as_secs_f32();
        if elapsed >= toast.duration_secs {
            return;
        }

        let fade_in = ease_out_cubic((elapsed / 0.10).clamp(0.0, 1.0));
        let remaining = (toast.duration_secs - elapsed).max(0.0);
        let fade_out = (remaining / 0.30).clamp(0.0, 1.0);
        let alpha = (fade_in * fade_out).clamp(0.0, 1.0);
        if alpha <= 0.01 {
            return;
        }

        let hud_t = smoothstep(self.hud_alpha);
        let prompt_offset = if self.resume_prompt.is_some() && !self.mini_player {
            50.0
        } else {
            0.0
        };
        let base_y = if self.mini_player {
            12.0 - (1.0 - fade_in) * 6.0
        } else {
            lerp(24.0, 74.0, hud_t) + prompt_offset - (1.0 - fade_in) * 6.0
        };
        let backdrop = self.current_glass_backdrop();
        let glass_intensity = self.settings.glass_intensity;
        let is_neutral = toast.value == "0 ms"
            || (matches!(toast.icon, OsdIcon::Zoom) && toast.value == "100%");
        let value_col = if is_neutral {
            with_alpha(TEXT_PRIMARY, alpha)
        } else {
            with_alpha(ACCENT_GLOW, alpha)
        };

        egui::Area::new(Id::new("kino_osd_toast"))
            .order(egui::Order::Foreground)
            .interactable(false)
            .anchor(egui::Align2::CENTER_TOP, Vec2::new(0.0, base_y))
            .show(ctx, |ui| {
                show_frosted_glass_pill(ui, 19, 13, 6, alpha, glass_intensity, backdrop, |ui| {
                    let row_h = 24.0;
                    let icon_w = 16.0;
                    let gap = 7.0;
                    let label_font = font_medium(12.5);
                    let value_font = font_semibold(12.5);
                    let label_col = with_alpha(TEXT_MUTED, alpha);
                    let label_w = ui
                        .painter()
                        .layout_no_wrap(toast.label.clone(), label_font.clone(), label_col)
                        .size()
                        .x
                        .ceil();
                    let value_w = ui
                        .painter()
                        .layout_no_wrap(toast.value.clone(), value_font.clone(), value_col)
                        .size()
                        .x
                        .ceil();

                    ui.allocate_ui_with_layout(
                        Vec2::new(icon_w + gap + label_w + gap + value_w, row_h),
                        Layout::left_to_right(Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = gap;

                            let (icon_rect, _) =
                                ui.allocate_exact_size(Vec2::splat(icon_w), Sense::hover());
                            let icon_col = with_alpha(ACCENT_GLOW, alpha);
                            match toast.icon {
                                OsdIcon::AudioSync => {
                                    draw_material_icon(
                                        ui.painter(),
                                        icon_rect,
                                        "\u{e050}",
                                        16.0,
                                        icon_col,
                                    );
                                }
                                OsdIcon::SubtitleSync => {
                                    draw_material_icon(
                                        ui.painter(),
                                        icon_rect,
                                        "\u{e048}",
                                        16.0,
                                        icon_col,
                                    );
                                }
                                OsdIcon::ResetSync => {
                                    draw_material_icon(
                                        ui.painter(),
                                        icon_rect,
                                        "\u{e040}",
                                        15.0,
                                        icon_col,
                                    );
                                }
                                OsdIcon::Zoom => {
                                    draw_zoom_icon(ui.painter(), icon_rect, icon_col);
                                }
                                OsdIcon::Resume => {
                                    draw_morph_play_pause(
                                        ui.painter(),
                                        icon_rect.shrink(2.0),
                                        icon_col,
                                        0.0,
                                    );
                                }
                                OsdIcon::FrameBack => {
                                    draw_frame_step_icon(ui.painter(), icon_rect, icon_col, false);
                                }
                                OsdIcon::FrameForward => {
                                    draw_frame_step_icon(ui.painter(), icon_rect, icon_col, true);
                                }
                                OsdIcon::Screenshot => {
                                    draw_screenshot_icon(ui.painter(), icon_rect, icon_col);
                                }
                            }

                            let (label_rect, _) =
                                ui.allocate_exact_size(Vec2::new(label_w, row_h), Sense::hover());
                            paint_cap_centered_text(
                                ui.painter(),
                                label_rect,
                                egui::Align2::LEFT_CENTER,
                                toast.label.clone(),
                                label_font,
                                label_col,
                            );

                            let (value_rect, _) =
                                ui.allocate_exact_size(Vec2::new(value_w, row_h), Sense::hover());
                            paint_cap_centered_text(
                                ui.painter(),
                                value_rect,
                                egui::Align2::LEFT_CENTER,
                                toast.value.clone(),
                                value_font,
                                value_col,
                            );
                        },
                    );
                });
            });
    }
}

impl eframe::App for MediaPlayerApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        if cfg!(target_os = "windows") {
            BG_CINEMA.to_normalized_gamma_f32()
        } else {
            egui::Rgba::TRANSPARENT.to_array()
        }
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        let (vp_fullscreen, vp_maximized, vp_minimized, vp_inner_size) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.fullscreen.unwrap_or(false),
                vp.maximized.unwrap_or(false),
                vp.minimized.unwrap_or(false),
                vp.inner_rect.map(|r| r.size()),
            )
        });

        if let Some(mut pending) = self.pending_mini_geometry.take() {
            if self.mini_player && !self.fullscreen {
                match pending.step(vp_fullscreen, vp_maximized, vp_minimized, vp_inner_size) {
                    RestoreStep::Wait => {
                        self.pending_mini_geometry = Some(pending);
                        ctx.request_repaint();
                    }
                    RestoreStep::Apply(geom) => {
                        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(
                            MINI_MIN_WINDOW_SIZE,
                        ));
                        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(geom.inner_size));
                        if let Some(p) = geom.outer_pos {
                            ctx.send_viewport_cmd(egui::ViewportCommand::OuterPosition(p));
                        }
                        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(
                            egui::WindowLevel::AlwaysOnTop,
                        ));
                        self.pending_mini_geometry = Some(pending);
                        ctx.request_repaint();
                    }
                    RestoreStep::Done => {}
                }
            }
        }

        if let Some(mut pending) = self.pending_normal_geometry.take() {
            if !self.mini_player && !self.fullscreen {
                match pending.step(vp_fullscreen, vp_maximized, vp_minimized, vp_inner_size) {
                    RestoreStep::Wait => {
                        self.pending_normal_geometry = Some(pending);
                        ctx.request_repaint();
                    }
                    RestoreStep::Apply(geom) => {
                        self.apply_normal_window_geometry(ctx, geom);
                        self.pending_normal_geometry = Some(pending);
                        ctx.request_repaint();
                    }
                    RestoreStep::Done => {}
                }
            }
        }
        self.handle_window_resize(ctx);
        self.handle_drag_and_drop(ctx);
        self.handle_media_control_events(ctx);
        self.handle_shortcuts(ctx);

        let sub_updated = self.subtitles.poll();
        self.thumbnails.poll(ctx);
        let update_poll = self.updater.poll();
        if update_poll.should_exit {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }

        let mut screenshot_done = false;
        if let Some(rx) = &self.screenshot_rx {
            match rx.try_recv() {
                Ok(Ok(res)) => {
                    let short = short_filename_for_osd(&res.path, 28);
                    self.show_osd_toast(
                        OsdIcon::Screenshot,
                        "Screenshot",
                        short,
                        OSD_SCREENSHOT_DURATION_SECS,
                    );
                    self.screenshot_rx = None;
                    screenshot_done = true;
                }
                Ok(Err(err)) => {
                    self.show_osd_toast(
                        OsdIcon::Screenshot,
                        "Screenshot failed",
                        err,
                        OSD_SCREENSHOT_DURATION_SECS,
                    );
                    self.screenshot_rx = None;
                    screenshot_done = true;
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.screenshot_rx = None;
                }
            }
        }

        if let Some(frame) = self.player.update() {
            let need_blur = self.settings.frosted_blur
                && (self.hud_alpha > 0.01
                    || self.settings_open
                    || self.video_blur_texture.is_none());
            if need_blur {
                if let Some(nv12) = frame.nv12_slice() {
                    let blur_img = make_frosted_backdrop_image(
                        nv12,
                        frame.width,
                        frame.height,
                        &frame.color,
                        self.settings.hdr_tone_mapping,
                    );
                    match &mut self.video_blur_texture {
                        Some(tex) => tex.set(blur_img, egui::TextureOptions::LINEAR),
                        None => {
                            self.video_blur_texture = Some(ctx.load_texture(
                                "video_frame_blur",
                                blur_img,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
            }

            self.video_size = Some((frame.width, frame.height));
            self.video_renderer.lock().unwrap().upload_frame(frame);
        }

        if let Some(step) = self.player.take_frame_step_result() {
            let (icon, label) = match (step.direction, step.hit_boundary) {
                (FrameStepDirection::Backward, true) => (OsdIcon::FrameBack, "Start of video"),
                (FrameStepDirection::Backward, false) => (OsdIcon::FrameBack, "Frame -1"),
                (FrameStepDirection::Forward, true) => (OsdIcon::FrameForward, "End of video"),
                (FrameStepDirection::Forward, false) => (OsdIcon::FrameForward, "Frame +1"),
            };
            self.show_osd_toast(
                icon,
                label,
                format_time_ms(step.pts_secs),
                OSD_FRAME_STEP_DURATION_SECS,
            );
        }

        if matches!(self.player.state(), PlayerState::Ended) {
            if !self.track_end_handled {
                self.track_end_handled = true;
                self.resume_prompt = None;
                self.clear_current_resume_position();
                if let Some(next_path) = self.playlist.next_auto() {
                    self.open_media_file(next_path);
                }
            }
        } else {
            self.track_end_handled = false;
            if self.player.is_playing() {
                self.save_resume_position(false);
            }
        }

        let hide_cursor = self.update_animations(ctx);
        self.render_viewport(ctx);
        self.render_floating_hud(ctx);
        self.render_resume_prompt(ctx);
        self.render_osd_toast(ctx);

        let settings_anim = ctx.animate_bool_with_time(
            Id::new("kino_settings_modal_anim"),
            self.settings_open,
            0.18,
        );
        if self.settings_open || settings_anim > 0.01 {
            let backdrop = self.current_glass_backdrop();
            let anim_t = ease_out_cubic(settings_anim);
            let outcome = render_settings_modal(
                ctx,
                &mut self.settings,
                &mut self.settings_tab,
                self.logo_texture.as_ref(),
                self.updater.state(),
                backdrop,
                anim_t,
                self.settings_open,
            );
            if outcome.changed {
                let target_repeat = if self.settings.loop_playback {
                    RepeatMode::All
                } else {
                    RepeatMode::Off
                };
                self.playlist.set_repeat(target_repeat);
                self.sync_loop_playback();
                self.player
                    .set_hardware_acceleration(self.settings.hardware_acceleration);
                self.video_renderer
                    .lock()
                    .unwrap()
                    .set_tone_mapping(self.settings.hdr_tone_mapping);
                if outcome.default_volume_changed {
                    self.player.set_volume(self.settings.default_volume);
                }
                self.settings.save();
                ctx.request_repaint();
            }
            match outcome.update_action {
                UpdateAction::None => {}
                UpdateAction::Check => self.updater.check_for_updates(false),
                UpdateAction::Install => self.updater.start_download(),
            }
            if outcome.close_requested {
                self.settings_open = false;
            }
        }

        if hide_cursor && !self.settings_open && ctx.input(|i| i.pointer.hover_pos().is_some()) {
            ctx.set_cursor_icon(egui::CursorIcon::None);
        }

        self.media_controls.sync_playback(
            self.player.state(),
            self.player.position_secs(),
            self.player.volume(),
            self.player.is_muted(),
        );

        let is_minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        let audio_waveform_anim =
            !is_minimized && self.is_audio_mode() && self.hud_alpha > 0.01;

        let needs_repaint = self.player.is_playing()
            || self.is_animating()
            || audio_waveform_anim
            || self.player.needs_preview_frame()
            || self.screenshot_rx.is_some()
            || screenshot_done
            || self.subtitles.is_loading()
            || self.thumbnails.is_pending()
            || sub_updated
            || self.updater.is_busy()
            || update_poll.changed;

        if needs_repaint {
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn on_exit(&mut self, gl: Option<&eframe::glow::Context>) {
        self.save_resume_position(true);
        self.thumbnails.reset();
        self.player.close();
        self.media_controls.update_media(None);
        if let Some(gl) = gl {
            self.video_renderer.lock().unwrap().destroy(gl);
        }
    }
}

// --- Componenti UI custom, animazioni e icone vettoriali ---

fn badge_pill(ui: &mut egui::Ui, text: &str, alpha: f32) {
    let font = font_medium(11.0);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), with_alpha(TEXT_MUTED, alpha));
    let w = (galley.size().x + 16.0).ceil();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(11),
        with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 18), alpha),
    );
    paint_ink_centered_text(
        p,
        rect,
        egui::Align2::CENTER_CENTER,
        text.to_owned(),
        font,
        with_alpha(TEXT_MUTED, alpha),
    );
}

fn hdr_badge_pill(
    ui: &mut egui::Ui,
    text: &str,
    color: &VideoColorInfo,
    tone_mapping: ToneMappingMode,
    alpha: f32,
) {
    let font = font_semibold(10.5);
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font.clone(), with_alpha(ACCENT_GLOW, alpha));
    let w = (galley.size().x + 16.0).ceil();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::hover());
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(11),
        with_alpha(
            Color32::from_rgba_unmultiplied(
                ACCENT_ORANGE.r(),
                ACCENT_ORANGE.g(),
                ACCENT_ORANGE.b(),
                48,
            ),
            alpha,
        ),
    );
    p.rect_stroke(
        rect,
        CornerRadius::same(11),
        Stroke::new(
            1.0_f32,
            with_alpha(
                Color32::from_rgba_unmultiplied(
                    ACCENT_GLOW.r(),
                    ACCENT_GLOW.g(),
                    ACCENT_GLOW.b(),
                    95,
                ),
                alpha,
            ),
        ),
        StrokeKind::Inside,
    );
    paint_ink_centered_text(
        p,
        rect,
        egui::Align2::CENTER_CENTER,
        text.to_owned(),
        font,
        with_alpha(ACCENT_GLOW, alpha),
    );
    resp.on_hover_text(format!(
        "{}\nTone mapping: {}",
        color.hdr_detail_label(),
        tone_mapping.description()
    ));
}

fn pill_primary_button(ui: &mut egui::Ui, label: &str) -> egui::Response {
    let id = Id::new("welcome_open_btn");
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(168.0, 40.0), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
    let press_t = ui
        .ctx()
        .animate_bool_with_time(id.with("p"), resp.is_pointer_button_down_on(), 0.08);

    let scale = 1.0 + hover_t * 0.03 - press_t * 0.04;
    let draw_rect = Rect::from_center_size(rect.center(), rect.size() * scale);

    let p = ui.painter();
    if hover_t > 0.01 {
        p.rect_filled(
            draw_rect.expand(4.0),
            CornerRadius::same(24),
            with_alpha(Color32::from_rgba_unmultiplied(242, 98, 42, 70), hover_t),
        );
    }
    let fill = if resp.hovered() {
        Color32::WHITE
    } else {
        ACCENT_ICE
    };
    p.rect_filled(draw_rect, CornerRadius::same(20), fill);
    paint_ink_centered_text(
        p,
        draw_rect,
        egui::Align2::CENTER_CENTER,
        label.to_owned(),
        font_medium(14.0),
        BG_CINEMA,
    );
    resp
}

fn icon_circle_button(
    ui: &mut egui::Ui,
    id: Id,
    diameter: f32,
    primary: bool,
    alpha: f32,
    draw_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(diameter), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.13);
    let press_t = ui
        .ctx()
        .animate_bool_with_time(id.with("p"), resp.is_pointer_button_down_on(), 0.07);

    let scale = 1.0 + hover_t * 0.07 - press_t * 0.10;
    let center = rect.center();
    let radius = (diameter * 0.5) * scale;
    let p = ui.painter();

    if primary {
        if hover_t > 0.01 {
            p.circle_filled(
                center,
                radius + 4.0 * hover_t,
                with_alpha(
                    Color32::from_rgba_unmultiplied(242, 98, 42, 75),
                    hover_t * alpha,
                ),
            );
        }
        let c = Color32::from_rgb(
            lerp(ACCENT_ICE.r() as f32, 255.0, hover_t) as u8,
            lerp(ACCENT_ICE.g() as f32, 255.0, hover_t) as u8,
            lerp(ACCENT_ICE.b() as f32, 255.0, hover_t) as u8,
        );
        p.circle_filled(center, radius, with_alpha(c, alpha));
    } else if hover_t > 0.01 || press_t > 0.01 {
        let bg_a = (hover_t * 26.0 + press_t * 24.0) as u8;
        p.circle_filled(
            center,
            radius,
            with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, bg_a), alpha),
        );
    }

    let icon_color = if primary {
        with_alpha(BG_CINEMA, alpha)
    } else {
        let bright = Color32::from_rgb(
            lerp(TEXT_PRIMARY.r() as f32, 255.0, hover_t) as u8,
            lerp(TEXT_PRIMARY.g() as f32, 255.0, hover_t) as u8,
            lerp(TEXT_PRIMARY.b() as f32, 255.0, hover_t) as u8,
        );
        with_alpha(bright, alpha)
    };

    let icon_rect = Rect::from_center_size(center, Vec2::splat(diameter * 0.44 * scale));
    draw_icon(p, icon_rect, icon_color);
    resp
}

/// Barra di avanzamento/slider a pillola con espansione animata, tacche capitoli e stato hover.
#[allow(clippy::too_many_arguments)]
fn pill_progress_bar(
    ui: &mut egui::Ui,
    id: Id,
    width: f32,
    height: f32,
    value: f32,
    enabled: bool,
    alpha: f32,
    duration_for_hover: Option<f64>,
    chapter_markers: &[f32],
) -> (f32, bool, bool, Option<TimelineHover>) {
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let pad = if rect.width() > 24.0 { 6.0 } else { 0.0 };
    let track_left = rect.left() + pad;
    let track_right = rect.right() - pad;
    let track_w = (track_right - track_left).max(1.0);

    let mut out = value.clamp(0.0, 1.0);
    let dragging = enabled && resp.dragged();
    let released = enabled && (resp.drag_stopped() || resp.clicked());

    if enabled && (dragging || released) {
        if let Some(pos) = resp.interact_pointer_pos() {
            out = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
        }
    }

    let active_t = ui.ctx().animate_bool_with_time(
        id.with("act"),
        enabled && (resp.hovered() || dragging),
        0.14,
    );

    let track_h = lerp(4.0, 7.0, active_t);
    let cy = rect.center().y;
    let track_rect = Rect::from_min_max(
        Pos2::new(track_left, cy - track_h * 0.5),
        Pos2::new(track_right, cy + track_h * 0.5),
    );
    let track_r = CornerRadius::same((track_h * 0.5).ceil() as u8);

    let p = ui.painter();
    p.rect_filled(
        track_rect,
        track_r,
        with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 36), alpha),
    );

    let fill_w = (track_rect.width() * out).max(0.0);
    if fill_w > 0.5 {
        let fill_rect = Rect::from_min_size(track_rect.min, Vec2::new(fill_w, track_h));
        let bar_col = Color32::from_rgb(
            lerp(ACCENT_ORANGE.r() as f32, ACCENT_GLOW.r() as f32, active_t) as u8,
            lerp(ACCENT_ORANGE.g() as f32, ACCENT_GLOW.g() as f32, active_t) as u8,
            lerp(ACCENT_ORANGE.b() as f32, ACCENT_GLOW.b() as f32, active_t) as u8,
        );
        p.rect_filled(fill_rect, track_r, with_alpha(bar_col, alpha));
    }

    // Tacche dei capitoli sulla traccia
    if !chapter_markers.is_empty() {
        let tick_w = lerp(1.5, 2.0, active_t);
        let tick_col = with_alpha(Color32::from_rgba_unmultiplied(8, 10, 15, 210), alpha);
        for &m in chapter_markers {
            let x = track_left + track_w * m.clamp(0.0, 1.0);
            let tick_rect = Rect::from_center_size(Pos2::new(x, cy), Vec2::new(tick_w, track_h + 1.0));
            p.rect_filled(tick_rect, CornerRadius::ZERO, tick_col);
        }
    }

    if active_t > 0.02 {
        let knob_pos = Pos2::new(track_rect.left() + fill_w, track_rect.center().y);
        p.circle_filled(
            knob_pos,
            9.0 * active_t,
            with_alpha(
                Color32::from_rgba_unmultiplied(242, 98, 42, 85),
                active_t * alpha,
            ),
        );
        p.circle_filled(knob_pos, 6.0 * active_t, with_alpha(ACCENT_ICE, alpha));
    }

    let hover_pos = resp.hover_pos().or_else(|| {
        if dragging {
            resp.interact_pointer_pos()
        } else {
            None
        }
    });
    let hover_info = match (duration_for_hover, hover_pos) {
        (Some(dur), Some(pos)) if active_t > 0.05 => {
            let hf = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
            Some(TimelineHover {
                secs: (hf as f64) * dur,
                pointer_x: pos.x.clamp(track_left, track_right),
                bar_top: rect.top(),
                active_t,
            })
        }
        _ => None,
    };

    (out, dragging, released, hover_info)
}

/// Barra di avanzamento waveform per la modalità audio:
/// reagisce in tempo reale alle bande audio e mantiene un'animazione d'onda costante
/// quando l'audio è assente o sotto soglia. Parte percorsa arancione Kino, resto grigio.
#[allow(clippy::too_many_arguments)]
fn waveform_progress_bar(
    ui: &mut egui::Ui,
    id: Id,
    width: f32,
    height: f32,
    value: f32,
    enabled: bool,
    alpha: f32,
    duration_for_hover: Option<f64>,
    chapter_markers: &[f32],
    waveform: &AudioWaveformState,
    compact: bool,
) -> (f32, bool, bool, Option<TimelineHover>) {
    let sense = if enabled {
        Sense::click_and_drag()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), sense);
    let pad = if rect.width() > 24.0 { 6.0 } else { 0.0 };
    let track_left = rect.left() + pad;
    let track_right = rect.right() - pad;
    let track_w = (track_right - track_left).max(1.0);

    let mut out = value.clamp(0.0, 1.0);
    let dragging = enabled && resp.dragged();
    let released = enabled && (resp.drag_stopped() || resp.clicked());

    if enabled && (dragging || released) {
        if let Some(pos) = resp.interact_pointer_pos() {
            out = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
        }
    }

    let active_t = ui.ctx().animate_bool_with_time(
        id.with("wf_act"),
        enabled && (resp.hovered() || dragging),
        0.14,
    );

    let cy = rect.center().y;
    let playhead_x = track_left + track_w * out;
    let hover_pos = resp.hover_pos().or_else(|| {
        if dragging {
            resp.interact_pointer_pos()
        } else {
            None
        }
    });
    let hover_x = hover_pos.map(|pos| pos.x.clamp(track_left, track_right));

    let (bar_w, gap, min_h, max_h_idle, max_h_active) = if compact {
        (4.2_f32, 3.2_f32, 4.5_f32, (height - 4.0).max(12.0), (height - 1.5).max(14.0))
    } else {
        (6.0_f32, 4.6_f32, 6.2_f32, (height - 5.0).max(18.0), (height - 2.0).max(22.0))
    };
    let pitch = bar_w + gap;
    let max_h = lerp(max_h_idle, max_h_active, active_t);
    let count = (((track_w + gap) / pitch).floor() as usize).max(4);
    let total_bars_w = (count.saturating_sub(1) as f32) * pitch + bar_w;
    let start_x = track_left + ((track_w - total_bars_w) * 0.5).max(0.0);
    let bar_radius = CornerRadius::same((bar_w * 0.5).ceil() as u8);

    let grey_base = Color32::from_rgba_unmultiplied(150, 156, 174, 88);
    let grey_hover_ahead = Color32::from_rgba_unmultiplied(196, 202, 218, 134);
    let p = ui.painter();

    for i in 0..count {
        let h_norm = waveform.bar_height_norm(i, count, out);
        let h = lerp(min_h, max_h, h_norm).clamp(min_h, max_h);
        let bar_left = start_x + i as f32 * pitch;
        let bar_right = bar_left + bar_w;
        let bar_center = bar_left + bar_w * 0.5;
        let bar_rect = Rect::from_center_size(Pos2::new(bar_center, cy), Vec2::new(bar_w, h));

        let peak_t = ((h_norm - 0.25) / 0.75).clamp(0.0, 1.0) * 0.65;
        let glow_t = (peak_t + active_t * 0.30).clamp(0.0, 1.0);
        let orange_col = lerp_color_rgb(ACCENT_ORANGE, ACCENT_GLOW, glow_t);

        let ahead_col = if enabled && active_t > 0.02 {
            if let Some(hx) = hover_x {
                if hx > playhead_x && bar_center > playhead_x && bar_center <= hx {
                    lerp_color_rgba(grey_base, grey_hover_ahead, active_t)
                } else {
                    grey_base
                }
            } else {
                grey_base
            }
        } else {
            grey_base
        };

        let col = if out <= 0.0 || bar_left >= playhead_x {
            ahead_col
        } else if out >= 1.0 || bar_right <= playhead_x {
            orange_col
        } else {
            // Transizione morbida sulla pillola a cavallo del playhead
            let played_frac = ((playhead_x - bar_left) / bar_w).clamp(0.0, 1.0);
            lerp_color_rgba(ahead_col, orange_col, played_frac)
        };

        p.rect_filled(bar_rect, bar_radius, with_alpha(col, alpha));
    }

    // Indicatori dei capitoli discreti lungo la base della waveform
    if !chapter_markers.is_empty() {
        let dot_y = (rect.bottom() - 1.5).max(cy + max_h * 0.5 - 1.0);
        let dot_r = lerp(1.2, 1.6, active_t);
        for &m in chapter_markers {
            let x = track_left + track_w * m.clamp(0.0, 1.0);
            let dot_col = if x <= playhead_x {
                with_alpha(ACCENT_ICE, alpha * 0.85)
            } else {
                with_alpha(Color32::from_rgba_unmultiplied(230, 232, 240, 145), alpha)
            };
            p.circle_filled(Pos2::new(x, dot_y), dot_r, dot_col);
        }
    }

    // Cursore luminoso Kino durante hover/scrubbing
    if active_t > 0.02 {
        let knob_pos = Pos2::new(playhead_x, cy);
        let halo_r = if compact { 7.0 } else { 9.0 };
        let core_r = if compact { 4.5 } else { 5.5 };
        p.circle_filled(
            knob_pos,
            halo_r * active_t,
            with_alpha(
                Color32::from_rgba_unmultiplied(242, 98, 42, 92),
                active_t * alpha,
            ),
        );
        p.circle_filled(knob_pos, core_r * active_t, with_alpha(ACCENT_ICE, alpha));
    }

    let hover_info = match (duration_for_hover, hover_pos) {
        (Some(dur), Some(pos)) if active_t > 0.05 => {
            let hf = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
            Some(TimelineHover {
                secs: (hf as f64) * dur,
                pointer_x: pos.x.clamp(track_left, track_right),
                bar_top: rect.top(),
                active_t,
            })
        }
        _ => None,
    };

    (out, dragging, released, hover_info)
}

/// Allinea e incrementa/decrementa il volume a passi esatti del 5% (0, 5, 10, ..., 100).
fn step_volume_by_five_percent(vol: f32, muted: bool, steps: i32) -> f32 {
    if steps == 0 {
        return if muted { 0.0 } else { vol.clamp(0.0, 1.0) };
    }
    let mut pct = if muted {
        0
    } else {
        (vol.clamp(0.0, 1.0) * 100.0).round() as i32
    };
    if steps > 0 {
        for _ in 0..steps {
            pct = ((pct / 5) + 1) * 5;
        }
    } else {
        for _ in 0..(-steps) {
            pct = if pct <= 0 {
                0
            } else {
                ((pct - 1) / 5) * 5
            };
        }
    }
    (pct.clamp(0, 100) as f32) / 100.0
}

/// Morphing fluido tra triangolo Play (`t = 0.0`) e due barre Pausa (`t = 1.0`).
fn draw_morph_play_pause(p: &egui::Painter, r: Rect, c: Color32, t: f32) {
    let t = ease_out_cubic(t);

    if t <= 0.001 {
        let x0 = r.left() + r.width() * 0.10;
        let x1 = r.right() + r.width() * 0.06;
        let tri = vec![
            Pos2::new(x0, r.top()),
            Pos2::new(x1, r.center().y),
            Pos2::new(x0, r.bottom()),
        ];
        p.add(egui::Shape::convex_polygon(tri, c, Stroke::NONE));
        return;
    }

    // Metà sinistra: da metà sinistra del triangolo Play -> barra sinistra Pausa
    let lx0 = lerp(r.left() + r.width() * 0.10, r.left() + r.width() * 0.12, t);
    let lx1 = lerp(r.center().x + r.width() * 0.05, r.left() + r.width() * 0.40, t);
    let l_top_right = lerp(r.top() + r.height() * 0.24, r.top(), t);
    let l_bot_right = lerp(r.bottom() - r.height() * 0.24, r.bottom(), t);

    let left_poly = vec![
        Pos2::new(lx0, r.top()),
        Pos2::new(lx1, l_top_right),
        Pos2::new(lx1, l_bot_right),
        Pos2::new(lx0, r.bottom()),
    ];
    p.add(egui::Shape::convex_polygon(left_poly, c, Stroke::NONE));

    // Metà destra: da punta destra del triangolo Play -> barra destra Pausa
    let rx0 = lerp(r.center().x + r.width() * 0.04, r.right() - r.width() * 0.40, t);
    let rx1 = lerp(r.right() + r.width() * 0.06, r.right() - r.width() * 0.12, t);
    let r_top_left = lerp(r.top() + r.height() * 0.24, r.top(), t);
    let r_bot_left = lerp(r.bottom() - r.height() * 0.24, r.bottom(), t);
    let r_top_right = lerp(r.center().y, r.top(), t);
    let r_bot_right = lerp(r.center().y, r.bottom(), t);

    let right_poly = vec![
        Pos2::new(rx0, r_top_left),
        Pos2::new(rx1, r_top_right),
        Pos2::new(rx1, r_bot_right),
        Pos2::new(rx0, r_bot_left),
    ];
    p.add(egui::Shape::convex_polygon(right_poly, c, Stroke::NONE));
}

fn draw_center_feedback(p: &egui::Painter, center: Pos2, fb: &CenterFeedback, scale: f32) {
    let progress = (fb.started.elapsed().as_secs_f32() / FEEDBACK_DURATION_SECS).clamp(0.0, 1.0);
    let eased = ease_out_cubic(progress);
    let alpha = (1.0 - progress).powf(1.4);
    let radius = lerp(30.0, 48.0, eased) * scale;

    p.circle_filled(
        center,
        radius,
        with_alpha(Color32::from_rgba_unmultiplied(16, 18, 28, 200), alpha),
    );
    p.circle_stroke(
        center,
        radius,
        Stroke::new(
            1.5_f32,
            with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 65), alpha),
        ),
    );

    let icon_rect = Rect::from_center_size(center, Vec2::splat(radius * 0.72));
    let col = with_alpha(ACCENT_ICE, alpha);
    match fb.kind {
        FeedbackKind::Play => draw_morph_play_pause(p, icon_rect, col, 0.0),
        FeedbackKind::Pause => draw_morph_play_pause(p, icon_rect, col, 1.0),
        FeedbackKind::SkipBack => draw_skip_icon(p, icon_rect, col, false),
        FeedbackKind::SkipForward => draw_skip_icon(p, icon_rect, col, true),
        FeedbackKind::Volume(v) => draw_volume_icon(p, icon_rect, col, v),
    }
}

fn draw_home_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e88a}", 17.5, c);
}

fn draw_skip_icon(p: &egui::Painter, r: Rect, c: Color32, forward: bool) {
    let glyph = if forward { "\u{e01f}" } else { "\u{e020}" };
    draw_material_icon(p, r, glyph, 19.0, c);
}

fn draw_volume_icon(p: &egui::Painter, r: Rect, c: Color32, vol: f32) {
    let glyph = if vol <= 0.001 {
        "\u{e04f}"
    } else if vol < 0.35 {
        "\u{e04e}"
    } else if vol < 0.70 {
        "\u{e04d}"
    } else {
        "\u{e050}"
    };
    draw_material_icon(p, r, glyph, 18.0, c);
}

fn draw_folder_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e2c8}", 17.5, c);
}

fn draw_fullscreen_icon(p: &egui::Painter, r: Rect, c: Color32, is_fs: bool) {
    let glyph = if is_fs { "\u{e5d1}" } else { "\u{e5d0}" };
    draw_material_icon(p, r, glyph, 19.0, c);
}

fn draw_mini_player_icon(p: &egui::Painter, r: Rect, c: Color32, is_mini: bool) {
    // Google Material Symbols Rounded: picture_in_picture_alt (enter) / pip_exit (exit)
    let glyph = if is_mini { "\u{f70d}" } else { "\u{e911}" };
    draw_material_icon(p, r, glyph, 17.5, c);
}

fn draw_kino_emblem(ui: &mut egui::Ui, size: f32, pulse: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let c = rect.center();
    p.circle_filled(
        c,
        size * 0.5 + pulse * 4.0,
        Color32::from_rgba_unmultiplied(242, 98, 42, (20.0 + pulse * 18.0) as u8),
    );
    p.circle_filled(
        c,
        size * 0.46,
        Color32::from_rgba_unmultiplied(242, 98, 42, 42),
    );
    p.circle_stroke(
        c,
        size * 0.46,
        Stroke::new(
            1.5_f32,
            Color32::from_rgba_unmultiplied(255, 134, 78, 160),
        ),
    );
    let icon_rect = Rect::from_center_size(c, Vec2::splat(size * 0.34));
    draw_morph_play_pause(p, icon_rect, ACCENT_ICE, 0.0);
}

fn format_audio_summary(info: &crate::probe::MediaInfo, a: &crate::probe::AudioInfo) -> String {
    let fmt = info.format_name.to_uppercase();
    let codec = a.codec_name.to_uppercase();
    let mut parts = Vec::with_capacity(4);
    if !fmt.is_empty() {
        parts.push(fmt.clone());
    }
    if !codec.is_empty() && codec != fmt {
        parts.push(codec);
    }
    if a.sample_rate > 0 {
        if a.sample_rate % 1000 == 0 {
            parts.push(format!("{} kHz", a.sample_rate / 1000));
        } else {
            parts.push(format!("{:.1} kHz", a.sample_rate as f32 / 1000.0));
        }
    }
    match a.channels {
        0 => {}
        1 => parts.push("Mono".to_string()),
        2 => parts.push("Stereo".to_string()),
        n => parts.push(format!("{n} ch")),
    }
    parts.join("  •  ")
}

fn window_ctrl_button(
    ui: &mut egui::Ui,
    id: Id,
    hover_bg: Color32,
    draw_icon: impl FnOnce(&egui::Painter, Rect, Color32),
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(28.0, 24.0), Sense::click());
    let hover_t = ui.ctx().animate_bool_with_time(id.with("h"), resp.hovered(), 0.12);
    let p = ui.painter();
    if hover_t > 0.01 {
        p.rect_filled(rect, CornerRadius::same(8), with_alpha(hover_bg, hover_t));
    }
    let col = Color32::from_rgb(
        lerp(TEXT_MUTED.r() as f32, 255.0, hover_t) as u8,
        lerp(TEXT_MUTED.g() as f32, 255.0, hover_t) as u8,
        lerp(TEXT_MUTED.b() as f32, 255.0, hover_t) as u8,
    );
    let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(10.0));
    draw_icon(p, icon_rect, col);
    resp
}

fn draw_minimize_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e15b}", 16.0, c);
}

fn draw_maximize_icon(p: &egui::Painter, r: Rect, c: Color32, is_maximized: bool) {
    let glyph = if is_maximized { "\u{e3e0}" } else { "\u{e3c6}" };
    draw_material_icon(p, r, glyph, 14.0, c);
}

pub(crate) fn draw_close_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e5cd}", 16.0, c);
}

fn draw_material_icon(p: &egui::Painter, r: Rect, glyph: &str, size: f32, color: Color32) {
    paint_ink_centered_text(
        p,
        r,
        egui::Align2::CENTER_CENTER,
        glyph.to_owned(),
        egui::FontId::new(size, egui::FontFamily::Name("icons".into())),
        color,
    );
}

pub(crate) fn paint_ink_centered_text(
    p: &egui::Painter,
    rect: Rect,
    align: egui::Align2,
    text: String,
    font: egui::FontId,
    color: Color32,
) {
    let galley = p.layout_no_wrap(text, font, color);
    let x = match align.x() {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - galley.mesh_bounds.center().x,
        Align::Max => rect.right() - galley.size().x,
    };
    let y = rect.center().y - galley.mesh_bounds.center().y;
    p.galley(Pos2::new(x, y), galley, color);
}

pub(crate) fn paint_cap_centered_text(
    p: &egui::Painter,
    rect: Rect,
    align: egui::Align2,
    text: String,
    font: egui::FontId,
    color: Color32,
) {
    let ref_galley = p.layout_no_wrap("H".to_owned(), font.clone(), Color32::TRANSPARENT);
    let galley = p.layout_no_wrap(text, font, color);
    let x = match align.x() {
        Align::Min => rect.left(),
        Align::Center => rect.center().x - galley.mesh_bounds.center().x,
        Align::Max => rect.right() - galley.size().x,
    };
    let y = rect.center().y - ref_galley.mesh_bounds.center().y;
    p.galley(Pos2::new(x, y), galley, color);
}

fn draw_gear_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Dimensione unica per la title bar
    draw_material_icon(p, r, "\u{e8b8}", 18.0, c);
}

fn draw_eq_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e01d}", 18.0, c);
}

fn draw_picture_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Google Material Symbols Rounded: tune
    draw_material_icon(p, r, "\u{e429}", 18.0, c);
}

fn draw_chapters_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Google Material Symbols Rounded: toc
    draw_material_icon(p, r, "\u{e8de}", 18.0, c);
}

fn draw_aspect_ratio_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Google Material Symbols Rounded: aspect_ratio
    draw_material_icon(p, r, "\u{e85b}", 16.0, c);
}

fn draw_zoom_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Google Material Symbols Rounded: zoom_in
    draw_material_icon(p, r, "\u{e8ff}", 16.0, c);
}

fn draw_screenshot_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Google Material Symbols Rounded: photo_camera
    draw_material_icon(p, r, "\u{e412}", 16.0, c);
}

fn draw_frame_step_icon(p: &egui::Painter, r: Rect, c: Color32, forward: bool) {
    // Google Material Symbols Rounded: last_page / first_page
    let glyph = if forward { "\u{e5dd}" } else { "\u{e5dc}" };
    draw_material_icon(p, r, glyph, 20.0, c);
}

fn draw_subtitles_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e048}", 18.0, c);
}

fn draw_playlist_icon(p: &egui::Painter, r: Rect, c: Color32) {
    // Offset verticale ottico per bilanciare il peso delle tre barre in alto
    draw_material_icon(p, r.translate(Vec2::new(0.0, 1.0)), "\u{e05f}", 20.0, c);
}

fn draw_track_nav_icon(p: &egui::Painter, r: Rect, c: Color32, next: bool) {
    let glyph = if next { "\u{e044}" } else { "\u{e045}" };
    draw_material_icon(p, r, glyph, 19.0, c);
}

fn draw_shuffle_icon(p: &egui::Painter, r: Rect, c: Color32) {
    draw_material_icon(p, r, "\u{e043}", 16.0, c);
}

fn draw_repeat_icon(p: &egui::Painter, r: Rect, c: Color32, repeat_one: bool) {
    let glyph = if repeat_one { "\u{e041}" } else { "\u{e040}" };
    draw_material_icon(p, r, glyph, 16.0, c);
}

fn draw_chevron_icon(p: &egui::Painter, r: Rect, c: Color32, up: bool) {
    let glyph = if up { "\u{e316}" } else { "\u{e313}" };
    draw_material_icon(p, r, glyph, 16.0, c);
}

fn subtitle_track_row(
    ui: &mut egui::Ui,
    id: Id,
    label: &str,
    active: bool,
    loading: bool,
    width: f32,
    alpha: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
    let active_t = ui
        .ctx()
        .animate_bool_with_time(id.with("a"), active, 0.16);
    let p = ui.painter();

    let idle_fill = Color32::from_rgba_unmultiplied(255, 255, 255, (10.0 + hover_t * 18.0) as u8);
    let act_fill = Color32::from_rgba_unmultiplied(
        ACCENT_ORANGE.r(),
        ACCENT_ORANGE.g(),
        ACCENT_ORANGE.b(),
        (52.0 + hover_t * 22.0) as u8,
    );
    let fill = lerp_color_rgba(idle_fill, act_fill, active_t);
    p.rect_filled(rect, CornerRadius::same(10), with_alpha(fill, alpha));

    if active_t > 0.01 {
        p.rect_stroke(
            rect,
            CornerRadius::same(10),
            Stroke::new(
                1.0_f32,
                with_alpha(
                    Color32::from_rgba_unmultiplied(
                        ACCENT_GLOW.r(),
                        ACCENT_GLOW.g(),
                        ACCENT_GLOW.b(),
                        (130.0 * active_t) as u8,
                    ),
                    alpha,
                ),
            ),
            StrokeKind::Inside,
        );
    }

    let text_col = with_alpha(
        lerp_color_rgb(
            lerp_color_rgb(TEXT_PRIMARY, ACCENT_ICE, hover_t),
            ACCENT_ICE,
            active_t,
        ),
        alpha,
    );
    let right_reserve = if loading { 62.0 } else { 14.0 };
    let max_text_w = (width - 14.0 - right_reserve).max(40.0);
    let mut job = egui::text::LayoutJob::single_section(
        label.to_owned(),
        egui::TextFormat {
            font_id: if active { font_semibold(12.0) } else { font_medium(12.0) },
            color: text_col,
            ..Default::default()
        },
    );
    job.wrap = egui::text::TextWrapping {
        max_width: max_text_w,
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = p.layout_job(job);
    let text_y = rect.center().y - galley.mesh_bounds.center().y;
    p.galley(Pos2::new(rect.left() + 10.0, text_y), galley, text_col);

    if loading {
        let status_rect = Rect::from_min_max(
            Pos2::new(rect.right() - 60.0, rect.top()),
            Pos2::new(rect.right() - 10.0, rect.bottom()),
        );
        paint_ink_centered_text(
            p,
            status_rect,
            egui::Align2::RIGHT_CENTER,
            "Loading…".to_owned(),
            font_medium(11.0),
            with_alpha(ACCENT_GLOW, alpha),
        );
    }

    resp
}

fn format_speed(speed: f64) -> String {
    let rounded = (speed * 100.0).round() / 100.0;
    if (rounded - rounded.round()).abs() < 0.005 {
        format!("{}x", rounded.round() as i32)
    } else if (rounded * 10.0 - (rounded * 10.0).round()).abs() < 0.05 {
        format!("{:.1}x", rounded)
    } else {
        format!("{:.2}x", rounded)
    }
}

fn lerp_color_rgb(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgb(
        lerp(a.r() as f32, b.r() as f32, t).round() as u8,
        lerp(a.g() as f32, b.g() as f32, t).round() as u8,
        lerp(a.b() as f32, b.b() as f32, t).round() as u8,
    )
}

fn lerp_color_rgba(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        lerp(a.r() as f32, b.r() as f32, t).round() as u8,
        lerp(a.g() as f32, b.g() as f32, t).round() as u8,
        lerp(a.b() as f32, b.b() as f32, t).round() as u8,
        lerp(a.a() as f32, b.a() as f32, t).round() as u8,
    )
}

fn speed_pill_button(
    ui: &mut egui::Ui,
    id: Id,
    label: &str,
    height: f32,
    active: bool,
    alpha: f32,
) -> egui::Response {
    let label_font = font_semibold(12.0);
    let label_w = ui
        .painter()
        .layout_no_wrap(label.to_owned(), label_font.clone(), TEXT_PRIMARY)
        .size()
        .x;
    let target_w = (label_w + 16.0).max(height);
    let pill_w = ui
        .ctx()
        .animate_value_with_time(id.with("w"), target_w, 0.14);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(pill_w, height), Sense::click());
    let corner = CornerRadius::same((height * 0.5).round() as u8);
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
    let press_t = ui
        .ctx()
        .animate_bool_with_time(id.with("p"), resp.is_pointer_button_down_on(), 0.07);
    let active_t = ui
        .ctx()
        .animate_bool_with_time(id.with("a"), active, 0.16);

    let scale = 1.0 + hover_t * 0.07 - press_t * 0.10;
    let draw_rect = Rect::from_center_size(rect.center(), rect.size() * scale);
    let p = ui.painter();

    let idle_a = (hover_t * 26.0 + press_t * 24.0).clamp(0.0, 255.0) as u8;
    let idle_bg = Color32::from_rgba_unmultiplied(255, 255, 255, idle_a);
    let act_a = (42.0 + hover_t * 26.0 + press_t * 14.0).clamp(0.0, 255.0) as u8;
    let act_bg = Color32::from_rgba_unmultiplied(
        ACCENT_ORANGE.r(),
        ACCENT_ORANGE.g(),
        ACCENT_ORANGE.b(),
        act_a,
    );
    let bg = lerp_color_rgba(idle_bg, act_bg, active_t);
    if bg.a() > 0 {
        p.rect_filled(draw_rect, corner, with_alpha(bg, alpha));
    }

    if active_t > 0.01 {
        p.rect_stroke(
            draw_rect,
            corner,
            Stroke::new(
                1.0_f32,
                with_alpha(
                    Color32::from_rgba_unmultiplied(
                        ACCENT_GLOW.r(),
                        ACCENT_GLOW.g(),
                        ACCENT_GLOW.b(),
                        (125.0 * active_t) as u8,
                    ),
                    alpha,
                ),
            ),
            StrokeKind::Inside,
        );
    }

    let idle_text = lerp_color_rgb(TEXT_PRIMARY, Color32::WHITE, hover_t);
    let text_col = with_alpha(lerp_color_rgb(idle_text, ACCENT_GLOW, active_t), alpha);
    paint_cap_centered_text(
        p,
        draw_rect,
        egui::Align2::CENTER_CENTER,
        label.to_owned(),
        font_semibold(12.0),
        text_col,
    );
    resp
}

fn compact_chip(
    ui: &mut egui::Ui,
    id: Id,
    label: &str,
    active: bool,
    alpha: f32,
    width: f32,
) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 24.0), Sense::click());
    let hover_t = ui
        .ctx()
        .animate_bool_with_time(id.with("h"), resp.hovered(), 0.14);
    let active_t = ui
        .ctx()
        .animate_bool_with_time(id.with("a"), active, 0.16);
    let p = ui.painter();

    let idle_fill = Color32::from_rgba_unmultiplied(255, 255, 255, (14.0 + hover_t * 20.0) as u8);
    let act_fill = Color32::from_rgba_unmultiplied(
        ACCENT_ORANGE.r(),
        ACCENT_ORANGE.g(),
        ACCENT_ORANGE.b(),
        (56.0 + hover_t * 24.0) as u8,
    );
    let fill = lerp_color_rgba(idle_fill, act_fill, active_t);
    p.rect_filled(rect, CornerRadius::same(12), with_alpha(fill, alpha));
    if active_t > 0.01 {
        p.rect_stroke(
            rect,
            CornerRadius::same(12),
            Stroke::new(
                1.0_f32,
                with_alpha(
                    Color32::from_rgba_unmultiplied(
                        ACCENT_GLOW.r(),
                        ACCENT_GLOW.g(),
                        ACCENT_GLOW.b(),
                        (135.0 * active_t) as u8,
                    ),
                    alpha,
                ),
            ),
            StrokeKind::Inside,
        );
    }
    let text_col = with_alpha(
        lerp_color_rgb(
            lerp_color_rgb(TEXT_PRIMARY, ACCENT_ICE, hover_t),
            ACCENT_ICE,
            active_t,
        ),
        alpha,
    );
    paint_ink_centered_text(
        p,
        rect,
        egui::Align2::CENTER_CENTER,
        label.to_owned(),
        font_medium(11.5),
        text_col,
    );
    resp
}

fn sync_delay_row(
    ui: &mut egui::Ui,
    id: Id,
    label: &str,
    delay_secs: f64,
    step_secs: f64,
    reset_shortcut: &str,
    card_w: f32,
    alpha: f32,
) -> Option<f64> {
    ui.add_space(8.0);
    let (sep_rect, _) = ui.allocate_exact_size(Vec2::new(card_w, 1.0), Sense::hover());
    ui.painter().rect_filled(
        sep_rect,
        CornerRadius::ZERO,
        with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 22), alpha),
    );
    ui.add_space(8.0);

    let mut next: Option<f64> = None;
    let is_offset = delay_secs.abs() > 1e-4;
    let val_label = format_delay_ms(delay_secs);

    ui.allocate_ui_with_layout(
        Vec2::new(card_w, 24.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            let controls_w = 26.0 + 4.0 + 68.0 + 4.0 + 26.0;
            let lbl_w = (card_w - controls_w).max(60.0);
            let (lbl_rect, _) = ui.allocate_exact_size(Vec2::new(lbl_w, 24.0), Sense::hover());
            paint_ink_centered_text(
                ui.painter(),
                lbl_rect,
                egui::Align2::LEFT_CENTER,
                label.to_owned(),
                font_medium(12.0),
                with_alpha(TEXT_MUTED, alpha),
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                if compact_chip(ui, id.with("plus"), "+", false, alpha, 26.0)
                    .on_hover_text("+50 ms")
                    .clicked()
                {
                    next = Some(delay_secs + step_secs);
                }
                let reset_tip =
                    format_tooltip_with_shortcut("Click to reset to 0 ms", reset_shortcut);
                if compact_chip(ui, id.with("val"), &val_label, is_offset, alpha, 68.0)
                    .on_hover_text(reset_tip)
                    .clicked()
                    && is_offset
                {
                    next = Some(0.0);
                }
                if compact_chip(ui, id.with("minus"), "-", false, alpha, 26.0)
                    .on_hover_text("-50 ms")
                    .clicked()
                {
                    next = Some(delay_secs - step_secs);
                }
            });
        },
    );
    next
}

fn eq_band_row(
    ui: &mut egui::Ui,
    id_salt: &str,
    label: &str,
    db: &mut f32,
    row_w: f32,
    alpha: f32,
) -> bool {
    let mut changed = false;
    let row_h = 22.0;
    let label_w = 46.0;
    let val_w = 46.0;
    let slider_w = (row_w - label_w - val_w - 16.0).max(80.0);

    ui.allocate_ui_with_layout(
        Vec2::new(row_w, row_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            let (lbl_rect, _) = ui.allocate_exact_size(Vec2::new(label_w, row_h), Sense::hover());
            paint_ink_centered_text(
                ui.painter(),
                lbl_rect,
                egui::Align2::LEFT_CENTER,
                label.to_owned(),
                font_medium(12.0),
                with_alpha(TEXT_PRIMARY, alpha),
            );

            let id = Id::new(id_salt);
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(slider_w, row_h), Sense::click_and_drag());
            let pad = 6.0;
            let track_left = rect.left() + pad;
            let track_right = rect.right() - pad;
            let track_w = (track_right - track_left).max(1.0);

            if resp.double_clicked() {
                *db = 0.0;
                changed = true;
            } else if resp.dragged() || resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let frac = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                    let raw = EQ_MIN_DB + frac * (EQ_MAX_DB - EQ_MIN_DB);
                    let snapped = (raw * 2.0).round() / 2.0;
                    if (snapped - *db).abs() > 0.01 {
                        *db = snapped.clamp(EQ_MIN_DB, EQ_MAX_DB);
                        changed = true;
                    }
                }
            }

            let active_t = ui.ctx().animate_bool_with_time(
                id.with("act"),
                resp.hovered() || resp.dragged(),
                0.14,
            );
            let track_h = lerp(4.0, 6.0, active_t);
            let cy = rect.center().y;
            let track_rect = Rect::from_min_max(
                Pos2::new(track_left, cy - track_h * 0.5),
                Pos2::new(track_right, cy + track_h * 0.5),
            );
            let track_r = CornerRadius::same((track_h * 0.5).ceil() as u8);
            let p = ui.painter();

            p.rect_filled(
                track_rect,
                track_r,
                with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 34), alpha),
            );

            let mid_x = track_rect.center().x;
            let target_frac = ((*db - EQ_MIN_DB) / (EQ_MAX_DB - EQ_MIN_DB)).clamp(0.0, 1.0);
            let anim_frac = ui.ctx().animate_value_with_time(
                id.with("pos"),
                target_frac,
                if resp.dragged() { 0.0 } else { 0.18 },
            );
            let knob_x = track_left + track_w * anim_frac;

            // Tacca centrale 0 dB centrata verticalmente, discreta e arrotondata
            let tick_rect = Rect::from_center_size(Pos2::new(mid_x, cy), Vec2::new(2.0, 10.0));
            p.rect_filled(
                tick_rect,
                CornerRadius::same(1),
                with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 68), alpha),
            );

            let fill_min_x = mid_x.min(knob_x);
            let fill_max_x = mid_x.max(knob_x);
            if fill_max_x - fill_min_x > 0.5 {
                let fill_rect = Rect::from_min_max(
                    Pos2::new(fill_min_x, track_rect.top()),
                    Pos2::new(fill_max_x, track_rect.bottom()),
                );
                let bar_col = Color32::from_rgb(
                    lerp(ACCENT_ORANGE.r() as f32, ACCENT_GLOW.r() as f32, active_t) as u8,
                    lerp(ACCENT_ORANGE.g() as f32, ACCENT_GLOW.g() as f32, active_t) as u8,
                    lerp(ACCENT_ORANGE.b() as f32, ACCENT_GLOW.b() as f32, active_t) as u8,
                );
                p.rect_filled(fill_rect, track_r, with_alpha(bar_col, alpha));
            }

            let knob_pos = Pos2::new(knob_x, cy);
            if active_t > 0.02 {
                p.circle_filled(
                    knob_pos,
                    8.5 * active_t,
                    with_alpha(
                        Color32::from_rgba_unmultiplied(242, 98, 42, 85),
                        active_t * alpha,
                    ),
                );
            }
            p.circle_filled(
                knob_pos,
                lerp(4.5, 5.8, active_t),
                with_alpha(ACCENT_ICE, alpha),
            );

            let (val_rect, _) = ui.allocate_exact_size(Vec2::new(val_w, row_h), Sense::hover());
            let val_text = if db.abs() < 0.05 {
                "0 dB".to_string()
            } else if (*db - db.round()).abs() < 0.05 {
                format!("{:+.0} dB", *db)
            } else {
                format!("{:+.1} dB", *db)
            };
            let non_zero_t = ui
                .ctx()
                .animate_bool_with_time(id.with("nz"), db.abs() >= 0.05, 0.16);
            paint_ink_centered_text(
                ui.painter(),
                val_rect,
                egui::Align2::RIGHT_CENTER,
                val_text,
                font_medium(11.0),
                with_alpha(lerp_color_rgb(TEXT_MUTED, ACCENT_GLOW, non_zero_t), alpha),
            );
        },
    );
    changed
}

#[allow(clippy::too_many_arguments)]
fn image_slider_row(
    ui: &mut egui::Ui,
    id_salt: &str,
    icon_glyph: &str,
    label: &str,
    value: &mut f32,
    min_val: f32,
    max_val: f32,
    default_val: f32,
    step: f32,
    format_val: impl Fn(f32) -> String,
    row_w: f32,
    alpha: f32,
) -> bool {
    let mut changed = false;
    let row_h = 22.0;
    let ico_w = 18.0;
    let label_w = 66.0;
    let val_w = 40.0;
    let slider_w = (row_w - ico_w - label_w - val_w - 18.0).max(76.0);

    ui.allocate_ui_with_layout(
        Vec2::new(row_w, row_h),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 6.0;

            let (ico_rect, _) = ui.allocate_exact_size(Vec2::splat(ico_w), Sense::hover());
            draw_material_icon(
                ui.painter(),
                ico_rect,
                icon_glyph,
                16.0,
                with_alpha(TEXT_MUTED, alpha),
            );

            let (lbl_rect, _) = ui.allocate_exact_size(Vec2::new(label_w, row_h), Sense::hover());
            paint_cap_centered_text(
                ui.painter(),
                lbl_rect,
                egui::Align2::LEFT_CENTER,
                label.to_owned(),
                font_medium(12.0),
                with_alpha(TEXT_PRIMARY, alpha),
            );

            let id = Id::new(id_salt);
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(slider_w, row_h), Sense::click_and_drag());
            let pad = 6.0;
            let track_left = rect.left() + pad;
            let track_right = rect.right() - pad;
            let track_w = (track_right - track_left).max(1.0);

            if resp.double_clicked() {
                if (*value - default_val).abs() > 0.001 {
                    *value = default_val;
                    changed = true;
                }
            } else if resp.dragged() || resp.clicked() {
                if let Some(pos) = resp.interact_pointer_pos() {
                    let frac = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
                    let raw = min_val + frac * (max_val - min_val);
                    let snapped = (raw / step).round() * step;
                    let clamped = snapped.clamp(min_val, max_val);
                    if (clamped - *value).abs() > 0.001 {
                        *value = clamped;
                        changed = true;
                    }
                }
            }

            let active_t = ui.ctx().animate_bool_with_time(
                id.with("act"),
                resp.hovered() || resp.dragged(),
                0.14,
            );
            let track_h = lerp(4.0, 6.0, active_t);
            let cy = rect.center().y;
            let track_rect = Rect::from_min_max(
                Pos2::new(track_left, cy - track_h * 0.5),
                Pos2::new(track_right, cy + track_h * 0.5),
            );
            let track_r = CornerRadius::same((track_h * 0.5).ceil() as u8);
            let p = ui.painter();

            p.rect_filled(
                track_rect,
                track_r,
                with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 34), alpha),
            );

            let def_frac = ((default_val - min_val) / (max_val - min_val)).clamp(0.0, 1.0);
            let mid_x = track_left + track_w * def_frac;
            let target_frac = ((*value - min_val) / (max_val - min_val)).clamp(0.0, 1.0);
            let anim_frac = ui.ctx().animate_value_with_time(
                id.with("pos"),
                target_frac,
                if resp.dragged() { 0.0 } else { 0.16 },
            );
            let knob_x = track_left + track_w * anim_frac;

            if def_frac > 0.001 && def_frac < 0.999 {
                let tick_rect = Rect::from_center_size(Pos2::new(mid_x, cy), Vec2::new(2.0, 10.0));
                p.rect_filled(
                    tick_rect,
                    CornerRadius::same(1),
                    with_alpha(Color32::from_rgba_unmultiplied(255, 255, 255, 68), alpha),
                );
            }

            let fill_min_x = mid_x.min(knob_x);
            let fill_max_x = mid_x.max(knob_x);
            if fill_max_x - fill_min_x > 0.5 {
                let fill_rect = Rect::from_min_max(
                    Pos2::new(fill_min_x, track_rect.top()),
                    Pos2::new(fill_max_x, track_rect.bottom()),
                );
                let bar_col = Color32::from_rgb(
                    lerp(ACCENT_ORANGE.r() as f32, ACCENT_GLOW.r() as f32, active_t) as u8,
                    lerp(ACCENT_ORANGE.g() as f32, ACCENT_GLOW.g() as f32, active_t) as u8,
                    lerp(ACCENT_ORANGE.b() as f32, ACCENT_GLOW.b() as f32, active_t) as u8,
                );
                p.rect_filled(fill_rect, track_r, with_alpha(bar_col, alpha));
            }

            let knob_pos = Pos2::new(knob_x, cy);
            if active_t > 0.02 {
                p.circle_filled(
                    knob_pos,
                    8.5 * active_t,
                    with_alpha(
                        Color32::from_rgba_unmultiplied(242, 98, 42, 85),
                        active_t * alpha,
                    ),
                );
            }
            p.circle_filled(
                knob_pos,
                lerp(4.5, 5.8, active_t),
                with_alpha(ACCENT_ICE, alpha),
            );

            let (val_rect, _) = ui.allocate_exact_size(Vec2::new(val_w, row_h), Sense::hover());
            let non_def_t = ui.ctx().animate_bool_with_time(
                id.with("nd"),
                (*value - default_val).abs() >= 0.005,
                0.16,
            );
            paint_ink_centered_text(
                ui.painter(),
                val_rect,
                egui::Align2::RIGHT_CENTER,
                format_val(*value),
                font_medium(11.0),
                with_alpha(lerp_color_rgb(TEXT_MUTED, ACCENT_GLOW, non_def_t), alpha),
            );
        },
    );
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chapter_index_at_tracks_boundaries() {
        let chs = vec![
            Chapter { start_secs: 0.0, end_secs: 30.0, title: "Intro".into() },
            Chapter { start_secs: 30.0, end_secs: 90.0, title: "Act I".into() },
            Chapter { start_secs: 90.0, end_secs: 150.0, title: "Outro".into() },
        ];
        assert_eq!(chapter_index_at(&chs, 0.0), Some(0));
        assert_eq!(chapter_index_at(&chs, 29.5), Some(0));
        assert_eq!(chapter_index_at(&chs, 30.0), Some(1));
        assert_eq!(chapter_index_at(&chs, 149.0), Some(2));
        assert_eq!(chapter_index_at(&[], 10.0), None);
    }

    #[test]
    fn compute_video_rect_respects_aspect_ratios() {
        let stage = Rect::from_min_size(Pos2::ZERO, Vec2::new(1600.0, 900.0));
        let auto_rect = compute_video_rect(stage, 1920, 1080, None, AspectRatio::Auto);
        assert!((auto_rect.width() - 1600.0).abs() < 0.5);
        assert!((auto_rect.height() - 900.0).abs() < 0.5);

        let r43 = compute_video_rect(stage, 1920, 1080, None, AspectRatio::R4_3);
        assert!((r43.width() - 1200.0).abs() < 0.5);
        assert!((r43.height() - 900.0).abs() < 0.5);

        let stretch = compute_video_rect(stage, 640, 480, None, AspectRatio::Stretch);
        assert_eq!(stretch, stage);

        let anamorphic = compute_video_rect(stage, 720, 576, Some(16.0 / 9.0), AspectRatio::Auto);
        assert!((anamorphic.width() - 1600.0).abs() < 0.5);
    }

    #[test]
    fn mini_window_size_respects_media_aspect_and_bounds() {
        let widescreen = compute_mini_window_size(Some((1920, 1080)), None, AspectRatio::Auto);
        assert_eq!(widescreen.x, MINI_DEFAULT_WIDTH);
        assert!((widescreen.x / widescreen.y - (16.0 / 9.0)).abs() < 0.03);

        let portrait = compute_mini_window_size(Some((1080, 1920)), None, AspectRatio::Auto);
        assert!(portrait.x >= MINI_MIN_WINDOW_SIZE.x);
        assert!(portrait.y >= portrait.x);

        let audio_only = compute_mini_window_size(None, None, AspectRatio::Auto);
        assert_eq!(audio_only, MINI_AUDIO_SIZE);
    }

    #[test]
    fn mini_window_pos_places_on_primary_or_parent_monitor() {
        let size = Vec2::new(420.0, 236.0);
        let primary_outer = Rect::from_min_size(Pos2::new(100.0, 100.0), Vec2::new(1100.0, 700.0));
        let pos = compute_mini_window_pos(size, Some(primary_outer), Some(Vec2::new(1920.0, 1080.0)))
            .unwrap();
        assert_eq!(pos, Pos2::new(1920.0 - 420.0 - 28.0, 1080.0 - 236.0 - 68.0));

        // Secondary monitor with negative X stays anchored near the parent window
        let secondary_outer =
            Rect::from_min_size(Pos2::new(-1400.0, 120.0), Vec2::new(1100.0, 700.0));
        let pos2 =
            compute_mini_window_pos(size, Some(secondary_outer), Some(Vec2::new(1920.0, 1080.0)))
                .unwrap();
        assert_eq!(
            pos2,
            Pos2::new(
                secondary_outer.right() - 420.0 - 24.0,
                secondary_outer.bottom() - 236.0 - 24.0
            )
        );
    }

    #[test]
    fn audio_waveform_animates_constantly_without_audio_and_reacts_with_audio() {
        let mut wf = AudioWaveformState::default();

        // Con silenzio o audio sotto soglia resta in animazione costante ma la fase avanza
        let before: Vec<f32> = (0..48).map(|i| wf.bar_height_norm(i, 48, 0.5)).collect();
        for _ in 0..30 {
            wf.update(1.0 / 60.0, true, AudioBands {
                level: 0.01,
                bass: 0.01,
                mid: 0.005,
                treble: 0.005,
            });
        }
        let after: Vec<f32> = (0..48).map(|i| wf.bar_height_norm(i, 48, 0.5)).collect();
        let max_idle_delta = before
            .iter()
            .zip(after.iter())
            .map(|(a, b)| (b - a).abs())
            .fold(0.0_f32, f32::max);
        assert!(wf.reactivity < 0.01, "sotto soglia deve restare idle, reactivity={}", wf.reactivity);
        assert!(wf.phase > 0.5, "la fase dell'animazione costante deve avanzare");
        assert!(
            max_idle_delta > 0.05,
            "le pillole devono muoversi anche senza audio sufficiente: max_idle_delta={max_idle_delta}"
        );
        assert!(after.iter().all(|h| (0.0..=1.0).contains(h)));

        // Quando arriva audio sopra soglia diventa adattivo e aumenta l'escursione dinamica
        let strong = AudioBands {
            level: 0.85,
            bass: 0.90,
            mid: 0.72,
            treble: 0.55,
        };
        for _ in 0..45 {
            wf.update(1.0 / 60.0, true, strong);
        }
        assert!(wf.reactivity > 0.85, "con audio forte deve diventare reattivo, reactivity={}", wf.reactivity);
        let peak_reactive = (0..48)
            .map(|i| wf.bar_height_norm(i, 48, 0.5))
            .fold(0.0_f32, f32::max);
        assert!(
            peak_reactive > 0.65,
            "con audio forte la waveform deve raggiungere picchi elevati: {peak_reactive}"
        );

        // Profilo morbido tra pillole adiacenti (niente salti seghettati)
        let max_adjacent_jump = (0..47)
            .map(|i| (wf.bar_height_norm(i, 48, 0.5) - wf.bar_height_norm(i + 1, 48, 0.5)).abs())
            .fold(0.0_f32, f32::max);
        assert!(
            max_adjacent_jump < 0.25,
            "le pillole vicine devono formare una curva morbida: max jump {max_adjacent_jump}"
        );

        // Quando l'audio cala di nuovo nel silenzio torna gradualmente all'animazione costante
        for _ in 0..180 {
            wf.update(1.0 / 60.0, false, AudioBands::default());
        }
        assert!(wf.reactivity < 0.05, "dopo silenzio prolungato deve rientrare in idle");
    }

    #[test]
    fn volume_scroll_steps_cleanly_by_five_percent() {
        assert_eq!(step_volume_by_five_percent(0.50, false, 1), 0.55);
        assert_eq!(step_volume_by_five_percent(0.50, false, -1), 0.45);
        // Da un valore intermedio (es. da slider) si allinea al multiplo di 5 più vicino nella direzione dello scroll
        assert_eq!(step_volume_by_five_percent(0.43, false, 1), 0.45);
        assert_eq!(step_volume_by_five_percent(0.43, false, -1), 0.40);
        // Da mute: scroll su porta a 5%, scroll giù resta a 0%
        assert_eq!(step_volume_by_five_percent(0.60, true, 1), 0.05);
        assert_eq!(step_volume_by_five_percent(0.60, true, -1), 0.0);
        // Limiti 0% e 100%
        assert_eq!(step_volume_by_five_percent(1.0, false, 1), 1.0);
        assert_eq!(step_volume_by_five_percent(0.0, false, -1), 0.0);
    }

    #[test]
    fn pending_window_restore_waits_for_fullscreen_exit_then_restores_normal_size() {
        let target = WindowGeometry {
            inner_size: Vec2::new(1100.0, 700.0),
            outer_pos: Some(Pos2::new(120.0, 80.0)),
            maximized: false,
        };
        let mut pending = PendingWindowRestore::new(target);

        // Finché il WM è ancora in fullscreen aspetta senza consumare i tentativi di apply
        assert_eq!(
            pending.step(true, false, false, Some(Vec2::new(1920.0, 1080.0))),
            RestoreStep::Wait
        );
        assert_eq!(
            pending.step(true, false, false, Some(Vec2::new(1920.0, 1080.0))),
            RestoreStep::Wait
        );

        // Appena il WM lascia il fullscreen (riportando la mini-size 360x152) applica la geometria normale
        assert_eq!(
            pending.step(false, false, false, Some(MINI_AUDIO_SIZE)),
            RestoreStep::Apply(target)
        );
        // Se per un frame il WM è ancora fermo alla mini-size, riprova
        assert_eq!(
            pending.step(false, false, false, Some(MINI_AUDIO_SIZE)),
            RestoreStep::Apply(target)
        );
        // Non appena la finestra raggiunge le dimensioni normali si ferma
        assert_eq!(
            pending.step(false, false, false, Some(Vec2::new(1100.0, 700.0))),
            RestoreStep::Done
        );
    }

    #[test]
    fn video_zoom_steps_cleanly_and_respects_bounds() {
        assert!((step_video_zoom(1.0, 1) - 1.10).abs() < 1e-4);
        assert!((step_video_zoom(1.0, 10) - 2.00).abs() < 1e-4);
        assert!((step_video_zoom(2.0, 1) - 2.25).abs() < 1e-4);
        assert!((step_video_zoom(2.25, -1) - 2.00).abs() < 1e-4);
        assert!((step_video_zoom(2.0, -1) - 1.90).abs() < 1e-4);
        // Da un valore intermedio (es. da slider) si allinea al passo successivo nella direzione richiesta
        assert!((step_video_zoom(1.33, 1) - 1.40).abs() < 1e-4);
        assert!((step_video_zoom(1.33, -1) - 1.30).abs() < 1e-4);
        // Limiti 100% e 500%
        assert_eq!(step_video_zoom(1.0, -1), VIDEO_ZOOM_MIN);
        assert_eq!(step_video_zoom(5.0, 1), VIDEO_ZOOM_MAX);
    }

    #[test]
    fn video_zoom_keeps_anchor_point_and_clamps_uv_to_stage() {
        let stage = Rect::from_min_size(Pos2::new(0.0, 36.0), Vec2::new(1600.0, 900.0));
        let base = compute_video_rect(stage, 1920, 1080, None, AspectRatio::Auto);
        assert_eq!(base, stage);

        // Zoom al 200% centrato -> paint_rect riempie lo stage, UV [0.25, 0.25, 0.75, 0.75]
        let centered_virtual = compute_zoomed_video_rect(base, stage, 2.0, Vec2::ZERO);
        let (paint_rect, uv) = compute_video_paint_and_uv(centered_virtual, stage);
        assert_eq!(paint_rect, stage);
        assert!((uv[0] - 0.25).abs() < 1e-4);
        assert!((uv[1] - 0.25).abs() < 1e-4);
        assert!((uv[2] - 0.75).abs() < 1e-4);
        assert!((uv[3] - 0.75).abs() < 1e-4);

        // Zoom ancorato al cursore a (1200, 486) (u=0.75, v=0.50) mantiene quel punto sotto al cursore
        let anchor = Pos2::new(1200.0, 486.0);
        let pan = zoom_pan_around_anchor(1.0, Vec2::ZERO, 2.0, anchor, base, stage);
        let zoomed_virtual = compute_zoomed_video_rect(base, stage, 2.0, pan);
        let u_after = (anchor.x - zoomed_virtual.left()) / zoomed_virtual.width();
        let v_after = (anchor.y - zoomed_virtual.top()) / zoomed_virtual.height();
        assert!((u_after - 0.75).abs() < 1e-4);
        assert!((v_after - 0.50).abs() < 1e-4);

        // Tornando a 100% il pan si azzera automaticamente
        let reset_pan = zoom_pan_around_anchor(2.0, pan, 1.0, anchor, base, stage);
        assert_eq!(reset_pan, Vec2::ZERO);

        // Su video 4:3 in finestra 16:9 al 110% (ancora più stretto dello stage in X), il pan X resta 0
        let base_43 = compute_video_rect(stage, 1440, 1080, None, AspectRatio::Auto);
        let clamped_43 = clamp_video_pan(Vec2::new(0.4, 0.4), base_43, stage, 1.1);
        assert_eq!(clamped_43.x, 0.0);
        assert!(clamped_43.y > 0.0 && clamped_43.y <= 0.05);
    }
}
