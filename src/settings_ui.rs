use crate::settings::{
    encode_shortcut, format_shortcut_display, key_to_name, AppSettings, ResumePlaybackMode,
    ShortcutAction, ShortcutBindings, ToneMappingMode,
};
use crate::ui::{
    draw_close_icon, font_medium, font_semibold, lerp, paint_frosted_glass_surface,
    paint_ink_centered_text, with_alpha, GlassBackdrop, ACCENT_GLOW, ACCENT_ICE, ACCENT_ORANGE,
    BG_CINEMA, TEXT_PRIMARY,
};
use crate::updater::UpdateState;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Id, Layout, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2,
};

const TEXT_SECONDARY: Color32 = Color32::from_rgb(212, 214, 224);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    Playback,
    Appearance,
    Shortcuts,
    Credits,
}

const SETTINGS_TABS: [(SettingsTab, &str); 4] = [
    (SettingsTab::Playback, "Playback"),
    (SettingsTab::Appearance, "Appearance"),
    (SettingsTab::Shortcuts, "Shortcuts"),
    (SettingsTab::Credits, "Credits"),
];

const SHORTCUT_CAPTURE_ID: &str = "kino_shortcut_capture";

pub fn is_capturing_shortcut(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<Option<ShortcutAction>>(Id::new(SHORTCUT_CAPTURE_ID)))
        .flatten()
        .is_some()
}

pub fn clear_shortcut_capture(ctx: &egui::Context) {
    ctx.data_mut(|d| {
        d.insert_temp::<Option<ShortcutAction>>(Id::new(SHORTCUT_CAPTURE_ID), None);
    });
}

const TAB_CONTENT_SLIDE_PX: f32 = 18.0;

impl SettingsTab {
    fn index(self) -> usize {
        match self {
            Self::Playback => 0,
            Self::Appearance => 1,
            Self::Shortcuts => 2,
            Self::Credits => 3,
        }
    }

    fn from_index(idx: usize) -> Self {
        SETTINGS_TABS
            .get(idx)
            .map(|(tab, _)| *tab)
            .unwrap_or(Self::Playback)
    }
}

#[derive(Clone, Copy)]
struct TabBarAnimState {
    pill_pos: f32,
    pill_vel: f32,
    pressing: bool,
    scrubbing: bool,
    press_start_x: f32,
    press_start_time: f64,
    grab_offset: f32,
    last_tab_idx: usize,
    content_offset_x: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateAction {
    None,
    Check,
    Install,
}

pub struct SettingsModalOutcome {
    pub changed: bool,
    pub close_requested: bool,
    pub default_volume_changed: bool,
    pub update_action: UpdateAction,
}

pub fn render_settings_modal(
    ctx: &egui::Context,
    settings: &mut AppSettings,
    active_tab: &mut SettingsTab,
    logo_texture: Option<&egui::TextureHandle>,
    update_state: &UpdateState,
    backdrop: Option<GlassBackdrop>,
    anim_t: f32,
    interactive: bool,
) -> SettingsModalOutcome {
    let mut outcome = SettingsModalOutcome {
        changed: false,
        close_requested: false,
        default_volume_changed: false,
        update_action: UpdateAction::None,
    };

    let anim_t = anim_t.clamp(0.0, 1.0);
    let screen = ctx.screen_rect();
    let modal_w = (screen.width() - 48.0).clamp(380.0, 560.0);
    let modal_h = (screen.height() - 64.0).clamp(360.0, 510.0);
    let slide_y = (1.0 - anim_t) * 14.0;
    let modal_rect = Rect::from_center_size(
        screen.center() + Vec2::new(0.0, slide_y),
        Vec2::new(modal_w, modal_h),
    );

    // Unica Area Foreground (sempre sopra alle pillole Middle): scrim + modale centrata
    egui::Area::new(Id::new("kino_settings_overlay"))
        .order(egui::Order::Foreground)
        .interactable(interactive)
        .fixed_pos(screen.min)
        .fade_in(false)
        .show(ctx, |ui| {
            let (_, scrim_resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter().rect_filled(
                screen,
                0.0,
                Color32::from_rgba_unmultiplied(6, 8, 13, (175.0 * anim_t) as u8),
            );
            if interactive && scrim_resp.clicked() {
                if let Some(pos) = scrim_resp.interact_pointer_pos() {
                    if !modal_rect.contains(pos) {
                        outcome.close_requested = true;
                    }
                }
            }

            // Modale Frosted Glass centrata (leggibile anche sopra video molto chiari)
            paint_frosted_glass_surface(
                ui.painter(),
                modal_rect,
                26.0,
                anim_t,
                settings.glass_intensity.clamp(0.35, 0.72),
                backdrop,
            );
            // Extra velo scuro dentro la modale per contrasto testo ottimale
            ui.painter().rect_filled(
                modal_rect,
                CornerRadius::same(26),
                Color32::from_rgba_unmultiplied(10, 12, 18, (145.0 * anim_t) as u8),
            );

            let inner = modal_rect.shrink2(Vec2::new(24.0, 20.0));
            let mut content_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inner)
                    .layout(Layout::top_down(Align::Min)),
            );
            content_ui.multiply_opacity(anim_t);

            // Header: titolo + pulsante chiudi
            content_ui.allocate_ui_with_layout(
                Vec2::new(inner.width(), 32.0),
                Layout::left_to_right(Align::Center),
                |ui| {
                    ui.label(
                        egui::RichText::new("Settings")
                            .font(font_semibold(20.0))
                            .color(ACCENT_ICE),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let (btn_rect, resp) =
                            ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
                        let h = ui
                            .ctx()
                            .animate_bool_with_time(Id::new("set_close_h"), resp.hovered(), 0.12);
                        let p = ui.painter();
                        p.circle_filled(
                            btn_rect.center(),
                            14.0,
                            Color32::from_rgba_unmultiplied(
                                255,
                                255,
                                255,
                                (16.0 + h * 26.0) as u8,
                            ),
                        );
                        draw_close_icon(
                            p,
                            Rect::from_center_size(btn_rect.center(), Vec2::splat(9.5)),
                            if resp.hovered() {
                                ACCENT_ICE
                            } else {
                                TEXT_SECONDARY
                            },
                        );
                        if resp.on_hover_text("Close (Esc)").clicked() {
                            outcome.close_requested = true;
                        }
                    });
                },
            );

            content_ui.add_space(12.0);

            // Barra delle schede a pillola (con animazione a scorrimento e trascinamento stile iOS)
            let content_offset_x = render_tab_bar(&mut content_ui, inner.width(), active_tab);
            content_ui.add_space(16.0);

            // Contenuto scorrevole della scheda attiva con transizione orizzontale
            let footer_h = if *active_tab == SettingsTab::Credits {
                0.0
            } else {
                42.0
            };
            let scroll_h = (content_ui.available_height() - footer_h).max(120.0);
            let row_w = inner.width();

            let (viewport_rect, _) = content_ui.allocate_exact_size(
                Vec2::new(inner.width(), scroll_h),
                Sense::hover(),
            );
            let shifted_rect = viewport_rect.translate(Vec2::new(content_offset_x, 0.0));
            let mut slide_ui = content_ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(shifted_rect)
                    .layout(Layout::top_down(Align::Min)),
            );
            let slide_clip = Rect::from_min_max(
                Pos2::new(modal_rect.left() + 4.0, viewport_rect.top()),
                Pos2::new(modal_rect.right() - 4.0, viewport_rect.bottom()),
            )
            .intersect(ui.clip_rect());
            slide_ui.set_clip_rect(slide_clip);
            if content_offset_x.abs() > 0.25 {
                let fade_t = 1.0 - (content_offset_x.abs() / TAB_CONTENT_SLIDE_PX).clamp(0.0, 1.0);
                slide_ui.multiply_opacity(lerp(0.15, 1.0, fade_t));
            }

