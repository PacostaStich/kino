use crate::ffmpeg_ffi::RawBitmapSubtitleEvent;
use crate::probe::{MediaInfo, SubtitleStreamInfo};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;

const SUBTITLE_EXTENSIONS: &[&str] = &["srt", "vtt", "ass", "ssa", "sup", "idx"];
const BITMAP_SUBTITLE_EXTENSIONS: &[&str] = &["sup", "idx"];
pub const SUBTITLE_DELAY_STEP_SECS: f64 = 0.05;
pub const MIN_SUBTITLE_DELAY_SECS: f64 = -30.0;
pub const MAX_SUBTITLE_DELAY_SECS: f64 = 30.0;

#[derive(Debug, Clone, PartialEq)]
pub struct SubtitleCue {
    pub start_secs: f64,
    pub end_secs: f64,
    pub text: String,
}

#[derive(Debug, Clone)]
pub struct BitmapSubtitleRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    palette: Vec<[u8; 4]>,
    rle_indices: Vec<u8>,
}

impl BitmapSubtitleRect {
    pub fn decode_rgba(&self) -> Vec<u8> {
        let total_px = (self.width as usize).saturating_mul(self.height as usize);
        let mut out = Vec::with_capacity(total_px * 4);
        let mut pairs = self.rle_indices.chunks_exact(2);
        for pair in &mut pairs {
            let run = pair[0] as usize;
            let idx = pair[1] as usize;
            let rgba = self.palette.get(idx).copied().unwrap_or([0, 0, 0, 0]);
            for _ in 0..run {
                if out.len() >= total_px * 4 {
                    break;
                }
                out.extend_from_slice(&rgba);
            }
        }
        out.resize(total_px * 4, 0);
        out
    }
}

#[derive(Debug, Clone)]
pub struct BitmapSubtitleCue {
    pub start_secs: f64,
    pub end_secs: f64,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub rects: Vec<BitmapSubtitleRect>,
}

