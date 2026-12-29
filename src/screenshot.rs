use std::path::{Path, PathBuf};

/// Frame RGBA catturato dal framebuffer OpenGL offscreen (origine in basso a sinistra).
pub struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba_bottom_up: Vec<u8>,
}

/// Esito del salvataggio di uno screenshot pulito su disco.
#[derive(Debug, Clone)]
pub struct ScreenshotResult {
    pub path: PathBuf,
}

/// Calcola le dimensioni finali dello screenshot mantenendo la risoluzione nativa del frame
/// e correggendo l'eventuale aspect ratio anamorfico (`display_aspect`), nel rispetto di `max_side`.
pub fn compute_screenshot_dimensions(
    frame_w: u32,
    frame_h: u32,
    display_aspect: Option<f64>,
    max_side: Option<u32>,
) -> (u32, u32) {
    let mut w = frame_w.max(1);
    let mut h = frame_h.max(1);

    if let Some(dar) = display_aspect {
        if dar.is_finite() && dar > 0.05 && dar < 20.0 {
            let native_ar = (w as f64) / (h as f64);
            if ((dar - native_ar) / native_ar).abs() > 0.01 {
                if dar > native_ar {
                    w = ((h as f64) * dar).round().max(1.0) as u32;
                } else {
                    h = ((w as f64) / dar).round().max(1.0) as u32;
                }
            }
        }
    }

    if let Some(limit) = max_side.filter(|&l| l >= 64) {
        let max_dim = w.max(h);
        if max_dim > limit {
            let scale = (limit as f64) / (max_dim as f64);
            w = ((w as f64) * scale).round().clamp(1.0, limit as f64) as u32;
            h = ((h as f64) * scale).round().clamp(1.0, limit as f64) as u32;
        }
    }

    (w, h)
}

#[cfg(target_os = "windows")]
fn system_pictures_dir() -> Option<PathBuf> {
    use core::ffi::c_void;
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    // FOLDERID_Pictures: {33E28130-4E1E-4676-835A-98395C3BC3BB}
    const FOLDERID_PICTURES: Guid = Guid {
        data1: 0x33E2_8130,
        data2: 0x4E1E,
        data3: 0x4676,
        data4: [0x83, 0x5A, 0x98, 0x39, 0x5C, 0x3B, 0xC3, 0xBB],
    };

    #[link(name = "shell32")]
    extern "system" {
        fn SHGetKnownFolderPath(
            rfid: *const Guid,
            dw_flags: u32,
            h_token: *mut c_void,
            ppsz_path: *mut *mut u16,
        ) -> i32;
    }

    #[link(name = "ole32")]
    extern "system" {
        fn CoTaskMemFree(pv: *mut c_void);
    }

    unsafe {
        let mut raw_ptr: *mut u16 = std::ptr::null_mut();
        let hr = SHGetKnownFolderPath(
            &FOLDERID_PICTURES,
            0,
            std::ptr::null_mut(),
            &mut raw_ptr,
        );
        if hr == 0 && !raw_ptr.is_null() {
            let mut len = 0usize;
            while *raw_ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(raw_ptr, len);
            let path = PathBuf::from(OsString::from_wide(slice));
            CoTaskMemFree(raw_ptr.cast());
            if !path.as_os_str().is_empty() {
                return Some(path);
            }
        }
    }

    std::env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join("Pictures"))
}

#[cfg(target_os = "macos")]
fn system_pictures_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(|home| PathBuf::from(home).join("Pictures"))
}