            let scroll_out = egui::ScrollArea::vertical()
                .id_salt(("kino_settings_scroll", active_tab.index()))
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(&mut slide_ui, |ui| {
                    ui.set_width(row_w);
                    match *active_tab {
                        SettingsTab::Playback => {
                            render_playback_tab(ui, row_w, settings, &mut outcome);
                        }
                        SettingsTab::Appearance => {
                            render_appearance_tab(ui, row_w, settings, &mut outcome);
                        }
                        SettingsTab::Shortcuts => {
                            render_shortcuts_tab(ui, ctx, row_w, settings, interactive, &mut outcome);
                        }
                        SettingsTab::Credits => {
                            render_credits_tab(
                                ui,
                                ctx,
                                row_w,
                                logo_texture,
                                update_state,
                                &mut outcome,
                            );
                        }
                    }
                });

            // Sfocatura morbida ai bordi superiore e inferiore durante lo scroll
            let scroll_y = scroll_out.state.offset.y;
            let max_scroll = (scroll_out.content_size.y - viewport_rect.height()).max(0.0);
            let fade_h = 26.0_f32.min(viewport_rect.height() * 0.25);
            let fade_x_min = modal_rect.left() + 4.0;
            let fade_x_max = modal_rect.right() - 4.0;
            let edge_painter = content_ui.painter().with_clip_rect(slide_clip);

            let top_t = (scroll_y / 22.0).clamp(0.0, 1.0);
            if top_t > 0.01 {
                paint_vertical_fade(
                    &edge_painter,
                    Rect::from_min_max(
                        Pos2::new(fade_x_min, viewport_rect.top()),
                        Pos2::new(fade_x_max, viewport_rect.top() + fade_h),
                    ),
                    Color32::from_rgba_unmultiplied(12, 14, 20, (230.0 * top_t) as u8),
                    Color32::TRANSPARENT,
                );
            }

            let bottom_t = ((max_scroll - scroll_y) / 22.0).clamp(0.0, 1.0);
            if bottom_t > 0.01 {
                paint_vertical_fade(
                    &edge_painter,
                    Rect::from_min_max(
                        Pos2::new(fade_x_min, viewport_rect.bottom() - fade_h),
                        Pos2::new(fade_x_max, viewport_rect.bottom()),
                    ),
                    Color32::TRANSPARENT,
                    Color32::from_rgba_unmultiplied(12, 14, 20, (230.0 * bottom_t) as u8),
                );
            }

            if !interactive || *active_tab != SettingsTab::Shortcuts {
                clear_shortcut_capture(ctx);
            }

            // Footer con "Ripristina predefiniti" sulle schede di configurazione
            if *active_tab != SettingsTab::Credits {
                content_ui.add_space(10.0);
                content_ui.allocate_ui_with_layout(
                    Vec2::new(inner.width(), 32.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.label(
                            egui::RichText::new("Saved automatically")
                                .size(12.5)
                                .color(TEXT_SECONDARY),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let is_shortcuts = *active_tab == SettingsTab::Shortcuts;
                            let btn_label = if is_shortcuts {
                                "Reset shortcuts"
                            } else {
                                "Reset defaults"
                            };
                            if subtle_pill_button(ui, "reset_defaults", btn_label).clicked() {
                                if is_shortcuts {
                                    settings.shortcuts = ShortcutBindings::default();
                                    clear_shortcut_capture(ctx);
                                    outcome.changed = true;
                                } else {
                                    *settings = AppSettings::default();
                                    outcome.changed = true;
                                    outcome.default_volume_changed = true;
                                }
                            }
                        });
                    },
                );
            }
        });

    outcome
}