#[derive(Debug, Clone)]
pub enum SubtitleData {
    Text(Vec<SubtitleCue>),
    Bitmap(Vec<BitmapSubtitleCue>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubtitleTrackSource {
    Embedded {
        media_path: PathBuf,
        subtitle_index: usize,
        is_bitmap: bool,
    },
    External(PathBuf),
}

#[derive(Debug, Clone)]
pub struct SubtitleTrack {
    pub label: String,
    pub source: SubtitleTrackSource,
    pub is_bitmap: bool,
    pub data: Option<SubtitleData>,
}

struct ExtractionResult {
    generation: u64,
    track_index: usize,
    result: Result<SubtitleData, String>,
}

pub struct SubtitleManager {
    tracks: Vec<SubtitleTrack>,
    active: Option<usize>,
    last_active: Option<usize>,
    loading_track: Option<usize>,
    last_error: Option<String>,
    generation: u64,
    data_version: u64,
    delay_secs: f64,
    rx: Option<Receiver<ExtractionResult>>,
}

impl SubtitleManager {
    pub fn new() -> Self {
        Self {
            tracks: Vec::new(),
            active: None,
            last_active: None,
            loading_track: None,
            last_error: None,
            generation: 0,
            data_version: 0,
            delay_secs: 0.0,
            rx: None,
        }
    }

    pub fn clear(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.data_version = self.data_version.wrapping_add(1);
        self.tracks.clear();
        self.active = None;
        self.last_active = None;
        self.loading_track = None;
        self.last_error = None;
        self.delay_secs = 0.0;
        self.rx = None;
    }

    pub fn reset_for_media(&mut self, media: &MediaInfo) {
        self.clear();

        let mut default_embedded: Option<usize> = None;
        for sub in &media.subtitles {
            let idx = self.tracks.len();
            if sub.is_default && default_embedded.is_none() {
                default_embedded = Some(idx);
            }
            self.tracks.push(SubtitleTrack {
                label: format_embedded_label(sub),
                source: SubtitleTrackSource::Embedded {
                    media_path: media.path.clone(),
                    subtitle_index: sub.subtitle_index,
                    is_bitmap: sub.is_bitmap,
                },
                is_bitmap: sub.is_bitmap,
                data: None,
            });
        }

        let mut exact_external: Option<usize> = None;
        for (path, is_exact) in discover_external_subtitles(&media.path) {
            let idx = self.tracks.len();
            if is_exact && exact_external.is_none() {
                exact_external = Some(idx);
            }
            let is_bitmap = is_bitmap_subtitle_file(&path);
            self.tracks.push(SubtitleTrack {
                label: format_external_label(&path, &media.path),
                source: SubtitleTrackSource::External(path),
                is_bitmap,
                data: None,
            });
        }

        if let Some(idx) = exact_external {
            self.select_track(Some(idx));
            if self.active.is_none() {
                if let Some(emb) = default_embedded {
                    self.select_track(Some(emb));
                }
            }
        } else if let Some(emb) = default_embedded {
            self.select_track(Some(emb));
        }
    }

    pub fn tracks(&self) -> &[SubtitleTrack] {
        &self.tracks
    }

    pub fn active_index(&self) -> Option<usize> {
        self.active
    }

    pub fn is_loading(&self) -> bool {
        self.loading_track.is_some()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    pub fn delay_secs(&self) -> f64 {
        self.delay_secs
    }

    pub fn set_delay_secs(&mut self, delay_secs: f64) -> f64 {
        let clamped = if delay_secs.is_finite() {
            delay_secs.clamp(MIN_SUBTITLE_DELAY_SECS, MAX_SUBTITLE_DELAY_SECS)
        } else {
            0.0
        };
        let rounded = (clamped * 1000.0).round() / 1000.0;
        self.delay_secs = if rounded.abs() < 1e-4 { 0.0 } else { rounded };
        self.delay_secs
    }

    pub fn adjust_delay_secs(&mut self, delta_secs: f64) -> f64 {
        self.set_delay_secs(self.delay_secs + delta_secs)
    }

    pub fn load_external_file(&mut self, path: PathBuf, media_path: Option<&Path>) -> Result<(), String> {
        if let Some(existing) = self
            .tracks
            .iter()
            .position(|t| matches!(&t.source, SubtitleTrackSource::External(p) if p == &path))
        {
            self.select_track(Some(existing));
            return Ok(());
        }

        let label = match media_path {
            Some(mp) => format_external_label(&path, mp),
            None => path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("External subtitle")
                .to_string(),
        };

        if is_bitmap_subtitle_file(&path) {
            let idx = self.tracks.len();
            self.tracks.push(SubtitleTrack {
                label,
                source: SubtitleTrackSource::External(path),
                is_bitmap: true,
                data: None,
            });
            self.select_track(Some(idx));
            return Ok(());
        }

        let cues = match load_subtitle_file(&path) {
            Ok(c) => c,
            Err(err) => {
                self.last_error = Some(err.clone());
                return Err(err);
            }
        };
        let idx = self.tracks.len();
        self.tracks.push(SubtitleTrack {
            label,
            source: SubtitleTrackSource::External(path),
            is_bitmap: false,
            data: Some(SubtitleData::Text(cues)),
        });
        self.select_track(Some(idx));
        Ok(())
    }

    pub fn select_track(&mut self, index: Option<usize>) {
        self.last_error = None;
        self.data_version = self.data_version.wrapping_add(1);
        let Some(idx) = index else {
            self.active = None;
            self.loading_track = None;
            return;
        };
        if idx >= self.tracks.len() {
            return;
        }

        for (i, t) in self.tracks.iter_mut().enumerate() {
            if i != idx {
                t.data = None;
            }
        }

        self.active = Some(idx);
        self.last_active = Some(idx);

        if self.tracks[idx].data.is_some() {
            self.loading_track = None;
            return;
        }

        match self.tracks[idx].source.clone() {
            SubtitleTrackSource::External(path) if !self.tracks[idx].is_bitmap => {
                self.loading_track = None;
                match load_subtitle_file(&path) {
                    Ok(cues) => {
                        self.tracks[idx].data = Some(SubtitleData::Text(cues));
                    }
                    Err(err) => {
                        self.last_error = Some(err);
                        self.active = None;
                    }
                }
            }
            SubtitleTrackSource::External(path) => {
                self.spawn_extraction(idx, path, 0, true);
            }
            SubtitleTrackSource::Embedded {
                media_path,
                subtitle_index,
                is_bitmap,
            } => {
                self.spawn_extraction(idx, media_path, subtitle_index, is_bitmap);
            }
        }
    }

    fn spawn_extraction(
        &mut self,
        idx: usize,
        media_path: PathBuf,
        subtitle_index: usize,
        is_bitmap: bool,
    ) {
        if self.loading_track == Some(idx) {
            return;
        }
        self.generation = self.generation.wrapping_add(1);
        let generation = self.generation;
        let (tx, rx) = mpsc::channel();
        self.rx = Some(rx);
        self.loading_track = Some(idx);

        thread::spawn(move || {
            let result = if is_bitmap {
                extract_embedded_bitmap_subtitles(&media_path, subtitle_index)
                    .map(SubtitleData::Bitmap)
            } else {
                extract_embedded_subtitles(&media_path, subtitle_index).map(SubtitleData::Text)
            };
            let _ = tx.send(ExtractionResult {
                generation,
                track_index: idx,
                result,
            });
        });
    }

    pub fn toggle(&mut self) -> bool {
        if self.active.is_some() {
            self.select_track(None);
            false
        } else if let Some(idx) = self.last_active.filter(|&i| i < self.tracks.len()) {
            self.select_track(Some(idx));
            true
        } else if !self.tracks.is_empty() {
            self.select_track(Some(0));
            true
        } else {
            false
        }
    }

    /// Controlla se è terminata l'estrazione asincrona di una traccia embedded.
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else {
            return false;
        };
        let Ok(msg) = rx.try_recv() else {
            return false;
        };
        self.rx = None;
        if msg.generation != self.generation {
            return false;
        }
        self.loading_track = None;
        match msg.result {
            Ok(data) => {
                if let Some(track) = self.tracks.get_mut(msg.track_index) {
                    track.data = Some(data);
                    self.data_version = self.data_version.wrapping_add(1);
                }
            }
            Err(err) => {
                self.last_error = Some(err);
                if self.active == Some(msg.track_index) {
                    self.active = None;
                }
            }
        }
        true
    }

    pub fn active_text(&self, position_secs: f64) -> Option<String> {
        let idx = self.active?;
        let Some(SubtitleData::Text(cues)) = self.tracks.get(idx)?.data.as_ref() else {
            return None;
        };
        let lookup_pos = position_secs - self.delay_secs;
        let mut lines: Vec<&str> = Vec::new();
        for cue in cues {
            if cue.start_secs > lookup_pos {
                break;
            }
            if lookup_pos <= cue.end_secs && !cue.text.is_empty() {
                lines.push(cue.text.as_str());
            }
        }
        if lines.is_empty() {
            None
        } else {
            Some(lines.join("\n"))
        }
    }

    pub fn active_bitmap(&self, position_secs: f64) -> Option<((u64, usize), &BitmapSubtitleCue)> {
        let idx = self.active?;
        let Some(SubtitleData::Bitmap(cues)) = self.tracks.get(idx)?.data.as_ref() else {
            return None;
        };
        let lookup_pos = position_secs - self.delay_secs;
        let mut matched: Option<(usize, &BitmapSubtitleCue)> = None;
        for (i, cue) in cues.iter().enumerate() {
            if cue.start_secs > lookup_pos {
                break;
            }
            if lookup_pos < cue.end_secs && !cue.rects.is_empty() {
                matched = Some((i, cue));
            }
        }
        matched.map(|(i, cue)| ((self.data_version, i), cue))
    }
}

pub fn is_subtitle_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| SUBTITLE_EXTENSIONS.iter().any(|s| ext.eq_ignore_ascii_case(s)))
}

