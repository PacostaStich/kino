#[cfg(test)]
use serde::Deserialize;
#[cfg(test)]
use std::collections::HashMap;
#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;
#[cfg(test)]
use std::process::Command;

pub const DEFAULT_AMBIENT_PALETTE: [[f32; 3]; 3] = [
    [242.0, 98.0, 42.0],
    [86.0, 82.0, 206.0],
    [46.0, 128.0, 198.0],
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MediaMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub year: Option<String>,
    pub genre: Option<String>,
    pub track: Option<String>,
}

impl MediaMetadata {
    pub fn display_artist(&self) -> Option<&str> {
        self.artist.as_deref().or(self.album_artist.as_deref())
    }

    pub fn normalize_year(raw: &str) -> Option<String> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        let mut chars = trimmed.chars();
        let first_four: String = chars.by_ref().take(4).collect();
        if first_four.len() == 4 && first_four.chars().all(|c| c.is_ascii_digit()) {
            Some(first_four)
        } else {
            Some(trimmed.to_string())
        }
    }
}

#[derive(Debug, Clone)]
pub struct CoverArt {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub palette: [[f32; 3]; 3],
}

impl CoverArt {
    pub fn from_rgba(width: u32, height: u32, rgba: Vec<u8>) -> Option<Self> {
        if width == 0 || height == 0 {
            return None;
        }
        let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
        if rgba.len() != expected {
            return None;
        }
        let palette = extract_cover_palette(&rgba, width, height);
        Some(Self {
            width,
            height,
            rgba,
            palette,
        })
    }
}

fn rgb_to_hsv(r: f32, g: f32, b: f32) -> (f32, f32, f32) {
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let delta = max - min;
    let v = max;
    let s = if max > 1e-5 { delta / max } else { 0.0 };
    let h = if delta <= 1e-5 {
        0.0
    } else if (max - r).abs() < 1e-5 {
        60.0 * (((g - b) / delta).rem_euclid(6.0))
    } else if (max - g).abs() < 1e-5 {
        60.0 * (((b - r) / delta) + 2.0)
    } else {
        60.0 * (((r - g) / delta) + 4.0)
    };
    (h, s, v)
}