fn render_tab_bar(ui: &mut egui::Ui, width: f32, active: &mut SettingsTab) -> f32 {
    let count = SETTINGS_TABS.len();
    let max_idx = (count - 1) as f32;

    let (bar_rect, bar_resp) =
        ui.allocate_exact_size(Vec2::new(width, 36.0), Sense::click_and_drag());
    let pad = 3.0;
    let tab_w = (bar_rect.width() - pad * 2.0) / count as f32;
    let tab_h = bar_rect.height() - pad * 2.0;

    let (dt, now, pointer_pos) = ui.ctx().input(|i| {
        (
            i.unstable_dt.clamp(0.0, 0.05),
            i.time,
            i.pointer.interact_pos().or_else(|| i.pointer.latest_pos()),
        )
    });

    let state_id = Id::new("kino_settings_tab_bar_anim");
    let mut state = ui.ctx().data_mut(|d| {
        *d.get_temp_mut_or_insert_with(state_id, || {
            let idx = active.index();
            TabBarAnimState {
                pill_pos: idx as f32,
                pill_vel: 0.0,
                pressing: false,
                scrubbing: false,
                press_start_x: 0.0,
                press_start_time: now,
                grab_offset: 0.0,
                last_tab_idx: idx,
                content_offset_x: 0.0,
            }
        })
    });

    let is_down = bar_resp.is_pointer_button_down_on() || bar_resp.dragged();

    if is_down {
        if let Some(pos) = pointer_pos {
            let raw_pos = (pos.x - (bar_rect.left() + pad + tab_w * 0.5)) / tab_w;
            if !state.pressing {
                state.pressing = true;
                state.scrubbing = false;
                state.press_start_x = pos.x;
                state.press_start_time = now;
                let pressed_idx = pointer_x_to_tab_idx(pos.x, bar_rect.left() + pad, tab_w, count);
                state.grab_offset = if pressed_idx == active.index() {
                    (state.pill_pos - raw_pos).clamp(-0.45, 0.45)
                } else {
                    0.0
                };
            }

            let moved_px = (pos.x - state.press_start_x).abs();
            let held_secs = now - state.press_start_time;
            if !state.scrubbing && (moved_px > 4.0 || held_secs >= 0.14) {
                state.scrubbing = true;
            }

            if state.scrubbing {
                // Centra gradualmente la pillola sotto al puntatore durante il trascinamento
                state.grab_offset *= (-12.0 * dt).exp();
                let desired = rubber_band_clamp(raw_pos + state.grab_offset, 0.0, max_idx);
                let prev = state.pill_pos;
                let alpha = 1.0 - (-28.0 * dt).exp();
                state.pill_pos = lerp(prev, desired, alpha);
                if dt > 1e-4 {
                    state.pill_vel = (state.pill_pos - prev) / dt;
                }
            }
        }
    } else if state.pressing || bar_resp.clicked() {
        let released = bar_resp.clicked()
            || bar_resp.drag_stopped()
            || ui.input(|i| i.pointer.primary_released());
        if released {
            let release_idx = bar_resp
                .interact_pointer_pos()
                .or(pointer_pos)
                .map(|p| pointer_x_to_tab_idx(p.x, bar_rect.left() + pad, tab_w, count))
                .unwrap_or_else(|| state.pill_pos.round().clamp(0.0, max_idx) as usize);
            *active = SettingsTab::from_index(release_idx);
        }
        state.pressing = false;
        state.scrubbing = false;
    }

    let active_idx = active.index();
    if active_idx != state.last_tab_idx {
        let dir = if active_idx > state.last_tab_idx {
            1.0
        } else {
            -1.0
        };
        state.content_offset_x = dir * TAB_CONTENT_SLIDE_PX;
        state.last_tab_idx = active_idx;
    }

    let mut needs_repaint = state.pressing;
    if !state.scrubbing {
        if step_spring(
            &mut state.pill_pos,
            &mut state.pill_vel,
            active_idx as f32,
            380.0,
            34.0,
            dt,
        ) {
            needs_repaint = true;
        }
    }

    if state.content_offset_x.abs() > 0.25 {
        state.content_offset_x *= (-16.0 * dt).exp();
        needs_repaint = true;
    } else {
        state.content_offset_x = 0.0;
    }

    let lift_t = ui
        .ctx()
        .animate_bool_with_time(Id::new("settings_tab_lift"), state.scrubbing, 0.12);
    if lift_t > 0.005 && lift_t < 0.995 {
        needs_repaint = true;
    }

    let p = ui.painter();
    p.rect_filled(
        bar_rect,
        CornerRadius::same(18),
        Color32::from_rgba_unmultiplied(255, 255, 255, 22),
    );
    p.rect_stroke(
        bar_rect,
        CornerRadius::same(18),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 46)),
        StrokeKind::Inside,
    );

    let base_pill_rect = Rect::from_min_size(
        Pos2::new(bar_rect.left() + pad + state.pill_pos * tab_w, bar_rect.top() + pad),
        Vec2::new(tab_w, tab_h),
    );
    let pill_rect = base_pill_rect.expand2(Vec2::new(lift_t * 2.0, lift_t * 1.2));

    let hovered_idx = if bar_resp.hovered() && !state.scrubbing {
        pointer_pos.map(|pos| pointer_x_to_tab_idx(pos.x, bar_rect.left() + pad, tab_w, count))
    } else {
        None
    };

    // Pillola attiva scorrevole (con leggero effetto sollevato stile iOS durante il trascinamento)
    if lift_t > 0.01 {
        p.rect_filled(
            pill_rect.expand(2.5),
            CornerRadius::same(17),
            with_alpha(ACCENT_ICE, 0.16 * lift_t),
        );
    }
    p.rect_filled(
        pill_rect,
        CornerRadius::same(15),
        with_alpha(ACCENT_ICE, lerp(1.0, 0.94, lift_t)),
    );
    p.rect_stroke(
        pill_rect,
        CornerRadius::same(15),
        Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, lerp(70.0, 170.0, lift_t) as u8),
        ),
        StrokeKind::Inside,
    );

    // Etichette delle schede: contrasto alto allineato a Reset defaults + semibold sulla attiva
    for (idx, (_, label)) in SETTINGS_TABS.iter().enumerate() {
        let r = Rect::from_min_size(
            Pos2::new(bar_rect.left() + pad + idx as f32 * tab_w, bar_rect.top() + pad),
            Vec2::new(tab_w, tab_h),
        );
        let hov_t = ui.ctx().animate_bool_with_time(
            Id::new(("settings_tab_hov", idx)),
            hovered_idx == Some(idx),
            0.14,
        );
        let overlap_w = (r.right().min(pill_rect.right()) - r.left().max(pill_rect.left())).max(0.0);
        let cover_t = (overlap_w / tab_w).clamp(0.0, 1.0);
        let base_col = lerp_color(TEXT_PRIMARY, ACCENT_ICE, hov_t);
        let text_col = lerp_color(base_col, BG_CINEMA, cover_t);
        paint_ink_centered_text(
            p,
            r,
            egui::Align2::CENTER_CENTER,
            (*label).to_owned(),
            if cover_t > 0.5 {
                font_semibold(13.0)
            } else {
                font_medium(13.0)
            },
            text_col,
        );
    }

    ui.ctx().data_mut(|d| d.insert_temp(state_id, state));
    if needs_repaint {
        ui.ctx().request_repaint();
    }

    state.content_offset_x
}