pub fn is_bitmap_subtitle_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            BITMAP_SUBTITLE_EXTENSIONS
                .iter()
                .any(|s| ext.eq_ignore_ascii_case(s))
        })
}

fn format_embedded_label(sub: &SubtitleStreamInfo) -> String {
    let mut parts = Vec::new();
    if let Some(title) = sub.title.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        parts.push(title.to_string());
    }
    if let Some(lang) = sub.language.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        let lang_upper = lang.to_uppercase();
        if !parts.iter().any(|p| p.eq_ignore_ascii_case(lang)) {
            parts.push(lang_upper);
        }
    }
    if sub.is_bitmap {
        let tag = match sub.codec_name.as_str() {
            "hdmv_pgs_subtitle" => "PGS",
            "dvd_subtitle" => "DVD",
            "dvb_subtitle" => "DVB",
            "xsub" => "XSUB",
            _ => "IMG",
        };
        if !parts.iter().any(|p| p.to_uppercase().contains(tag)) {
            parts.push(tag.to_string());
        }
    }
    if parts.is_empty() {
        format!(
            "Track {} ({})",
            sub.subtitle_index + 1,
            sub.codec_name.to_uppercase()
        )
    } else {
        parts.join(" · ")
    }
}

fn format_external_label(sub_path: &Path, media_path: &Path) -> String {
    let file_name = sub_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("External");
    let media_stem = media_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    let sub_stem = sub_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("");

    if !media_stem.is_empty() && sub_stem.len() > media_stem.len() {
        let prefix = &sub_stem[..media_stem.len()];
        if prefix.eq_ignore_ascii_case(media_stem) {
            let rest = sub_stem[media_stem.len()..].trim_start_matches(['.', '-', '_', ' ']);
            if !rest.is_empty() {
                let ext = sub_path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_uppercase();
                return if ext.is_empty() {
                    rest.to_string()
                } else {
                    format!("{rest} ({ext})")
                };
            }
        }
    }
    file_name.to_string()
}