fn hsv_to_rgb(h: f32, s: f32, v: f32) -> [f32; 3] {
    let c = v * s;
    let x = c * (1.0 - ((h / 60.0).rem_euclid(2.0) - 1.0).abs());
    let m = v - c;
    let (r, g, b) = match (h / 60.0).floor() as i32 {
        0 => (c, x, 0.0),
        1 => (x, c, 0.0),
        2 => (0.0, c, x),
        3 => (0.0, x, c),
        4 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    [(r + m) * 255.0, (g + m) * 255.0, (b + m) * 255.0]
}

fn normalize_ambient_color(rgb: [f32; 3]) -> [f32; 3] {
    let (h, s, v) = rgb_to_hsv(
        (rgb[0] / 255.0).clamp(0.0, 1.0),
        (rgb[1] / 255.0).clamp(0.0, 1.0),
        (rgb[2] / 255.0).clamp(0.0, 1.0),
    );
    hsv_to_rgb(h, s.clamp(0.45, 0.92), v.clamp(0.55, 0.92))
}

pub fn extract_cover_palette(rgba: &[u8], width: u32, height: u32) -> [[f32; 3]; 3] {
    if width == 0 || height == 0 {
        return DEFAULT_AMBIENT_PALETTE;
    }
    let expected = match (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
    {
        Some(n) if rgba.len() >= n => n,
        _ => return DEFAULT_AMBIENT_PALETTE,
    };
    let _ = expected;

    const BUCKETS: usize = 12;
    let mut weight_sum = [0.0f32; BUCKETS];
    let mut rgb_sum = [[0.0f32; 3]; BUCKETS];

    let total_px = (width as usize) * (height as usize);
    let step = ((total_px as f32) / 900.0).sqrt().ceil().max(1.0) as u32;

    let mut y = 0;
    while y < height {
        let mut x = 0;
        while x < width {
            let idx = ((y as usize) * (width as usize) + (x as usize)) * 4;
            let a = rgba[idx + 3];
            if a >= 128 {
                let r = rgba[idx] as f32 / 255.0;
                let g = rgba[idx + 1] as f32 / 255.0;
                let b = rgba[idx + 2] as f32 / 255.0;
                let (h, s, v) = rgb_to_hsv(r, g, b);
                if v >= 0.14 && s >= 0.16 {
                    let bucket = ((h / 30.0).floor() as usize) % BUCKETS;
                    let w = s * v * (0.6 + s * 1.4);
                    weight_sum[bucket] += w;
                    rgb_sum[bucket][0] += rgba[idx] as f32 * w;
                    rgb_sum[bucket][1] += rgba[idx + 1] as f32 * w;
                    rgb_sum[bucket][2] += rgba[idx + 2] as f32 * w;
                }
            }
            x += step;
        }
        y += step;
    }

    let mut order: Vec<usize> = (0..BUCKETS).filter(|&i| weight_sum[i] > 0.0).collect();
    if order.is_empty() {
        return DEFAULT_AMBIENT_PALETTE;
    }
    order.sort_by(|&a, &b| {
        weight_sum[b]
            .partial_cmp(&weight_sum[a])
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    let bucket_dist = |a: usize, b: usize| -> usize {
        let d = a.abs_diff(b);
        d.min(BUCKETS - d)
    };

    let mut picked: Vec<usize> = Vec::with_capacity(3);
    for &b in &order {
        if picked.iter().all(|&p| bucket_dist(p, b) >= 2) {
            picked.push(b);
            if picked.len() == 3 {
                break;
            }
        }
    }
    if picked.len() < 3 {
        for &b in &order {
            if !picked.contains(&b) {
                picked.push(b);
                if picked.len() == 3 {
                    break;
                }
            }
        }
    }

    let mut colors: Vec<[f32; 3]> = picked
        .into_iter()
        .map(|b| {
            let w = weight_sum[b].max(1e-5);
            normalize_ambient_color([
                rgb_sum[b][0] / w,
                rgb_sum[b][1] / w,
                rgb_sum[b][2] / w,
            ])
        })
        .collect();

    while colors.len() < 3 {
        let base = colors[0];
        let (h, s, v) = rgb_to_hsv(base[0] / 255.0, base[1] / 255.0, base[2] / 255.0);
        let shift = if colors.len() == 1 { 42.0 } else { -42.0 };
        colors.push(hsv_to_rgb(
            (h + shift).rem_euclid(360.0),
            (s * 0.9).clamp(0.45, 0.9),
            (v * 0.92).clamp(0.5, 0.9),
        ));
    }

    [colors[0], colors[1], colors[2]]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorSpace {
    #[default]
    Bt709,
    Bt601,
    Bt2020,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorPrimaries {
    #[default]
    Bt709,
    Bt601,
    Bt2020,
    DisplayP3,
}

impl ColorPrimaries {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bt709 => "BT.709",
            Self::Bt601 => "BT.601",
            Self::Bt2020 => "BT.2020",
            Self::DisplayP3 => "Display P3",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ColorTransfer {
    #[default]
    Sdr,
    Pq,
    Hlg,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HdrFormat {
    #[default]
    None,
    Hdr10,
    Hdr10Plus,
    Hlg,
    DolbyVision,
}

impl HdrFormat {
    pub fn is_hdr(self) -> bool {
        self != Self::None
    }

    pub fn badge_label(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Hdr10 => Some("HDR10"),
            Self::Hdr10Plus => Some("HDR10+"),
            Self::Hlg => Some("HLG"),
            Self::DolbyVision => Some("DV"),
        }
    }

    pub fn full_name(self) -> &'static str {
        match self {
            Self::None => "SDR",
            Self::Hdr10 => "HDR10 (PQ)",
            Self::Hdr10Plus => "HDR10+",
            Self::Hlg => "HLG",
            Self::DolbyVision => "Dolby Vision",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VideoColorInfo {
    pub colorspace: ColorSpace,
    pub primaries: ColorPrimaries,
    pub transfer: ColorTransfer,
    pub is_full_range: bool,
    pub is_10bit: bool,
    pub hdr_format: HdrFormat,
    pub bit_depth: u8,
    pub peak_nits: f32,
}

impl Default for VideoColorInfo {
    fn default() -> Self {
        Self {
            colorspace: ColorSpace::Bt709,
            primaries: ColorPrimaries::Bt709,
            transfer: ColorTransfer::Sdr,
            is_full_range: false,
            is_10bit: false,
            hdr_format: HdrFormat::None,
            bit_depth: 8,
            peak_nits: 203.0,
        }
    }
}

impl VideoColorInfo {
    pub fn is_hdr(&self) -> bool {
        self.transfer != ColorTransfer::Sdr || self.hdr_format.is_hdr()
    }

    pub fn hdr_detail_label(&self) -> String {
        if !self.is_hdr() {
            return format!("{} · {}-bit", self.primaries.label(), self.bit_depth);
        }
        let peak = if self.peak_nits > 203.0 {
            format!(" · {} nits", self.peak_nits.round() as u32)
        } else {
            String::new()
        };
        format!(
            "{} · {} · {}-bit{}",
            self.hdr_format.full_name(),
            self.primaries.label(),
            self.bit_depth,
            peak
        )
    }
}

#[derive(Debug, Clone)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub codec_name: String,
    /// Rapporto d'aspetto di visualizzazione dichiarato dal file (tiene conto dei pixel non quadrati).
    pub display_aspect: Option<f64>,
    /// Spazio colore, profondità in bit e metadati HDR rilevati dallo stream video.
    pub color_info: VideoColorInfo,
}

impl VideoInfo {
    pub fn is_hdr(&self) -> bool {
        self.color_info.is_hdr()
    }

    pub fn hdr_badge(&self) -> Option<&'static str> {
        self.color_info.hdr_format.badge_label().or_else(|| {
            match self.color_info.transfer {
                ColorTransfer::Pq => Some("HDR10"),
                ColorTransfer::Hlg => Some("HLG"),
                ColorTransfer::Sdr => None,
            }
        })
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Chapter {
    pub start_secs: f64,
    pub end_secs: f64,
    pub title: String,
}

#[derive(Debug, Clone)]
pub struct AudioInfo {
    pub codec_name: String,
    pub sample_rate: u32,
    pub channels: u16,
}

#[derive(Debug, Clone)]
pub struct SubtitleStreamInfo {
    pub subtitle_index: usize,
    pub codec_name: String,
    pub language: Option<String>,
    pub title: Option<String>,
    pub is_default: bool,
    pub is_bitmap: bool,
}

#[derive(Debug, Clone)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub duration_secs: Option<f64>,
    pub format_name: String,
    pub video: Option<VideoInfo>,
    pub audio: Option<AudioInfo>,
    pub subtitles: Vec<SubtitleStreamInfo>,
    pub metadata: MediaMetadata,
    pub cover_art: Option<CoverArt>,
    pub chapters: Vec<Chapter>,
}

impl MediaInfo {
    pub fn display_name(&self) -> String {
        self.path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("Unknown file")
            .to_string()
    }

    pub fn display_title(&self) -> String {
        self.metadata
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| self.display_name())
    }

    pub fn header_label(&self) -> String {
        let title = self
            .metadata
            .title
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let artist = self
            .metadata
            .display_artist()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        match (artist, title) {
            (Some(a), Some(t)) => format!("{a} — {t}"),
            (None, Some(t)) => t.to_string(),
            _ => self.display_name(),
        }
    }

    pub fn metadata_tooltip(&self) -> String {
        let mut lines = vec![self.display_name()];
        let m = &self.metadata;
        if let Some(v) = m.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Title: {v}"));
        }
        if let Some(v) = m.display_artist().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Artist: {v}"));
        }
        if let Some(v) = m.album.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Album: {v}"));
        }
        if let Some(v) = m.year.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Year: {v}"));
        }
        if let Some(v) = m.genre.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Genre: {v}"));
        }
        if let Some(v) = m.track.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            lines.push(format!("Track: {v}"));
        }
        lines.join("\n")
    }
}

/// Crea un `Command` preferendo eventuali binari accanto a `kino.exe` e
/// nascondendo la finestra console su Windows.
#[cfg(test)]
pub fn hidden_command(program: &str) -> Command {
    let mut cmd = Command::new(resolve_program(program));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd
}

#[cfg(test)]
fn resolve_program(program: &str) -> PathBuf {
    let name = if cfg!(windows) && !program.ends_with(".exe") {
        format!("{program}.exe")
    } else {
        program.to_string()
    };
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let bundled = dir.join(&name);
            if bundled.is_file() {
                return bundled;
            }
        }
    }
    PathBuf::from(program)
}