fn pointer_x_to_tab_idx(x: f32, content_left: f32, tab_w: f32, count: usize) -> usize {
    if count <= 1 || tab_w <= 0.0 {
        return 0;
    }
    let idx = ((x - content_left) / tab_w).floor() as isize;
    idx.clamp(0, (count - 1) as isize) as usize
}

fn rubber_band_clamp(x: f32, min: f32, max: f32) -> f32 {
    if x < min {
        let over = min - x;
        min - (over * 0.18).min(0.03)
    } else if x > max {
        let over = x - max;
        max + (over * 0.18).min(0.03)
    } else {
        x
    }
}

fn step_spring(
    pos: &mut f32,
    vel: &mut f32,
    target: f32,
    stiffness: f32,
    damping: f32,
    dt: f32,
) -> bool {
    let dt = dt.clamp(0.0, 0.05);
    let substeps = ((dt / (1.0 / 120.0)).ceil() as usize).clamp(1, 6);
    let sub_dt = dt / substeps as f32;
    for _ in 0..substeps {
        let accel = stiffness * (target - *pos) - damping * *vel;
        *vel += accel * sub_dt;
        *pos += *vel * sub_dt;
    }
    if (target - *pos).abs() < 0.0015 && vel.abs() < 0.008 {
        *pos = target;
        *vel = 0.0;
        false
    } else {
        true
    }
}

fn lerp_color(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    Color32::from_rgba_unmultiplied(
        lerp(a.r() as f32, b.r() as f32, t).round() as u8,
        lerp(a.g() as f32, b.g() as f32, t).round() as u8,
        lerp(a.b() as f32, b.b() as f32, t).round() as u8,
        lerp(a.a() as f32, b.a() as f32, t).round() as u8,
    )
}