#[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
fn system_pictures_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("XDG_PICTURES_DIR") {
        let p = PathBuf::from(dir);
        if !p.as_os_str().is_empty() {
            return Some(p);
        }
    }
    let home = std::env::var_os("HOME").map(PathBuf::from)?;
    let user_dirs = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join(".config"))
        .join("user-dirs.dirs");
    if let Ok(content) = std::fs::read_to_string(user_dirs) {
        for line in content.lines() {
            let trimmed = line.trim();
            if let Some(val) = trimmed.strip_prefix("XDG_PICTURES_DIR=") {
                let unquoted = val.trim().trim_matches('"');
                if let Some(rel) = unquoted.strip_prefix("$HOME/") {
                    return Some(home.join(rel));
                }
                if !unquoted.is_empty() {
                    return Some(PathBuf::from(unquoted));
                }
            }
        }
    }
    Some(home.join("Pictures"))
}

/// Restituisce la cartella predefinita in cui salvare gli screenshot di Kino (`Pictures/Kino`).
pub fn screenshots_dir(media_path: Option<&Path>) -> PathBuf {
    if let Some(pic_dir) = system_pictures_dir() {
        return pic_dir.join("Kino");
    }
    if let Some(parent) = media_path.and_then(|p| p.parent()) {
        if !parent.as_os_str().is_empty() {
            return parent.to_path_buf();
        }
    }
    std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))
}

fn sanitize_filename_stem(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len().min(64));
    for ch in raw.chars() {
        if out.chars().count() >= 64 {
            break;
        }
        let invalid = matches!(
            ch,
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) || ch.is_control();
        if invalid {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    let trimmed = out.trim().trim_matches('.').trim();
    if trimmed.is_empty() {
        "kino".to_owned()
    } else {
        trimmed.to_owned()
    }
}

fn format_timestamp_for_filename(pts_secs: f64) -> String {
    let total_ms = (pts_secs.max(0.0) * 1000.0).round() as u64;
    let ms = total_ms % 1000;
    let total_s = total_ms / 1000;
    let hours = total_s / 3600;
    let mins = (total_s % 3600) / 60;
    let secs = total_s % 60;
    format!("{hours:02}-{mins:02}-{secs:02}.{ms:03}")
}

/// Costruisce un percorso univoco `<dir>/<stem>_<HH-MM-SS.mmm>.png` senza sovrascrivere file esistenti.
pub fn build_screenshot_path(dir: &Path, media_path: Option<&Path>, pts_secs: f64) -> PathBuf {
    let stem = media_path
        .and_then(|p| p.file_stem())
        .and_then(|s| s.to_str())
        .map(sanitize_filename_stem)
        .unwrap_or_else(|| "kino".to_owned());
    let ts = format_timestamp_for_filename(pts_secs);
    let base = format!("{stem}_{ts}");
    let first = dir.join(format!("{base}.png"));
    if !first.exists() {
        return first;
    }
    for idx in 2..=9999u32 {
        let candidate = dir.join(format!("{base}_{idx}.png"));
        if !candidate.exists() {
            return candidate;
        }
    }
    dir.join(format!("{base}_{}.png", std::process::id()))
}

/// Converte un buffer RGBA bottom-up (da `glReadPixels`) in RGB8 top-down pronto per il PNG.
pub fn rgba_bottom_up_to_rgb_top_down(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let w = width as usize;
    let h = height as usize;
    let expected = w.checked_mul(h)?.checked_mul(4)?;
    if w == 0 || h == 0 || rgba.len() < expected {
        return None;
    }
    let row_rgba_bytes = w * 4;
    let mut rgb = Vec::with_capacity(w * h * 3);
    for y in (0..h).rev() {
        let row = &rgba[y * row_rgba_bytes..(y + 1) * row_rgba_bytes];
        for px in row.chunks_exact(4) {
            rgb.push(px[0]);
            rgb.push(px[1]);
            rgb.push(px[2]);
        }
    }
    Some(rgb)
}

/// Codifica e salva il frame catturato come PNG opaco senza perdita.
pub fn save_screenshot_png(
    frame: CapturedFrame,
    path: PathBuf,
) -> Result<ScreenshotResult, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("Failed to create screenshots folder: {e}"))?;
    }
    let rgb = rgba_bottom_up_to_rgb_top_down(frame.width, frame.height, &frame.rgba_bottom_up)
        .ok_or_else(|| "Invalid captured frame buffer.".to_owned())?;
    image::save_buffer_with_format(
        &path,
        &rgb,
        frame.width,
        frame.height,
        image::ColorType::Rgb8,
        image::ImageFormat::Png,
    )
    .map_err(|e| format!("Failed to save PNG: {e}"))?;
    Ok(ScreenshotResult { path })
}