fn discover_external_subtitles(media_path: &Path) -> Vec<(PathBuf, bool)> {
    let Some(dir) = media_path.parent() else {
        return Vec::new();
    };
    let Some(media_stem) = media_path.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let media_stem_lower = media_stem.to_lowercase();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut found = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || !is_subtitle_file(&path) {
            continue;
        }
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let stem_lower = stem.to_lowercase();
        if stem_lower == media_stem_lower {
            found.push((path, true));
        } else if let Some(rest) = stem_lower.strip_prefix(&media_stem_lower) {
            if rest.starts_with('.') || rest.starts_with('_') || rest.starts_with('-') {
                found.push((path, false));
            }
        }
    }

    found.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    found
}

fn extract_embedded_bitmap_subtitles(
    media_path: &Path,
    subtitle_index: usize,
) -> Result<Vec<BitmapSubtitleCue>, String> {
    let events = crate::ffmpeg_ffi::extract_bitmap_subtitles(media_path, subtitle_index)?;
    Ok(build_bitmap_cues(events))
}

fn build_bitmap_cues(events: Vec<RawBitmapSubtitleEvent>) -> Vec<BitmapSubtitleCue> {
    let mut cues: Vec<BitmapSubtitleCue> = Vec::new();
    for ev in events {
        if ev.is_new_packet {
            if let Some(prev) = cues.last_mut() {
                if prev.end_secs < 0.0 {
                    prev.end_secs = ev.start_secs.max(prev.start_secs);
                }
            }
            if let Some(rect) = ev.rect {
                cues.push(BitmapSubtitleCue {
                    start_secs: ev.start_secs,
                    end_secs: ev.end_secs,
                    canvas_w: ev.canvas_w,
                    canvas_h: ev.canvas_h,
                    rects: vec![BitmapSubtitleRect {
                        x: rect.x,
                        y: rect.y,
                        width: rect.width,
                        height: rect.height,
                        palette: rect.palette,
                        rle_indices: rect.rle_indices,
                    }],
                });
            }
        } else if let (Some(last), Some(rect)) = (cues.last_mut(), ev.rect) {
            last.rects.push(BitmapSubtitleRect {
                x: rect.x,
                y: rect.y,
                width: rect.width,
                height: rect.height,
                palette: rect.palette,
                rle_indices: rect.rle_indices,
            });
        }
    }

    for cue in &mut cues {
        if cue.end_secs < 0.0 {
            cue.end_secs = cue.start_secs + 6.0;
        }
        if cue.canvas_w == 0 || cue.canvas_h == 0 {
            let max_r = cue
                .rects
                .iter()
                .map(|r| (r.x.max(0) as u32).saturating_add(r.width))
                .max()
                .unwrap_or(0);
            let max_b = cue
                .rects
                .iter()
                .map(|r| (r.y.max(0) as u32).saturating_add(r.height))
                .max()
                .unwrap_or(0);
            if cue.canvas_w == 0 {
                cue.canvas_w = max_r.max(720);
            }
            if cue.canvas_h == 0 {
                cue.canvas_h = max_b.max(480);
            }
        }
    }

    cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    cues.retain(|c| c.end_secs > c.start_secs && !c.rects.is_empty());
    cues
}