fn render_playback_tab(
    ui: &mut egui::Ui,
    row_w: f32,
    settings: &mut AppSettings,
    outcome: &mut SettingsModalOutcome,
) {
    setting_row(
        ui,
        row_w,
        180.0,
        "Skip interval",
        "Duration for skip buttons and left/right arrows",
        |ui| {
            let options = [(5.0, "5s"), (10.0, "10s"), (15.0, "15s"), (30.0, "30s")];
            if segmented_chips(ui, "seek_step", &options, &mut settings.seek_step_secs) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        52.0,
        "Loop playback",
        "Restart media from the beginning when it ends",
        |ui| {
            if glass_toggle(ui, "loop_toggle", &mut settings.loop_playback) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        52.0,
        "Autoplay on open",
        "Start playing immediately when opening a file",
        |ui| {
            if glass_toggle(ui, "autoplay_toggle", &mut settings.autoplay_on_open) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        180.0,
        "Resume playback",
        "Remember position for videos longer than 15 minutes",
        |ui| {
            let options = [
                (ResumePlaybackMode::Ask, "Ask"),
                (ResumePlaybackMode::Auto, "Auto"),
                (ResumePlaybackMode::Off, "Off"),
            ];
            if segmented_chips(ui, "resume_mode", &options, &mut settings.resume_playback) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        52.0,
        "Hardware acceleration",
        "Use GPU video decoding when available, with automatic fallback",
        |ui| {
            if glass_toggle(ui, "hw_accel_toggle", &mut settings.hardware_acceleration) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        212.0,
        "HDR tone mapping",
        "Automatically convert HDR video (PQ / HLG) to SDR",
        |ui| {
            let options = [
                (ToneMappingMode::Auto, ToneMappingMode::Auto.label()),
                (ToneMappingMode::Aces, ToneMappingMode::Aces.label()),
                (ToneMappingMode::Reinhard, ToneMappingMode::Reinhard.label()),
                (ToneMappingMode::Off, ToneMappingMode::Off.label()),
            ];
            if segmented_chips(ui, "hdr_tm_mode", &options, &mut settings.hdr_tone_mapping) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        162.0,
        "Default volume",
        "Audio level applied when Kino starts",
        |ui| {
            if slider_with_percent(ui, "def_vol_slider", 112.0, &mut settings.default_volume) {
                outcome.changed = true;
                outcome.default_volume_changed = true;
            }
        },
    );
}

fn render_appearance_tab(
    ui: &mut egui::Ui,
    row_w: f32,
    settings: &mut AppSettings,
    outcome: &mut SettingsModalOutcome,
) {
    setting_row(
        ui,
        row_w,
        162.0,
        "Frosted Glass intensity",
        "Opacity and satin tint of the floating pills",
        |ui| {
            if slider_with_percent(ui, "glass_int_slider", 112.0, &mut settings.glass_intensity) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        52.0,
        "Background blur",
        "Blur the video frame behind the floating pills",
        |ui| {
            if glass_toggle(ui, "frosted_toggle", &mut settings.frosted_blur) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        180.0,
        "Auto-hide controls",
        "Inactivity delay before hiding the pills",
        |ui| {
            let options = [(1.5, "1.5s"), (2.0, "2s"), (3.5, "3.5s"), (0.0, "Off")];
            if segmented_chips(ui, "hud_delay", &options, &mut settings.hud_hide_delay_secs) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        52.0,
        "Codec badges",
        "Show resolution and codec info in the top pill",
        |ui| {
            if glass_toggle(ui, "badges_toggle", &mut settings.show_codec_badges) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        52.0,
        "Center feedback",
        "Show animated icon on play, pause and skip",
        |ui| {
            if glass_toggle(ui, "feedback_toggle", &mut settings.show_center_feedback) {
                outcome.changed = true;
            }
        },
    );

    setting_row(
        ui,
        row_w,
        196.0,
        "Subtitle size",
        "Text scale for subtitle overlays",
        |ui| {
            let options = [(0.85_f32, "Small"), (1.0, "Normal"), (1.25, "Large")];
            if segmented_chips(ui, "sub_size", &options, &mut settings.subtitle_size) {
                outcome.changed = true;
            }
        },
    );
}

fn render_shortcuts_tab(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    row_w: f32,
    settings: &mut AppSettings,
    interactive: bool,
    outcome: &mut SettingsModalOutcome,
) {
    let capture_id = Id::new(SHORTCUT_CAPTURE_ID);
    let mut capturing = ctx
        .data(|d| d.get_temp::<Option<ShortcutAction>>(capture_id))
        .flatten();

    if interactive {
        if let Some(target_action) = capturing {
            let captured = ctx.input(|i| {
                if i.key_pressed(egui::Key::Escape) {
                    return Some(Err(()));
                }
                for ev in &i.events {
                    if let egui::Event::Key {
                        key,
                        pressed: true,
                        repeat: false,
                        modifiers,
                        ..
                    } = ev
                    {
                        if key_to_name(*key).is_some() {
                            if let Some(encoded) = encode_shortcut(*modifiers, *key) {
                                return Some(Ok(encoded));
                            }
                        }
                    }
                }
                None
            });
            match captured {
                Some(Ok(binding)) => {
                    settings.shortcuts.assign(target_action, binding);
                    outcome.changed = true;
                    capturing = None;
                    ctx.data_mut(|d| d.insert_temp::<Option<ShortcutAction>>(capture_id, None));
                }
                Some(Err(())) => {
                    capturing = None;
                    ctx.data_mut(|d| d.insert_temp::<Option<ShortcutAction>>(capture_id, None));
                }
                None => {}
            }
        }
    }

    for action in ShortcutAction::ALL {
        let is_capturing = capturing == Some(action);
        let binding = settings.shortcuts.get(action).to_owned();
        let display = if is_capturing {
            "Press key...".to_owned()
        } else {
            format_shortcut_display(&binding)
        };
        let is_unbound = !is_capturing && binding.is_empty();
        let is_modified = binding != action.default_binding();

        setting_row(
            ui,
            row_w,
            132.0,
            action.label(),
            action.subtitle(),
            |ui| {
                let (rect, resp) =
                    ui.allocate_exact_size(Vec2::new(118.0, 26.0), Sense::click());
                let hov = ui.ctx().animate_bool_with_time(
                    Id::new(("sc_btn_h", action)),
                    resp.hovered(),
                    0.12,
                );
                let act_t = ui.ctx().animate_bool_with_time(
                    Id::new(("sc_btn_a", action)),
                    is_capturing,
                    0.12,
                );
                let p = ui.painter();
                let idle_bg = Color32::from_rgba_unmultiplied(
                    255,
                    255,
                    255,
                    (if is_modified { 24.0 } else { 14.0 } + hov * 18.0) as u8,
                );
                let cap_bg = Color32::from_rgba_unmultiplied(
                    ACCENT_ORANGE.r(),
                    ACCENT_ORANGE.g(),
                    ACCENT_ORANGE.b(),
                    52,
                );
                p.rect_filled(
                    rect,
                    CornerRadius::same(13),
                    lerp_color(idle_bg, cap_bg, act_t),
                );
                let stroke_col = if is_capturing {
                    Color32::from_rgba_unmultiplied(ACCENT_GLOW.r(), ACCENT_GLOW.g(), ACCENT_GLOW.b(), 190)
                } else if is_modified {
                    Color32::from_rgba_unmultiplied(ACCENT_GLOW.r(), ACCENT_GLOW.g(), ACCENT_GLOW.b(), 95)
                } else {
                    Color32::from_rgba_unmultiplied(255, 255, 255, (38.0 + hov * 24.0) as u8)
                };
                p.rect_stroke(
                    rect,
                    CornerRadius::same(13),
                    Stroke::new(1.0_f32, stroke_col),
                    StrokeKind::Inside,
                );
                let text_col = if is_capturing {
                    ACCENT_GLOW
                } else if is_unbound {
                    Color32::from_rgb(154, 156, 168)
                } else {
                    lerp_color(TEXT_PRIMARY, ACCENT_ICE, hov)
                };
                paint_ink_centered_text(
                    p,
                    rect,
                    egui::Align2::CENTER_CENTER,
                    display,
                    if is_capturing {
                        font_semibold(11.5)
                    } else {
                        font_medium(12.0)
                    },
                    text_col,
                );

                let resp = resp.on_hover_text(if is_capturing {
                    "Press any key combo • Esc to cancel"
                } else {
                    "Click to rebind • Right-click to reset"
                });
                if interactive && resp.clicked() {
                    let next = if is_capturing { None } else { Some(action) };
                    capturing = next;
                    ctx.data_mut(|d| d.insert_temp::<Option<ShortcutAction>>(capture_id, next));
                } else if interactive && resp.secondary_clicked() {
                    settings.shortcuts.reset_action(action);
                    if is_capturing {
                        capturing = None;
                        ctx.data_mut(|d| {
                            d.insert_temp::<Option<ShortcutAction>>(capture_id, None)
                        });
                    }
                    outcome.changed = true;
                }
            },
        );
    }
}

fn render_credits_tab(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    row_w: f32,
    logo_texture: Option<&egui::TextureHandle>,
    update_state: &UpdateState,
    outcome: &mut SettingsModalOutcome,
) {
    glass_subcard(ui, row_w, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 14.0;
            if let Some(logo) = logo_texture {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(48.0), Sense::hover());
                ui.put(
                    r,
                    egui::Image::new(egui::load::SizedTexture::new(logo.id(), r.size())),
                );
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        egui::RichText::new("Kino")
                            .font(font_semibold(18.0))
                            .color(ACCENT_ICE),
                    );
                    egui::Frame::NONE
                        .fill(Color32::from_rgba_unmultiplied(242, 98, 42, 42))
                        .stroke(Stroke::new(
                            1.0_f32,
                            Color32::from_rgba_unmultiplied(255, 134, 78, 90),
                        ))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::symmetric(8, 2))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(format!("v{}", env!("CARGO_PKG_VERSION")))
                                    .font(font_medium(11.5))
                                    .color(ACCENT_GLOW),
                            );
                        });
                });
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("Desktop media player in Rust with universal FFmpeg decoder")
                        .size(13.0)
                        .color(TEXT_SECONDARY),
                );
            });
        });
    });

    ui.add_space(10.0);

    render_updates_card(ui, ctx, row_w, update_state, outcome);

    ui.add_space(10.0);

    glass_subcard(ui, row_w, |ui| {
        credit_info_row(ui, "Author", "PacostaStich", None);
        ui.add_space(8.0);
        credit_info_row(
            ui,
            "GitHub",
            "github.com/PacostaStich/kino",
            Some((ctx, "https://github.com/PacostaStich/kino")),
        );
        ui.add_space(8.0);
        credit_license_row(ui, "License", "MIT License  •", "2026 PacostaStich");
    });

    ui.add_space(10.0);

    glass_subcard(ui, row_w, |ui| {
        ui.label(
            egui::RichText::new("Stack & License")
                .font(font_medium(13.0))
                .color(ACCENT_ICE),
        );
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(
                "Built with Rust, eframe / egui, cpal, rfd, serde and FFmpeg.\n\
                 Released under the MIT License: free to use, modify and redistribute \
                 while keeping the copyright notice.",
            )
            .size(12.5)
            .color(TEXT_SECONDARY),
        );
        ui.add_space(8.0);
        ui.label(
            egui::RichText::new(
                "Keyboard shortcuts can be customized anytime in the Shortcuts tab.",
            )
            .size(12.0)
            .color(TEXT_SECONDARY),
        );
    });
}