/// Formatta il nome file dello screenshot per il toast OSD troncando i nomi molto lunghi.
pub fn short_filename_for_osd(path: &Path, max_chars: usize) -> String {
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("screenshot.png");
    let count = name.chars().count();
    if count <= max_chars || max_chars < 10 {
        return name.to_owned();
    }
    let keep_tail = 10usize;
    let keep_head = max_chars.saturating_sub(keep_tail + 1);
    let head: String = name.chars().take(keep_head).collect();
    let tail: String = name.chars().skip(count - keep_tail).collect();
    format!("{head}…{tail}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_native_and_anamorphic_screenshot_dimensions() {
        assert_eq!(
            compute_screenshot_dimensions(1920, 1080, Some(16.0 / 9.0), None),
            (1920, 1080)
        );
        assert_eq!(
            compute_screenshot_dimensions(1440, 1080, Some(16.0 / 9.0), None),
            (1920, 1080)
        );
        assert_eq!(
            compute_screenshot_dimensions(720, 480, Some(16.0 / 9.0), None),
            (853, 480)
        );
        assert_eq!(
            compute_screenshot_dimensions(3840, 2160, None, Some(2048)),
            (2048, 1152)
        );
    }

    #[test]
    fn flips_rgba_bottom_up_to_rgb_top_down_and_saves_png() {
        // 2x2 image: bottom row (y=0 in GL) = red, green; top row (y=1 in GL) = blue, white
        let bottom_up = vec![
            255, 0, 0, 255, 0, 255, 0, 255, // GL bottom row -> PNG bottom row
            0, 0, 255, 255, 255, 255, 255, 255, // GL top row -> PNG top row
        ];
        let rgb = rgba_bottom_up_to_rgb_top_down(2, 2, &bottom_up).expect("flip");
        assert_eq!(
            rgb,
            vec![
                0, 0, 255, 255, 255, 255, // PNG row 0: blue, white
                255, 0, 0, 0, 255, 0, // PNG row 1: red, green
            ]
        );

        let dir = std::env::temp_dir().join(format!("kino_shot_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let p1 = build_screenshot_path(&dir, Some(Path::new("My:Movie?.mkv")), 65.125);
        assert_eq!(
            p1.file_name().and_then(|s| s.to_str()),
            Some("My_Movie__00-01-05.125.png")
        );

        let res = save_screenshot_png(
            CapturedFrame {
                width: 2,
                height: 2,
                rgba_bottom_up: bottom_up,
            },
            p1.clone(),
        )
        .expect("save png");
        assert!(res.path.is_file());
        let decoded = image::open(&res.path).expect("reopen saved png").to_rgb8();
        assert_eq!(decoded.dimensions(), (2, 2));
        assert_eq!(decoded.get_pixel(0, 0).0, [0, 0, 255]);
        assert_eq!(decoded.get_pixel(1, 0).0, [255, 255, 255]);
        assert_eq!(decoded.get_pixel(0, 1).0, [255, 0, 0]);
        assert_eq!(decoded.get_pixel(1, 1).0, [0, 255, 0]);

        // Second path on same timestamp must not overwrite p1
        let p2 = build_screenshot_path(&dir, Some(Path::new("My:Movie?.mkv")), 65.125);
        assert_eq!(
            p2.file_name().and_then(|s| s.to_str()),
            Some("My_Movie__00-01-05.125_2.png")
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