fn extract_embedded_subtitles(media_path: &Path, subtitle_index: usize) -> Result<Vec<SubtitleCue>, String> {
    let raw_cues = crate::ffmpeg_ffi::extract_subtitles(media_path, subtitle_index)?;
    let mut cues = Vec::with_capacity(raw_cues.len());
    for (start_secs, end_secs, raw_text) in raw_cues {
        let normalized = raw_text
            .replace("\\N", "\n")
            .replace("\\n", "\n")
            .replace("\\h", " ");
        let text = clean_subtitle_text(&normalized);
        if !text.is_empty() {
            cues.push(SubtitleCue {
                start_secs,
                end_secs,
                text,
            });
        }
    }
    cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    Ok(cues)
}

pub fn load_subtitle_file(path: &Path) -> Result<Vec<SubtitleCue>, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("Could not read subtitle file: {e}"))?;
    let content = decode_text_bytes(&bytes);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    let cues = match ext.as_deref() {
        Some("ass" | "ssa") => parse_ass(&content),
        _ => parse_srt_or_vtt(&content),
    };

    if cues.is_empty() {
        return Err("No valid subtitle cues found in file.".to_string());
    }
    Ok(cues)
}

fn decode_text_bytes(bytes: &[u8]) -> String {
    let raw = match std::str::from_utf8(bytes) {
        Ok(s) => s.to_string(),
        Err(_) => bytes.iter().map(|&b| decode_cp1252_byte(b)).collect(),
    };
    raw.strip_prefix('\u{feff}').unwrap_or(&raw).to_string()
}

fn decode_cp1252_byte(b: u8) -> char {
    match b {
        0x80 => '€',
        0x85 => '…',
        0x91 => '‘',
        0x92 => '’',
        0x93 => '“',
        0x94 => '”',
        0x96 => '–',
        0x97 => '—',
        _ => b as char,
    }
}

pub fn parse_srt_or_vtt(input: &str) -> Vec<SubtitleCue> {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();

    for block in normalized.split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        if lines.is_empty() {
            continue;
        }
        let Some(time_idx) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let Some((start_secs, end_secs)) = parse_timestamp_range(lines[time_idx]) else {
            continue;
        };
        if time_idx + 1 >= lines.len() {
            continue;
        }
        let raw_text = lines[time_idx + 1..].join("\n");
        let text = clean_subtitle_text(&raw_text);
        if !text.is_empty() {
            cues.push(SubtitleCue {
                start_secs,
                end_secs,
                text,
            });
        }
    }

    cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    cues
}

pub fn parse_ass(input: &str) -> Vec<SubtitleCue> {
    let normalized = input.replace("\r\n", "\n").replace('\r', "\n");
    let mut cues = Vec::new();
    let mut in_events = false;
    let mut start_col = 1usize;
    let mut end_col = 2usize;
    let mut text_col = 9usize;

    for line in normalized.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            in_events = trimmed.eq_ignore_ascii_case("[Events]");
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(fmt) = trimmed.strip_prefix("Format:") {
            for (idx, field) in fmt.split(',').map(str::trim).enumerate() {
                if field.eq_ignore_ascii_case("Start") {
                    start_col = idx;
                } else if field.eq_ignore_ascii_case("End") {
                    end_col = idx;
                } else if field.eq_ignore_ascii_case("Text") {
                    text_col = idx;
                }
            }
            continue;
        }
        let Some(rest) = trimmed.strip_prefix("Dialogue:") else {
            continue;
        };
        let fields: Vec<&str> = rest.splitn(text_col + 1, ',').collect();
        if fields.len() <= text_col.max(start_col).max(end_col) {
            continue;
        }
        let Some(start_secs) = parse_timestamp(fields[start_col].trim()) else {
            continue;
        };
        let Some(end_secs) = parse_timestamp(fields[end_col].trim()) else {
            continue;
        };
        let raw = fields[text_col]
            .replace("\\N", "\n")
            .replace("\\n", "\n")
            .replace("\\h", " ");
        let text = clean_subtitle_text(&raw);
        if !text.is_empty() && end_secs >= start_secs {
            cues.push(SubtitleCue {
                start_secs,
                end_secs,
                text,
            });
        }
    }

    cues.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    cues
}