fn render_updates_card(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    row_w: f32,
    update_state: &UpdateState,
    outcome: &mut SettingsModalOutcome,
) {
    glass_subcard(ui, row_w, |ui| {
        let (subtitle, subtitle_color) = match update_state {
            UpdateState::Idle => (
                "Check GitHub for a newer version of Kino".to_owned(),
                TEXT_SECONDARY,
            ),
            UpdateState::Checking => ("Checking GitHub releases...".to_owned(), TEXT_SECONDARY),
            UpdateState::UpToDate => ("You're on the latest version".to_owned(), TEXT_SECONDARY),
            UpdateState::Available(info) => (
                format!("Version v{} is available", info.version),
                ACCENT_GLOW,
            ),
            UpdateState::Downloading {
                version,
                downloaded,
                total,
            } => {
                let dl_mb = *downloaded as f64 / (1024.0 * 1024.0);
                let text = if *total > 0 {
                    let tot_mb = *total as f64 / (1024.0 * 1024.0);
                    let pct = ((*downloaded as f64 / *total as f64) * 100.0).clamp(0.0, 100.0);
                    format!("Downloading v{version} — {dl_mb:.1} / {tot_mb:.1} MB ({pct:.0}%)")
                } else {
                    format!("Downloading v{version} — {dl_mb:.1} MB")
                };
                (text, ACCENT_ICE)
            }
            UpdateState::Launching { version } => (
                format!("Launching Kino v{version} installer..."),
                ACCENT_GLOW,
            ),
            UpdateState::Error(msg) => (msg.clone(), Color32::from_rgb(244, 132, 140)),
        };

        ui.horizontal(|ui| {
            let btn_w = 148.0;
            let text_w = (ui.available_width() - btn_w - 12.0).max(120.0);
            ui.allocate_ui_with_layout(
                Vec2::new(text_w, 38.0),
                Layout::top_down(Align::Min),
                |ui| {
                    ui.label(
                        egui::RichText::new("Updates")
                            .font(font_medium(14.5))
                            .color(ACCENT_ICE),
                    );
                    ui.label(
                        egui::RichText::new(subtitle)
                            .size(12.5)
                            .color(subtitle_color),
                    );
                },
            );

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| match update_state {
                UpdateState::Idle => {
                    if subtle_pill_button(ui, "upd_check", "Check for updates").clicked() {
                        outcome.update_action = UpdateAction::Check;
                    }
                }
                UpdateState::Checking => {
                    let _ = subtle_pill_button(ui, "upd_checking", "Checking...");
                }
                UpdateState::UpToDate => {
                    if subtle_pill_button(ui, "upd_recheck", "Check again").clicked() {
                        outcome.update_action = UpdateAction::Check;
                    }
                }
                UpdateState::Available(info) => {
                    if info.installer_url.is_some() {
                        if accent_pill_button(ui, "upd_install", "Update now").clicked() {
                            outcome.update_action = UpdateAction::Install;
                        }
                    } else if accent_pill_button(ui, "upd_open_release", "Open release").clicked() {
                        ctx.open_url(egui::OpenUrl::new_tab(&info.release_url));
                    }
                }
                UpdateState::Downloading { .. } => {
                    let _ = subtle_pill_button(ui, "upd_dl_busy", "Downloading...");
                }
                UpdateState::Launching { .. } => {
                    let _ = subtle_pill_button(ui, "upd_launching", "Installing...");
                }
                UpdateState::Error(_) => {
                    if subtle_pill_button(ui, "upd_retry", "Retry").clicked() {
                        outcome.update_action = UpdateAction::Check;
                    }
                }
            });
        });

        if let UpdateState::Downloading {
            downloaded, total, ..
        } = update_state
        {
            ui.add_space(10.0);
            let bar_w = ui.available_width();
            let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 6.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(
                rect,
                CornerRadius::same(3),
                Color32::from_rgba_unmultiplied(255, 255, 255, 34),
            );
            let frac = if *total > 0 {
                (*downloaded as f32 / *total as f32).clamp(0.02, 1.0)
            } else {
                0.25
            };
            p.rect_filled(
                Rect::from_min_size(rect.min, Vec2::new(rect.width() * frac, rect.height())),
                CornerRadius::same(3),
                ACCENT_ORANGE,
            );
        }
    });
}

fn glass_subcard(ui: &mut egui::Ui, outer_w: f32, add_contents: impl FnOnce(&mut egui::Ui)) {
    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(16, 18, 26, 110))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, 32),
        ))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width((outer_w - 32.0).max(160.0));
            add_contents(ui);
        });
}

fn credit_license_row(ui: &mut egui::Ui, label: &str, prefix: &str, suffix: &str) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .font(font_medium(13.0))
                .color(TEXT_SECONDARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui.label(
                egui::RichText::new(suffix)
                    .font(font_medium(13.0))
                    .color(TEXT_PRIMARY),
            );
            let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(11.5), Sense::hover());
            draw_copyright_icon(ui.painter(), icon_rect.center(), 5.0, TEXT_PRIMARY);
            ui.add_space(1.0);
            ui.label(
                egui::RichText::new(prefix)
                    .font(font_medium(13.0))
                    .color(TEXT_PRIMARY),
            );
        });
    });
}

fn draw_copyright_icon(painter: &egui::Painter, center: Pos2, radius: f32, color: Color32) {
    painter.circle_stroke(center, radius, Stroke::new(1.1_f32, color));
    let inner_r = radius * 0.52;
    let steps = 16;
    let start_angle = 0.72_f32;
    let end_angle = std::f32::consts::TAU - 0.72_f32;
    let pts: Vec<Pos2> = (0..=steps)
        .map(|i| {
            let t = i as f32 / steps as f32;
            let a = lerp(start_angle, end_angle, t);
            Pos2::new(center.x + a.cos() * inner_r, center.y + a.sin() * inner_r)
        })
        .collect();
    painter.add(egui::Shape::line(pts, Stroke::new(1.15_f32, color)));
}