#[cfg(test)]
pub fn probe_media(path: &Path) -> Result<MediaInfo, String> {
    crate::ffmpeg_ffi::probe_file(path)
}

#[cfg(test)]
#[derive(Deserialize)]
struct FfprobeOutput {
    #[serde(default)]
    streams: Vec<FfprobeStream>,
    format: Option<FfprobeFormat>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct FfprobeFormat {
    format_name: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct FfprobeStream {
    codec_type: Option<String>,
    codec_name: Option<String>,
    width: Option<u32>,
    height: Option<u32>,
    r_frame_rate: Option<String>,
    avg_frame_rate: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u16>,
    disposition: Option<FfprobeDisposition>,
    tags: Option<FfprobeTags>,
}

#[cfg(test)]
#[derive(Deserialize)]
struct FfprobeDisposition {
    #[serde(default)]
    attached_pic: i32,
    #[serde(default)]
    default: i32,
}

#[cfg(test)]
#[derive(Deserialize)]
struct FfprobeTags {
    language: Option<String>,
    title: Option<String>,
}

#[cfg(test)]
fn is_bitmap_subtitle_codec(codec: &str) -> bool {
    matches!(
        codec,
        "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub"
    )
}

#[cfg(test)]
pub fn parse_ffprobe_json(path: &Path, json: &str) -> Result<MediaInfo, String> {
    let parsed: FfprobeOutput =
        serde_json::from_str(json).map_err(|e| format!("Invalid ffprobe output: {e}"))?;

    let mut video: Option<VideoInfo> = None;
    let mut audio: Option<AudioInfo> = None;
    let mut subtitles: Vec<SubtitleStreamInfo> = Vec::new();
    let mut subtitle_stream_counter: usize = 0;

    for s in parsed.streams {
        match s.codec_type.as_deref() {
            Some("video") if video.is_none() => {
                // Ignora le copertine statiche incorporate nei file audio (es. MP3/FLAC)
                let is_cover = s.disposition.as_ref().is_some_and(|d| d.attached_pic == 1);
                if is_cover {
                    continue;
                }
                let (Some(w), Some(h)) = (s.width, s.height) else {
                    continue;
                };
                if w == 0 || h == 0 {
                    continue;
                }
                let fps = parse_fps(s.avg_frame_rate.as_deref())
                    .or_else(|| parse_fps(s.r_frame_rate.as_deref()))
                    .unwrap_or(30.0);

                video = Some(VideoInfo {
                    width: w,
                    height: h,
                    fps,
                    codec_name: s.codec_name.unwrap_or_else(|| "unknown".into()),
                    display_aspect: None,
                    color_info: VideoColorInfo::default(),
                });
            }
            Some("audio") if audio.is_none() => {
                let sample_rate = s
                    .sample_rate
                    .as_deref()
                    .and_then(|v| v.parse::<u32>().ok())
                    .unwrap_or(48_000);
                let channels = s.channels.unwrap_or(2).max(1);
                audio = Some(AudioInfo {
                    codec_name: s.codec_name.unwrap_or_else(|| "unknown".into()),
                    sample_rate,
                    channels,
                });
            }
            Some("subtitle") => {
                let sub_idx = subtitle_stream_counter;
                subtitle_stream_counter += 1;
                let codec = s.codec_name.unwrap_or_else(|| "unknown".into());
                subtitles.push(SubtitleStreamInfo {
                    subtitle_index: sub_idx,
                    is_bitmap: is_bitmap_subtitle_codec(&codec),
                    codec_name: codec,
                    language: s.tags.as_ref().and_then(|t| t.language.clone()),
                    title: s.tags.as_ref().and_then(|t| t.title.clone()),
                    is_default: s.disposition.as_ref().is_some_and(|d| d.default == 1),
                });
            }
            _ => {}
        }
    }

    if video.is_none() && audio.is_none() {
        return Err("No playable audio or video track found in this file.".into());
    }

    let (duration_secs, format_name, metadata) = match parsed.format {
        Some(f) => {
            let dur = f
                .duration
                .as_deref()
                .and_then(|d| d.parse::<f64>().ok())
                .filter(|d| d.is_finite() && *d > 0.0);
            let name = f.format_name.unwrap_or_else(|| "unknown".into());
            let get_tag = |keys: &[&str]| -> Option<String> {
                for key in keys {
                    for (k, v) in &f.tags {
                        if k.eq_ignore_ascii_case(key) {
                            let trimmed = v.trim();
                            if !trimmed.is_empty() {
                                return Some(trimmed.to_string());
                            }
                        }
                    }
                }
                None
            };
            let meta = MediaMetadata {
                title: get_tag(&["title"]),
                artist: get_tag(&["artist"]),
                album: get_tag(&["album"]),
                album_artist: get_tag(&["album_artist", "albumartist", "TPE2"]),
                year: get_tag(&["date", "year", "TYER", "TDRC"])
                    .and_then(|raw| MediaMetadata::normalize_year(&raw)),
                genre: get_tag(&["genre"]),
                track: get_tag(&["track", "tracknumber"]),
            };
            (dur, name, meta)
        }
        None => (None, "unknown".into(), MediaMetadata::default()),
    };

    Ok(MediaInfo {
        path: path.to_path_buf(),
        duration_secs,
        format_name,
        video,
        audio,
        subtitles,
        metadata,
        cover_art: None,
        chapters: Vec::new(),
    })
}

#[cfg(test)]
fn parse_fps(raw: Option<&str>) -> Option<f64> {
    let raw = raw?.trim();
    if raw.is_empty() || raw == "0/0" {
        return None;
    }
    let fps = if let Some((num, den)) = raw.split_once('/') {
        let n: f64 = num.parse().ok()?;
        let d: f64 = den.parse().ok()?;
        if d <= 0.0 {
            return None;
        }
        n / d
    } else {
        raw.parse().ok()?
    };
    if fps.is_finite() && (1.0..=240.0).contains(&fps) {
        Some(fps)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_video_and_audio_streams() {
        let json = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 3840, "height": 2160, "avg_frame_rate": "60000/1001"},
                {"codec_type": "audio", "codec_name": "aac", "sample_rate": "48000", "channels": 2}
            ],
            "format": {"format_name": "matroska,webm", "duration": "123.45"}
        }"#;
        let info = parse_ffprobe_json(Path::new("demo.mkv"), json).unwrap();
        assert_eq!(info.duration_secs, Some(123.45));
        let v = info.video.unwrap();
        assert_eq!((v.width, v.height), (3840, 2160));
        assert!((v.fps - 59.94).abs() < 0.05);
        let a = info.audio.unwrap();
        assert_eq!(a.codec_name, "aac");
        assert_eq!(a.sample_rate, 48000);
        assert_eq!(a.channels, 2);
    }