fn parse_timestamp_range(line: &str) -> Option<(f64, f64)> {
    let (left, right) = line.split_once("-->")?;
    let start = parse_timestamp(left.trim())?;
    let end_token = right.trim().split_whitespace().next()?;
    let end = parse_timestamp(end_token)?;
    if end >= start {
        Some((start, end))
    } else {
        None
    }
}

fn parse_timestamp(raw: &str) -> Option<f64> {
    let cleaned = raw.trim().replace(',', ".");
    let parts: Vec<&str> = cleaned.split(':').collect();
    let (hours, mins, secs) = match parts.as_slice() {
        [h, m, s] => (
            h.parse::<f64>().ok()?,
            m.parse::<f64>().ok()?,
            s.parse::<f64>().ok()?,
        ),
        [m, s] => (0.0, m.parse::<f64>().ok()?, s.parse::<f64>().ok()?),
        _ => return None,
    };
    let total = hours * 3600.0 + mins * 60.0 + secs;
    (total.is_finite() && total >= 0.0).then_some(total)
}

fn clean_subtitle_text(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_angle = false;
    let mut in_brace = false;

    for ch in raw.chars() {
        match ch {
            '<' => in_angle = true,
            '>' if in_angle => in_angle = false,
            '{' => in_brace = true,
            '}' if in_brace => in_brace = false,
            _ if !in_angle && !in_brace => out.push(ch),
            _ => {}
        }
    }

    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&nbsp;", " ");

    decoded
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::hidden_command;
    use std::process::Stdio;

    #[test]
    fn parses_srt_and_strips_tags() {
        let srt = "\u{feff}1\r\n00:00:01,500 --> 00:00:04,000\r\n<i>Hello</i> <b>world</b>!\r\nSecond &amp; line\r\n\r\n2\r\n00:00:05,000 --> 00:00:07,250\r\n{\\an8}Top cue\r\n";
        let cues = parse_srt_or_vtt(srt);
        assert_eq!(cues.len(), 2);
        assert!((cues[0].start_secs - 1.5).abs() < 1e-6);
        assert!((cues[0].end_secs - 4.0).abs() < 1e-6);
        assert_eq!(cues[0].text, "Hello world!\nSecond & line");
        assert_eq!(cues[1].text, "Top cue");
    }

    #[test]
    fn parses_webvtt_short_timestamps_and_settings() {
        let vtt = "WEBVTT\n\n01:02.500 --> 01:05.000 align:center position:50%\nCaption text\n";
        let cues = parse_srt_or_vtt(vtt);
        assert_eq!(cues.len(), 1);
        assert!((cues[0].start_secs - 62.5).abs() < 1e-6);
        assert!((cues[0].end_secs - 65.0).abs() < 1e-6);
        assert_eq!(cues[0].text, "Caption text");
    }

    #[test]
    fn parses_ass_dialogues() {
        let ass = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:10.50,0:00:13.00,Default,,0,0,0,,{\\i1}First, part\\NSecond line\n";
        let cues = parse_ass(ass);
        assert_eq!(cues.len(), 1);
        assert!((cues[0].start_secs - 10.5).abs() < 1e-6);
        assert!((cues[0].end_secs - 13.0).abs() < 1e-6);
        assert_eq!(cues[0].text, "First, part\nSecond line");
    }

    #[test]
    fn active_text_returns_overlapping_cues() {
        let mut mgr = SubtitleManager::new();
        mgr.tracks.push(SubtitleTrack {
            label: "Test".into(),
            source: SubtitleTrackSource::External(PathBuf::from("test.srt")),
            is_bitmap: false,
            data: Some(SubtitleData::Text(vec![
                SubtitleCue {
                    start_secs: 1.0,
                    end_secs: 3.0,
                    text: "Line A".into(),
                },
                SubtitleCue {
                    start_secs: 2.0,
                    end_secs: 4.0,
                    text: "Line B".into(),
                },
            ])),
        });
        mgr.select_track(Some(0));
        assert_eq!(mgr.active_text(0.5), None);
        assert_eq!(mgr.active_text(1.5).as_deref(), Some("Line A"));
        assert_eq!(mgr.active_text(2.5).as_deref(), Some("Line A\nLine B"));
        assert_eq!(mgr.active_text(4.5), None);
    }

    #[test]
    fn decodes_cp1252_italian_accents() {
        let bytes = b"1\n00:00:01,000 --> 00:00:02,000\nPerch\xe9 \xe8 cos\xec\n";
        let text = decode_text_bytes(bytes);
        let cues = parse_srt_or_vtt(&text);
        assert_eq!(cues[0].text, "Perché è così");
    }

    #[test]
    fn integration_extracts_embedded_mkv_subtitles() {
        let dir = std::env::temp_dir().join("kino_subtitles_test");
        let _ = std::fs::create_dir_all(&dir);
        let srt = dir.join("track.srt");
        let mkv = dir.join("with_sub.mkv");

        std::fs::write(&srt, "1\n00:00:00,100 --> 00:00:00,900\nCiao Kino\n").unwrap();

        let status = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=15:duration=1",
                "-i",
            ])
            .arg(&srt)
            .args(["-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:s", "srt", "-metadata:s:s:0", "language=ita"])
            .arg(&mkv)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto");
        assert!(status.success(), "generazione mkv con sottotitoli fallita");

        let info = crate::probe::probe_media(&mkv).expect("probe mkv fallito");
        assert_eq!(info.subtitles.len(), 1);
        assert_eq!(info.subtitles[0].language.as_deref(), Some("ita"));

        let cues = extract_embedded_subtitles(&mkv, info.subtitles[0].subtitle_index)
            .expect("estrazione sottotitoli embedded fallita");
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "Ciao Kino");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lazy_loads_external_subtitles_and_drops_inactive_cues() {
        let dir = std::env::temp_dir().join("kino_subtitles_lazy_test");
        let _ = std::fs::create_dir_all(&dir);
        let a = dir.join("movie.en.srt");
        let b = dir.join("movie.it.srt");
        std::fs::write(&a, "1\n00:00:01,000 --> 00:00:02,000\nEnglish\n").unwrap();
        std::fs::write(&b, "1\n00:00:01,000 --> 00:00:02,000\nItaliano\n").unwrap();

        let mut mgr = SubtitleManager::new();
        mgr.tracks.push(SubtitleTrack {
            label: "EN".into(),
            source: SubtitleTrackSource::External(a),
            is_bitmap: false,
            data: None,
        });
        mgr.tracks.push(SubtitleTrack {
            label: "IT".into(),
            source: SubtitleTrackSource::External(b),
            is_bitmap: false,
            data: None,
        });

        mgr.select_track(Some(0));
        assert_eq!(mgr.active_text(1.5).as_deref(), Some("English"));
        assert!(mgr.tracks[0].data.is_some());
        assert!(mgr.tracks[1].data.is_none());

        mgr.select_track(Some(1));
        assert_eq!(mgr.active_text(1.5).as_deref(), Some("Italiano"));
        assert!(mgr.tracks[0].data.is_none());
        assert!(mgr.tracks[1].data.is_some());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn detects_bitmap_subtitle_extensions() {
        assert!(is_subtitle_file(Path::new("movie.sup")));
        assert!(is_subtitle_file(Path::new("movie.idx")));
        assert!(is_bitmap_subtitle_file(Path::new("movie.SUP")));
        assert!(is_bitmap_subtitle_file(Path::new("movie.idx")));
        assert!(!is_bitmap_subtitle_file(Path::new("movie.srt")));
    }

    #[test]
    fn decodes_bitmap_rle_to_rgba() {
        let mut palette = vec![[0, 0, 0, 0]; 256];
        palette[1] = [255, 128, 64, 255];
        palette[2] = [10, 20, 30, 128];
        let rect = BitmapSubtitleRect {
            x: 10,
            y: 20,
            width: 3,
            height: 2,
            palette,
            rle_indices: vec![2, 1, 3, 2, 1, 0],
        };
        let rgba = rect.decode_rgba();
        assert_eq!(rgba.len(), 3 * 2 * 4);
        assert_eq!(&rgba[0..4], &[255, 128, 64, 255]);
        assert_eq!(&rgba[4..8], &[255, 128, 64, 255]);
        assert_eq!(&rgba[8..12], &[10, 20, 30, 128]);
        assert_eq!(&rgba[20..24], &[0, 0, 0, 0]);
    }

    #[test]
    fn builds_bitmap_cues_with_pgs_clear_and_multi_rect() {
        use crate::ffmpeg_ffi::RawBitmapSubtitleRect;
        let mk_rect = |x, y, w, h| {
            let mut palette = vec![[0, 0, 0, 0]; 256];
            palette[1] = [255, 255, 255, 255];
            RawBitmapSubtitleRect {
                x,
                y,
                width: w,
                height: h,
                palette,
                rle_indices: vec![(w * h) as u8, 1],
            }
        };

        let events = vec![
            RawBitmapSubtitleEvent {
                start_secs: 1.0,
                end_secs: -1.0,
                canvas_w: 1920,
                canvas_h: 1080,
                is_new_packet: true,
                rect: Some(mk_rect(100, 900, 4, 2)),
            },
            RawBitmapSubtitleEvent {
                start_secs: 1.0,
                end_secs: -1.0,
                canvas_w: 1920,
                canvas_h: 1080,
                is_new_packet: false,
                rect: Some(mk_rect(100, 940, 4, 2)),
            },
            // Clear packet closes the open-ended PGS cue at 3.5s
            RawBitmapSubtitleEvent {
                start_secs: 3.5,
                end_secs: 3.5,
                canvas_w: 1920,
                canvas_h: 1080,
                is_new_packet: true,
                rect: None,
            },
            // EOF open-ended cue with unknown canvas gets 6s fallback and inferred canvas
            RawBitmapSubtitleEvent {
                start_secs: 10.0,
                end_secs: -1.0,
                canvas_w: 0,
                canvas_h: 0,
                is_new_packet: true,
                rect: Some(mk_rect(10, 20, 4, 2)),
            },
        ];

        let cues = build_bitmap_cues(events);
        assert_eq!(cues.len(), 2);
        assert_eq!(cues[0].rects.len(), 2);
        assert!((cues[0].end_secs - 3.5).abs() < 1e-6);
        assert_eq!((cues[1].canvas_w, cues[1].canvas_h), (720, 480));
        assert!((cues[1].end_secs - 16.0).abs() < 1e-6);

        let mut mgr = SubtitleManager::new();
        mgr.tracks.push(SubtitleTrack {
            label: "ENG · PGS".into(),
            source: SubtitleTrackSource::External(PathBuf::from("movie.sup")),
            is_bitmap: true,
            data: Some(SubtitleData::Bitmap(cues)),
        });
        mgr.active = Some(0);
        assert!(mgr.active_bitmap(0.5).is_none());
        let (k1, c1) = mgr.active_bitmap(2.0).unwrap();
        assert_eq!(k1.1, 0);
        assert_eq!(c1.rects.len(), 2);
        assert!(mgr.active_bitmap(3.5).is_none());
        assert!(mgr.active_bitmap(12.0).is_some());

        // Positive delay (+1.0s) shifts bitmap cue [1.0, 3.5) to [2.0, 4.5)
        mgr.set_delay_secs(1.0);
        assert!(mgr.active_bitmap(1.5).is_none());
        assert!(mgr.active_bitmap(4.0).is_some());
    }

    #[test]
    fn subtitle_delay_shifts_text_cues_forward_and_backward() {
        let mut mgr = SubtitleManager::new();
        mgr.tracks.push(SubtitleTrack {
            label: "ITA".into(),
            source: SubtitleTrackSource::External(PathBuf::from("movie.srt")),
            is_bitmap: false,
            data: Some(SubtitleData::Text(vec![SubtitleCue {
                start_secs: 10.0,
                end_secs: 12.0,
                text: "Hello".into(),
            }])),
        });
        mgr.active = Some(0);

        assert_eq!(mgr.active_text(10.5).as_deref(), Some("Hello"));
        assert_eq!(mgr.active_text(12.5), None);

        // Positive delay (+1.0s): subtitle appears 1s later -> [11.0, 13.0]
        mgr.adjust_delay_secs(1.0);
        assert_eq!(mgr.active_text(10.5), None);
        assert_eq!(mgr.active_text(12.5).as_deref(), Some("Hello"));

        // Negative delay (-1.0s): subtitle appears 1s earlier -> [9.0, 11.0]
        mgr.set_delay_secs(-1.0);
        assert_eq!(mgr.active_text(9.5).as_deref(), Some("Hello"));
        assert_eq!(mgr.active_text(11.5), None);

        // Clamping
        assert_eq!(mgr.set_delay_secs(100.0), MAX_SUBTITLE_DELAY_SECS);
        assert_eq!(mgr.set_delay_secs(-100.0), MIN_SUBTITLE_DELAY_SECS);
    }
}