fn credit_info_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    link: Option<(&egui::Context, &str)>,
) {
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(label)
                .font(font_medium(13.0))
                .color(TEXT_SECONDARY),
        );
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if let Some((ctx, url)) = link {
                let resp = ui.add(
                    egui::Label::new(
                        egui::RichText::new(value)
                            .font(font_medium(13.0))
                            .color(ACCENT_GLOW)
                            .underline(),
                    )
                    .sense(Sense::click()),
                );
                if resp.hovered() {
                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                if resp.on_hover_text(url).clicked() {
                    ctx.open_url(egui::OpenUrl::new_tab(url));
                }
            } else {
                ui.label(
                    egui::RichText::new(value)
                        .font(font_medium(13.0))
                        .color(TEXT_PRIMARY),
                );
            }
        });
    });
}

fn setting_row(
    ui: &mut egui::Ui,
    outer_w: f32,
    control_w: f32,
    title: &str,
    subtitle: &str,
    control: impl FnOnce(&mut egui::Ui),
) {
    let inner_w = (outer_w - 28.0).max(160.0);
    let text_w = (inner_w - control_w - 12.0).max(120.0);

    egui::Frame::NONE
        .fill(Color32::from_rgba_unmultiplied(16, 18, 26, 110))
        .stroke(Stroke::new(
            1.0_f32,
            Color32::from_rgba_unmultiplied(255, 255, 255, 32),
        ))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(egui::Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                let title_galley = ui.painter().layout(
                    title.to_owned(),
                    font_medium(14.5),
                    ACCENT_ICE,
                    text_w,
                );
                let sub_galley = ui.painter().layout(
                    subtitle.to_owned(),
                    egui::FontId::proportional(12.5),
                    TEXT_SECONDARY,
                    text_w,
                );
                let text_gap = 2.0;
                let title_h = title_galley.size().y;
                let text_h = title_h + text_gap + sub_galley.size().y;
                let content_h = text_h.max(28.0);
                let (text_rect, _) =
                    ui.allocate_exact_size(Vec2::new(text_w, content_h), Sense::hover());
                let ppp = ui.ctx().pixels_per_point();
                let start_y = ((text_rect.center().y - text_h * 0.5) * ppp).round() / ppp;
                let sub_y = ((start_y + title_h + text_gap) * ppp).round() / ppp;
                let left_x = (text_rect.left() * ppp).round() / ppp;
                ui.painter()
                    .galley(Pos2::new(left_x, start_y), title_galley, ACCENT_ICE);
                ui.painter()
                    .galley(Pos2::new(left_x, sub_y), sub_galley, TEXT_SECONDARY);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    control(ui);
                });
            });
        });
    ui.add_space(8.0);
}

fn glass_toggle(ui: &mut egui::Ui, id_salt: &str, value: &mut bool) -> bool {
    let id = Id::new(id_salt);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(42.0, 24.0), Sense::click());
    let mut changed = false;
    if resp.clicked() {
        *value = !*value;
        changed = true;
    }
    let t = ui.ctx().animate_bool_with_time(id, *value, 0.14);
    let p = ui.painter();

    let track_col = Color32::from_rgba_unmultiplied(
        lerp(255.0, ACCENT_ORANGE.r() as f32, t) as u8,
        lerp(255.0, ACCENT_ORANGE.g() as f32, t) as u8,
        lerp(255.0, ACCENT_ORANGE.b() as f32, t) as u8,
        lerp(34.0, 230.0, t) as u8,
    );
    p.rect_filled(rect, CornerRadius::same(12), track_col);
    p.rect_stroke(
        rect,
        CornerRadius::same(12),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 42)),
        StrokeKind::Inside,
    );

    let knob_x = lerp(rect.left() + 12.0, rect.right() - 12.0, t);
    p.circle_filled(Pos2::new(knob_x, rect.center().y), 8.5, ACCENT_ICE);
    changed
}

fn slider_with_percent(ui: &mut egui::Ui, id_salt: &str, slider_w: f32, value: &mut f32) -> bool {
    let mut changed = false;
    let total_w = slider_w + 8.0 + 38.0;
    ui.allocate_ui_with_layout(
        Vec2::new(total_w, 22.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            changed = glass_slider(ui, id_salt, slider_w, value);
            let pct = (*value * 100.0).round() as u32;
            let (lbl_rect, _) = ui.allocate_exact_size(Vec2::new(38.0, 22.0), Sense::hover());
            paint_ink_centered_text(
                ui.painter(),
                lbl_rect,
                egui::Align2::RIGHT_CENTER,
                format!("{pct}%"),
                font_medium(12.5),
                TEXT_PRIMARY,
            );
        },
    );
    changed
}

fn glass_slider(ui: &mut egui::Ui, id_salt: &str, width: f32, value: &mut f32) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 22.0), Sense::click_and_drag());
    let pad = 7.0;
    let track_left = rect.left() + pad;
    let track_right = rect.right() - pad;
    let track_w = (track_right - track_left).max(1.0);
    let mut changed = false;
    if resp.dragged() || resp.clicked() {
        if let Some(pos) = resp.interact_pointer_pos() {
            let new_val = ((pos.x - track_left) / track_w).clamp(0.0, 1.0);
            if (new_val - *value).abs() > 0.002 {
                *value = new_val;
                changed = true;
            }
        }
    }

    let active_t = ui.ctx().animate_bool_with_time(
        Id::new(id_salt),
        resp.hovered() || resp.dragged(),
        0.12,
    );
    let anim_val = ui.ctx().animate_value_with_time(
        Id::new((id_salt, "pos")),
        value.clamp(0.0, 1.0),
        if resp.dragged() { 0.0 } else { 0.16 },
    );
    let cy = rect.center().y;
    let track_rect = Rect::from_min_max(
        Pos2::new(track_left, cy - 2.5),
        Pos2::new(track_right, cy + 2.5),
    );
    let p = ui.painter();
    p.rect_filled(
        track_rect,
        CornerRadius::same(3),
        Color32::from_rgba_unmultiplied(255, 255, 255, 36),
    );
    let fill_w = track_rect.width() * anim_val;
    if fill_w > 0.5 {
        p.rect_filled(
            Rect::from_min_size(track_rect.min, Vec2::new(fill_w, 5.0)),
            CornerRadius::same(3),
            ACCENT_ORANGE,
        );
    }
    let knob = Pos2::new(track_rect.left() + fill_w, cy);
    p.circle_filled(knob, lerp(6.0, 7.5, active_t), ACCENT_ICE);
    changed
}