    #[test]
    fn ignores_attached_pic_in_audio_files() {
        let json = r#"{
            "streams": [
                {"codec_type": "audio", "codec_name": "mp3", "sample_rate": "44100", "channels": 2},
                {"codec_type": "video", "codec_name": "mjpeg", "width": 500, "height": 500, "disposition": {"attached_pic": 1}}
            ],
            "format": {"format_name": "mp3", "duration": "210.0"}
        }"#;
        let info = parse_ffprobe_json(Path::new("song.mp3"), json).unwrap();
        assert!(info.video.is_none());
        assert!(info.audio.is_some());
    }

    #[test]
    fn rejects_empty_streams() {
        let json = r#"{"streams": [], "format": {"format_name": "bin"}}"#;
        assert!(parse_ffprobe_json(Path::new("empty.bin"), json).is_err());
    }

    #[test]
    fn parses_text_and_bitmap_subtitle_streams_with_indices() {
        let json = r#"{
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080, "avg_frame_rate": "24/1"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle", "tags": {"language": "eng"}},
                {"codec_type": "subtitle", "codec_name": "subrip", "disposition": {"default": 1}, "tags": {"language": "ita", "title": "Italian"}},
                {"codec_type": "subtitle", "codec_name": "dvb_teletext", "tags": {"language": "fra"}}
            ],
            "format": {"format_name": "matroska", "duration": "100.0"}
        }"#;
        let info = parse_ffprobe_json(Path::new("movie.mkv"), json).unwrap();
        assert_eq!(info.subtitles.len(), 3);
        assert_eq!(info.subtitles[0].subtitle_index, 0);
        assert_eq!(info.subtitles[0].codec_name, "hdmv_pgs_subtitle");
        assert!(info.subtitles[0].is_bitmap);
        assert_eq!(info.subtitles[1].subtitle_index, 1);
        assert_eq!(info.subtitles[1].codec_name, "subrip");
        assert!(!info.subtitles[1].is_bitmap);
        assert_eq!(info.subtitles[1].language.as_deref(), Some("ita"));
        assert_eq!(info.subtitles[1].title.as_deref(), Some("Italian"));
        assert!(info.subtitles[1].is_default);
        assert_eq!(info.subtitles[2].subtitle_index, 2);
        assert_eq!(info.subtitles[2].codec_name, "dvb_teletext");
        assert!(!info.subtitles[2].is_bitmap);
        assert_eq!(info.subtitles[2].language.as_deref(), Some("fra"));
    }

    #[test]
    fn resolves_program_falls_back_when_not_bundled() {
        assert_eq!(
            resolve_program("definitely_not_bundled_kino_tool"),
            PathBuf::from("definitely_not_bundled_kino_tool")
        );
    }

    #[test]
    fn parses_format_metadata_and_helpers() {
        let json = r#"{
            "streams": [
                {"codec_type": "audio", "codec_name": "flac", "sample_rate": "44100", "channels": 2}
            ],
            "format": {
                "format_name": "flac",
                "duration": "180.0",
                "tags": {
                    "TITLE": "Midnight City",
                    "artist": "Kino Band",
                    "ALBUM": "Neon",
                    "date": "2025-04-01",
                    "Genre": "Synthwave",
                    "TRACK": "2/10"
                }
            }
        }"#;
        let info = parse_ffprobe_json(Path::new("track.flac"), json).unwrap();
        assert_eq!(info.metadata.title.as_deref(), Some("Midnight City"));
        assert_eq!(info.metadata.display_artist(), Some("Kino Band"));
        assert_eq!(info.metadata.album.as_deref(), Some("Neon"));
        assert_eq!(info.metadata.year.as_deref(), Some("2025"));
        assert_eq!(info.metadata.genre.as_deref(), Some("Synthwave"));
        assert_eq!(info.metadata.track.as_deref(), Some("2/10"));
        assert_eq!(info.display_title(), "Midnight City");
        assert_eq!(info.header_label(), "Kino Band — Midnight City");
        let tip = info.metadata_tooltip();
        assert!(tip.contains("track.flac"));
        assert!(tip.contains("Title: Midnight City"));
        assert!(tip.contains("Artist: Kino Band"));
        assert!(tip.contains("Year: 2025"));
    }

    #[test]
    fn normalizes_year_values() {
        assert_eq!(
            MediaMetadata::normalize_year("2024-05-12").as_deref(),
            Some("2024")
        );
        assert_eq!(
            MediaMetadata::normalize_year("  1999  ").as_deref(),
            Some("1999")
        );
        assert_eq!(MediaMetadata::normalize_year("   "), None);
    }

    #[test]
    fn extracts_cover_palette_with_grayscale_fallback() {
        // Immagine in scala di grigi -> fallback palette Kino
        let gray = vec![120u8, 120, 120, 255].repeat(16 * 16);
        let fallback = extract_cover_palette(&gray, 16, 16);
        assert_eq!(fallback, DEFAULT_AMBIENT_PALETTE);

        // Immagine con 3 bande di colore saturo
        let mut color_rgba = Vec::with_capacity(30 * 30 * 4);
        for y in 0..30 {
            for _x in 0..30 {
                let rgb = if y < 10 {
                    [230u8, 40, 40]
                } else if y < 20 {
                    [40u8, 210, 90]
                } else {
                    [40u8, 110, 235]
                };
                color_rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
        }
        let pal = extract_cover_palette(&color_rgba, 30, 30);
        assert_ne!(pal[0], pal[1]);
        assert_ne!(pal[1], pal[2]);
        let cover = CoverArt::from_rgba(30, 30, color_rgba).unwrap();
        assert_eq!(cover.width, 30);
        assert_eq!(cover.height, 30);
    }
}