fn segmented_chips<T: Copy + PartialEq>(
    ui: &mut egui::Ui,
    id_salt: &str,
    options: &[(T, &str)],
    current: &mut T,
) -> bool {
    let mut changed = false;
    let measure_font = font_semibold(12.0);
    let max_label_w = options
        .iter()
        .map(|(_, label)| {
            ui.painter()
                .layout_no_wrap((*label).to_owned(), measure_font.clone(), TEXT_PRIMARY)
                .size()
                .x
        })
        .fold(0.0_f32, f32::max);
    let chip_w = (max_label_w + 18.0).max(42.0);
    let total_w = (options.len() as f32) * chip_w + ((options.len().saturating_sub(1)) as f32) * 4.0;
    ui.allocate_ui_with_layout(
        Vec2::new(total_w, 24.0),
        Layout::left_to_right(Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            for (idx, (val, label)) in options.iter().enumerate() {
                let selected = *current == *val;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(chip_w, 24.0), Sense::click());
                let chip_id = Id::new((id_salt, idx));
                let sel_t = ui
                    .ctx()
                    .animate_bool_with_time(chip_id.with("sel"), selected, 0.16);
                let hov_t = ui
                    .ctx()
                    .animate_bool_with_time(chip_id.with("hov"), resp.hovered(), 0.14);
                let p = ui.painter();
                let idle_bg =
                    Color32::from_rgba_unmultiplied(255, 255, 255, (14.0 + hov_t * 16.0) as u8);
                let bg = lerp_color(idle_bg, ACCENT_ICE, sel_t);
                p.rect_filled(rect, CornerRadius::same(12), bg);
                let idle_txt = lerp_color(TEXT_SECONDARY, ACCENT_ICE, hov_t);
                let txt_col = lerp_color(idle_txt, BG_CINEMA, sel_t);
                paint_ink_centered_text(
                    p,
                    rect,
                    egui::Align2::CENTER_CENTER,
                    (*label).to_owned(),
                    if sel_t > 0.5 {
                        font_semibold(12.0)
                    } else {
                        font_medium(12.0)
                    },
                    txt_col,
                );
                if resp.clicked() && !selected {
                    *current = *val;
                    changed = true;
                }
            }
        },
    );
    changed
}

fn paint_vertical_fade(painter: &egui::Painter, rect: Rect, top: Color32, bottom: Color32) {
    let mut mesh = egui::Mesh::default();
    mesh.colored_vertex(rect.left_top(), top);
    mesh.colored_vertex(rect.right_top(), top);
    mesh.colored_vertex(rect.right_bottom(), bottom);
    mesh.colored_vertex(rect.left_bottom(), bottom);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    painter.add(egui::Shape::mesh(mesh));
}

fn accent_pill_button(ui: &mut egui::Ui, id_salt: &str, label: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(146.0, 28.0), Sense::click());
    let hov = ui
        .ctx()
        .animate_bool_with_time(Id::new(id_salt), resp.hovered(), 0.12);
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(14),
        lerp_color(ACCENT_ORANGE, ACCENT_GLOW, hov),
    );
    p.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 72)),
        StrokeKind::Inside,
    );
    paint_ink_centered_text(
        p,
        rect,
        egui::Align2::CENTER_CENTER,
        label.to_owned(),
        font_semibold(12.5),
        ACCENT_ICE,
    );
    resp
}

fn subtle_pill_button(ui: &mut egui::Ui, id_salt: &str, label: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(146.0, 28.0), Sense::click());
    let hov = ui
        .ctx()
        .animate_bool_with_time(Id::new(id_salt), resp.hovered(), 0.12);
    let p = ui.painter();
    p.rect_filled(
        rect,
        CornerRadius::same(14),
        Color32::from_rgba_unmultiplied(255, 255, 255, (22.0 + hov * 22.0) as u8),
    );
    p.rect_stroke(
        rect,
        CornerRadius::same(14),
        Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 46)),
        StrokeKind::Inside,
    );
    paint_ink_centered_text(
        p,
        rect,
        egui::Align2::CENTER_CENTER,
        label.to_owned(),
        font_medium(12.5),
        lerp_color(TEXT_PRIMARY, ACCENT_ICE, hov),
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spring_converges_to_target() {
        let mut pos = 0.0;
        let mut vel = 0.0;
        let mut active = true;
        for _ in 0..120 {
            active = step_spring(&mut pos, &mut vel, 2.0, 380.0, 34.0, 1.0 / 60.0);
            if !active {
                break;
            }
        }
        assert!(!active);
        assert_eq!(pos, 2.0);
        assert_eq!(vel, 0.0);
    }

    #[test]
    fn pointer_to_tab_idx_clamps_edges() {
        assert_eq!(pointer_x_to_tab_idx(-50.0, 10.0, 100.0, 3), 0);
        assert_eq!(pointer_x_to_tab_idx(15.0, 10.0, 100.0, 3), 0);
        assert_eq!(pointer_x_to_tab_idx(150.0, 10.0, 100.0, 3), 1);
        assert_eq!(pointer_x_to_tab_idx(260.0, 10.0, 100.0, 3), 2);
        assert_eq!(pointer_x_to_tab_idx(999.0, 10.0, 100.0, 3), 2);
    }

    #[test]
    fn rubber_band_softly_clamps_bounds() {
        assert_eq!(rubber_band_clamp(1.25, 0.0, 2.0), 1.25);
        assert!(rubber_band_clamp(-1.0, 0.0, 2.0) < 0.0);
        assert!(rubber_band_clamp(-1.0, 0.0, 2.0) >= -0.03);
        assert!(rubber_band_clamp(3.5, 0.0, 2.0) > 2.0);
        assert!(rubber_band_clamp(3.5, 0.0, 2.0) <= 2.03);
    }
}
