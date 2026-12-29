use crate::probe::{
    AudioInfo, Chapter, ColorPrimaries, ColorSpace, ColorTransfer, CoverArt, HdrFormat, MediaInfo,
    MediaMetadata, SubtitleStreamInfo, VideoColorInfo, VideoInfo,
};
use std::ffi::{c_char, c_double, c_float, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const KINO_MAX_SUBS: usize = 32;
pub const KINO_GPU_SLOTS: usize = 4;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct KinoColorInfo {
    pub colorspace: c_int,
    pub color_primaries: c_int,
    pub color_trc: c_int,
    pub is_full_range: c_int,
    pub is_10bit: c_int,
    pub hdr_format: c_int,
    pub bit_depth: c_int,
    pub peak_nits: c_float,
}

impl KinoColorInfo {
    pub fn to_video_color_info(self) -> VideoColorInfo {
        let colorspace = match self.colorspace {
            1 => ColorSpace::Bt601,
            2 => ColorSpace::Bt2020,
            _ => ColorSpace::Bt709,
        };
        let primaries = match self.color_primaries {
            1 => ColorPrimaries::Bt601,
            2 => ColorPrimaries::Bt2020,
            3 => ColorPrimaries::DisplayP3,
            _ => ColorPrimaries::Bt709,
        };
        let transfer = match self.color_trc {
            1 => ColorTransfer::Pq,
            2 => ColorTransfer::Hlg,
            _ => ColorTransfer::Sdr,
        };
        let hdr_format = match self.hdr_format {
            1 => HdrFormat::Hdr10,
            2 => HdrFormat::Hdr10Plus,
            3 => HdrFormat::Hlg,
            4 => HdrFormat::DolbyVision,
            _ => HdrFormat::None,
        };
        let bit_depth = self.bit_depth.clamp(8, 16) as u8;
        let peak_nits = if self.peak_nits.is_finite() && self.peak_nits >= 203.0 {
            self.peak_nits.min(10000.0)
        } else if transfer != ColorTransfer::Sdr {
            1000.0
        } else {
            203.0
        };
        VideoColorInfo {
            colorspace,
            primaries,
            transfer,
            is_full_range: self.is_full_range != 0,
            is_10bit: self.is_10bit != 0,
            hdr_format,
            bit_depth,
            peak_nits,
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KinoMacSurfaceDesc {
    pub iosurface: *mut c_void,
    pub width: c_int,
    pub height: c_int,
    pub uv_width: c_int,
    pub uv_height: c_int,
    pub is_10bit: c_int,
    pub is_full_range: c_int,
    pub color: KinoColorInfo,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub struct KinoLinuxDmabufDesc {
    pub width: c_int,
    pub height: c_int,
    pub is_10bit: c_int,
    pub is_full_range: c_int,
    pub y_fd: c_int,
    pub y_fourcc: u32,
    pub y_offset: u32,
    pub y_pitch: u32,
    pub y_modifier: u64,
    pub uv_fd: c_int,
    pub uv_fourcc: u32,
    pub uv_offset: u32,
    pub uv_pitch: u32,
    pub uv_modifier: u64,
    pub color: KinoColorInfo,
}

#[repr(C)]
struct KinoProbeSub {
    subtitle_index: c_int,
    is_default: c_int,
    is_bitmap: c_int,
    codec_name: [c_char; 64],
    language: [c_char; 32],
    title: [c_char; 128],
}

#[repr(C)]
struct KinoProbeResult {
    has_duration: c_int,
    duration_secs: c_double,
    format_name: [c_char; 128],

    has_video: c_int,
    video_width: c_int,
    video_height: c_int,
    video_fps: c_double,
    video_codec: [c_char; 64],
    video_color: KinoColorInfo,

    has_audio: c_int,
    audio_sample_rate: c_int,
    audio_channels: c_int,
    audio_codec: [c_char; 64],

    subtitle_count: c_int,
    subtitles: [KinoProbeSub; KINO_MAX_SUBS],

    meta_title: [c_char; 256],
    meta_artist: [c_char; 256],
    meta_album: [c_char; 256],
    meta_album_artist: [c_char; 256],
    meta_date: [c_char; 64],
    meta_genre: [c_char; 128],
    meta_track: [c_char; 32],
    has_cover_art: c_int,
}

extern "C" {
    #[cfg(test)]
    fn kino_probe_file(
        path: *const c_char,
        out: *mut KinoProbeResult,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> c_int;

    fn kino_demuxer_open(
        path: *const c_char,
        start_secs: c_double,
        want_video: c_int,
        want_audio: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_demuxer_probe(
        d: *mut c_void,
        out: *mut KinoProbeResult,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> c_int;

    fn kino_demuxer_extract_cover(
        d: *mut c_void,
        max_side: c_int,
        out_rgba: *mut *mut u8,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;

    fn kino_free_buffer(buf: *mut u8);

    fn kino_demuxer_chapter_count(d: *mut c_void) -> c_int;

    fn kino_demuxer_chapter_info(
        d: *mut c_void,
        idx: c_int,
        out_start: *mut c_double,
        out_end: *mut c_double,
        title: *mut c_char,
        title_len: c_int,
    ) -> c_int;

    fn kino_demuxer_display_aspect(d: *mut c_void) -> c_double;

    fn kino_thumb_open(
        path: *const c_char,
        max_w: c_int,
        max_h: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_thumb_size(t: *mut c_void, out_w: *mut c_int, out_h: *mut c_int);

    fn kino_thumb_grab(
        t: *mut c_void,
        secs: c_double,
        dst_rgba: *mut u8,
        dst_len: c_int,
        out_pts: *mut c_double,
    ) -> c_int;

    fn kino_thumb_close(t: *mut c_void);

    fn kino_demuxer_release(d: *mut c_void);

    fn kino_video_open(
        path: *const c_char,
        start_secs: c_double,
        out_w: c_int,
        out_h: c_int,
        use_hw: c_int,
        enable_gpu_out: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_video_open_shared(
        demux: *mut c_void,
        start_secs: c_double,
        out_w: c_int,
        out_h: c_int,
        use_hw: c_int,
        enable_gpu_out: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_video_get_gpu_pool(ctx: *mut c_void) -> *mut c_void;

    fn kino_video_hw_backend(ctx: *mut c_void) -> *const c_char;

    fn kino_video_set_seek_before(
        ctx: *mut c_void,
        before_pts: c_double,
        allow_first: c_int,
    );

    fn kino_video_read_frame(
        ctx: *mut c_void,
        gpu_slot: c_int,
        dst_nv12: *mut u8,
        dst_len: c_int,
        min_pts: c_double,
        out_pts: *mut c_double,
        out_color: *mut KinoColorInfo,
    ) -> c_int;

    fn kino_video_close(ctx: *mut c_void);

    #[allow(dead_code)]
    fn kino_gpu_pool_lock(p: *mut c_void);
    #[allow(dead_code)]
    fn kino_gpu_pool_unlock(p: *mut c_void);
    fn kino_gpu_pool_release(p: *mut c_void);
    fn kino_gpu_pool_device(p: *mut c_void) -> *mut c_void;
    fn kino_gpu_pool_texture(p: *mut c_void, slot: c_int) -> *mut c_void;
    #[cfg(target_os = "windows")]
    fn kino_gpu_pool_adapter_luid(p: *mut c_void) -> i64;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_create(adapter_luid: i64) -> *mut c_void;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_destroy(w: *mut c_void);
    #[cfg(target_os = "windows")]
    fn kino_win_interop_release_slots(w: *mut c_void);
    #[cfg(target_os = "windows")]
    fn kino_win_interop_device(w: *mut c_void) -> *mut c_void;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_luid(w: *mut c_void) -> i64;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_output_texture(w: *mut c_void) -> *mut c_void;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_needs_resize(
        w: *mut c_void,
        pool: *mut c_void,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_ensure_output(w: *mut c_void, out_w: c_int, out_h: c_int) -> c_int;
    #[cfg(target_os = "windows")]
    fn kino_win_interop_convert(
        w: *mut c_void,
        pool: *mut c_void,
        slot: c_int,
        tone_map_mode: c_int,
    ) -> c_int;
    fn kino_gpu_pool_get_macos_surface(
        p: *mut c_void,
        slot: c_int,
        out: *mut KinoMacSurfaceDesc,
    ) -> c_int;
    fn kino_gpu_pool_get_linux_dmabuf(
        p: *mut c_void,
        slot: c_int,
        out: *mut KinoLinuxDmabufDesc,
    ) -> c_int;

    fn kino_audio_open(
        path: *const c_char,
        start_secs: c_double,
        out_sample_rate: c_int,
        out_channels: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_audio_open_shared(
        demux: *mut c_void,
        start_secs: c_double,
        out_sample_rate: c_int,
        out_channels: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_audio_read_f32(ctx: *mut c_void, dst: *mut c_float, max_samples: c_int) -> c_int;

    fn kino_audio_close(ctx: *mut c_void);

    fn kino_extract_subtitles(
        path: *const c_char,
        subtitle_index: c_int,
        cb: extern "C" fn(c_double, c_double, *const c_char, *mut c_void),
        user_data: *mut c_void,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> c_int;

    fn kino_extract_bitmap_subtitles(
        path: *const c_char,
        subtitle_index: c_int,
        cb: extern "C" fn(
            c_double,
            c_double,
            c_int,
            c_int,
            c_int,
            c_int,
            c_int,
            c_int,
            *const u8,
            c_int,
            *const u32,
            c_int,
            *mut c_void,
        ),
        user_data: *mut c_void,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> c_int;
}

fn path_to_cstring(path: &Path) -> Result<CString, String> {
    let s = path
        .to_str()
        .ok_or_else(|| format!("Invalid UTF-8 path: {}", path.display()))?;
    CString::new(s).map_err(|_| format!("Path contains null byte: {}", path.display()))
}

fn cbuf_to_string(buf: &[c_char]) -> String {
    unsafe { CStr::from_ptr(buf.as_ptr()) }
        .to_string_lossy()
        .into_owned()
}

fn cbuf_to_opt_string(buf: &[c_char]) -> Option<String> {
    let s = cbuf_to_string(buf);
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

fn cbuf_to_trimmed_opt(buf: &[c_char]) -> Option<String> {
    let s = cbuf_to_string(buf);
    let trimmed = s.trim();
    if trimmed.is_empty() {
        None
    } else {
        Some(trimmed.to_string())
    }
}

fn probe_result_to_media_info(
    path: &Path,
    raw: &KinoProbeResult,
    cover_art: Option<CoverArt>,
) -> MediaInfo {
    let video = if raw.has_video != 0 {
        Some(VideoInfo {
            width: raw.video_width.max(2) as u32,
            height: raw.video_height.max(2) as u32,
            fps: raw.video_fps.clamp(1.0, 240.0),
            codec_name: cbuf_to_string(&raw.video_codec),
            display_aspect: None,
            color_info: raw.video_color.to_video_color_info(),
        })
    } else {
        None
    };

    let audio = if raw.has_audio != 0 {
        Some(AudioInfo {
            codec_name: cbuf_to_string(&raw.audio_codec),
            sample_rate: raw.audio_sample_rate.max(8000) as u32,
            channels: raw.audio_channels.max(1) as u16,
        })
    } else {
        None
    };

    let sub_count = (raw.subtitle_count.max(0) as usize).min(KINO_MAX_SUBS);
    let mut subtitles = Vec::with_capacity(sub_count);
    for sub in &raw.subtitles[..sub_count] {
        subtitles.push(SubtitleStreamInfo {
            subtitle_index: sub.subtitle_index.max(0) as usize,
            codec_name: cbuf_to_string(&sub.codec_name),
            language: cbuf_to_opt_string(&sub.language),
            title: cbuf_to_opt_string(&sub.title),
            is_default: sub.is_default != 0,
            is_bitmap: sub.is_bitmap != 0,
        });
    }

    let duration_secs =
        if raw.has_duration != 0 && raw.duration_secs.is_finite() && raw.duration_secs > 0.0 {
            Some(raw.duration_secs)
        } else {
            None
        };

    let metadata = MediaMetadata {
        title: cbuf_to_trimmed_opt(&raw.meta_title),
        artist: cbuf_to_trimmed_opt(&raw.meta_artist),
        album: cbuf_to_trimmed_opt(&raw.meta_album),
        album_artist: cbuf_to_trimmed_opt(&raw.meta_album_artist),
        year: cbuf_to_trimmed_opt(&raw.meta_date)
            .and_then(|d| MediaMetadata::normalize_year(&d)),
        genre: cbuf_to_trimmed_opt(&raw.meta_genre),
        track: cbuf_to_trimmed_opt(&raw.meta_track),
    };

    MediaInfo {
        path: path.to_path_buf(),
        duration_secs,
        format_name: cbuf_to_string(&raw.format_name),
        video,
        audio,
        subtitles,
        metadata,
        cover_art,
        chapters: Vec::new(),
    }
}

#[cfg(test)]
pub fn probe_file(path: &Path) -> Result<MediaInfo, String> {
    if !path.exists() {
        return Err(format!("File not found: {}", path.display()));
    }
    let c_path = path_to_cstring(path)?;
    let mut raw: KinoProbeResult = unsafe { std::mem::zeroed() };
    let mut err_buf = [0 as c_char; 256];

    let rc = unsafe {
        kino_probe_file(
            c_path.as_ptr(),
            &mut raw,
            err_buf.as_mut_ptr(),
            err_buf.len() as c_int,
        )
    };
    if rc < 0 {
        let msg = cbuf_to_string(&err_buf);
        return Err(if msg.is_empty() {
            "Failed to probe media file.".to_string()
        } else {
            msg
        });
    }

    Ok(probe_result_to_media_info(path, &raw, None))
}

/// Demuxer condiviso (un solo `AVFormatContext` per video + audio).
pub struct DemuxerContext {
    ptr: *mut c_void,
}

unsafe impl Send for DemuxerContext {}
unsafe impl Sync for DemuxerContext {}

impl DemuxerContext {
    pub fn open(
        path: &Path,
        start_secs: f64,
        want_video: bool,
        want_audio: bool,
    ) -> Result<Self, String> {
        let c_path = path_to_cstring(path)?;
        let mut err_buf = [0 as c_char; 256];
        let ptr = unsafe {
            kino_demuxer_open(
                c_path.as_ptr(),
                start_secs,
                if want_video { 1 } else { 0 },
                if want_audio { 1 } else { 0 },
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if ptr.is_null() {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to open media demuxer.".to_string()
            } else {
                msg
            });
        }
        Ok(Self { ptr })
    }

    /// Apre il demuxer ed estrae i metadati in un solo passaggio (evita la doppia apertura di FFmpeg).
    pub fn open_and_probe(path: &Path, start_secs: f64) -> Result<(Self, MediaInfo), String> {
        if !path.exists() {
            return Err(format!("File not found: {}", path.display()));
        }
        let demux = Self::open(path, start_secs, true, true)?;
        let mut raw: KinoProbeResult = unsafe { std::mem::zeroed() };
        let mut err_buf = [0 as c_char; 256];
        let rc = unsafe {
            kino_demuxer_probe(
                demux.ptr,
                &mut raw,
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if rc < 0 {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to probe media file.".to_string()
            } else {
                msg
            });
        }
        let cover_art = if raw.has_cover_art != 0 {
            let mut rgba_ptr: *mut u8 = std::ptr::null_mut();
            let mut w: c_int = 0;
            let mut h: c_int = 0;
            let cov_rc = unsafe {
                kino_demuxer_extract_cover(demux.ptr, 1024, &mut rgba_ptr, &mut w, &mut h)
            };
            if cov_rc == 0 && !rgba_ptr.is_null() && w > 0 && h > 0 {
                let len = (w as usize) * (h as usize) * 4;
                let bytes = unsafe { std::slice::from_raw_parts(rgba_ptr, len) }.to_vec();
                unsafe { kino_free_buffer(rgba_ptr) };
                CoverArt::from_rgba(w as u32, h as u32, bytes)
            } else {
                if !rgba_ptr.is_null() {
                    unsafe { kino_free_buffer(rgba_ptr) };
                }
                None
            }
        } else {
            None
        };
        let mut info = probe_result_to_media_info(path, &raw, cover_art);
        info.chapters = demux.read_chapters(info.duration_secs);
        if let Some(v) = info.video.as_mut() {
            let dar = unsafe { kino_demuxer_display_aspect(demux.ptr) };
            if dar.is_finite() && dar > 0.1 && dar < 10.0 {
                v.display_aspect = Some(dar);
            }
        }
        Ok((demux, info))
    }

    /// Legge i capitoli del contenitore (MKV/MP4/...) ordinati, con fine sempre valorizzata.
    fn read_chapters(&self, duration: Option<f64>) -> Vec<Chapter> {
        let count = unsafe { kino_demuxer_chapter_count(self.ptr) }.clamp(0, 4096);
        let mut chapters = Vec::with_capacity(count as usize);
        for idx in 0..count {
            let mut start: c_double = 0.0;
            let mut end: c_double = -1.0;
            let mut title = [0 as c_char; 256];
            let rc = unsafe {
                kino_demuxer_chapter_info(
                    self.ptr,
                    idx,
                    &mut start,
                    &mut end,
                    title.as_mut_ptr(),
                    title.len() as c_int,
                )
            };
            if rc != 0 || !start.is_finite() {
                continue;
            }
            chapters.push(Chapter {
                start_secs: start.max(0.0),
                end_secs: end,
                title: cbuf_to_string(&title).trim().to_string(),
            });
        }
        normalize_chapters(chapters, duration)
    }
}

/// Ordina i capitoli, scarta duplicati e completa fine/titoli mancanti.
pub fn normalize_chapters(mut chapters: Vec<Chapter>, duration: Option<f64>) -> Vec<Chapter> {
    chapters.sort_by(|a, b| a.start_secs.total_cmp(&b.start_secs));
    chapters.dedup_by(|b, a| (b.start_secs - a.start_secs).abs() < 0.05);
    if let Some(d) = duration {
        chapters.retain(|c| c.start_secs < d);
    }
    let n = chapters.len();
    for i in 0..n {
        let next_start = chapters.get(i + 1).map(|c| c.start_secs);
        let c = &mut chapters[i];
        let fallback_end = next_start.or(duration).unwrap_or(c.start_secs);
        if !c.end_secs.is_finite() || c.end_secs <= c.start_secs {
            c.end_secs = fallback_end;
        }
        if let Some(ns) = next_start {
            c.end_secs = c.end_secs.min(ns);
        }
        if c.title.is_empty() {
            c.title = format!("Chapter {}", i + 1);
        }
    }
    // Un singolo capitolo che copre tutto il file non aggiunge informazioni utili.
    if n == 1 {
        chapters.clear();
    }
    chapters
}

/// Decoder dedicato alle anteprime della timeline (apre il file separatamente dal player).
pub struct ThumbContext {
    ptr: *mut c_void,
    width: u32,
    height: u32,
}

unsafe impl Send for ThumbContext {}

impl ThumbContext {
    pub fn open(path: &Path, max_w: u32, max_h: u32) -> Result<Self, String> {
        let c_path = path_to_cstring(path)?;
        let mut err_buf = [0 as c_char; 256];
        let ptr = unsafe {
            kino_thumb_open(
                c_path.as_ptr(),
                max_w as c_int,
                max_h as c_int,
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if ptr.is_null() {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to open thumbnail decoder.".to_string()
            } else {
                msg
            });
        }
        let mut w: c_int = 0;
        let mut h: c_int = 0;
        unsafe { kino_thumb_size(ptr, &mut w, &mut h) };
        Ok(Self {
            ptr,
            width: w.max(0) as u32,
            height: h.max(0) as u32,
        })
    }

    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Decodifica il keyframe più vicino a `secs`. Ritorna `(rgba, pts)` oppure `None`.
    pub fn grab(&mut self, secs: f64) -> Option<(Vec<u8>, f64)> {
        let len = (self.width as usize) * (self.height as usize) * 4;
        if len == 0 {
            return None;
        }
        let mut buf = vec![0u8; len];
        let mut pts: c_double = secs;
        let rc = unsafe {
            kino_thumb_grab(self.ptr, secs, buf.as_mut_ptr(), len as c_int, &mut pts)
        };
        (rc == 1).then_some((buf, pts))
    }
}

impl Drop for ThumbContext {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_thumb_close(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

impl Drop for DemuxerContext {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_demuxer_release(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

/// Mantiene vivi il `ID3D11Device` e gli slot texture RGBA finché il renderer OpenGL non li deregistra.
pub struct GpuPool {
    ptr: *mut c_void,
    interop_failed: AtomicBool,
}

unsafe impl Send for GpuPool {}
unsafe impl Sync for GpuPool {}

#[allow(dead_code)]
pub struct GpuPoolGuard<'a>(&'a GpuPool);

impl Drop for GpuPoolGuard<'_> {
    fn drop(&mut self) {
        if !self.0.ptr.is_null() {
            unsafe { kino_gpu_pool_unlock(self.0.ptr) };
        }
    }
}

impl GpuPool {
    #[allow(dead_code)]
    pub fn lock(&self) -> GpuPoolGuard<'_> {
        if !self.ptr.is_null() {
            unsafe { kino_gpu_pool_lock(self.ptr) };
        }
        GpuPoolGuard(self)
    }

    pub fn mark_interop_failed(&self) {
        self.interop_failed.store(true, Ordering::Release);
    }

    pub fn is_interop_failed(&self) -> bool {
        self.interop_failed.load(Ordering::Acquire)
    }

    #[allow(dead_code)]
    pub fn d3d_device(&self) -> *mut c_void {
        unsafe { kino_gpu_pool_device(self.ptr) }
    }

    #[allow(dead_code)]
    pub fn d3d_texture(&self, slot: usize) -> *mut c_void {
        unsafe { kino_gpu_pool_texture(self.ptr, slot as c_int) }
    }

    #[cfg(target_os = "windows")]
    pub fn adapter_luid(&self) -> i64 {
        unsafe { kino_gpu_pool_adapter_luid(self.ptr) }
    }

    #[cfg(target_os = "windows")]
    pub(crate) fn raw_ptr(&self) -> *mut c_void {
        self.ptr
    }

    #[allow(dead_code)]
    pub fn macos_surface(&self, slot: usize) -> Option<KinoMacSurfaceDesc> {
        let mut out: KinoMacSurfaceDesc = unsafe { std::mem::zeroed() };
        let rc = unsafe { kino_gpu_pool_get_macos_surface(self.ptr, slot as c_int, &mut out) };
        if rc == 0 && !out.iosurface.is_null() {
            Some(out)
        } else {
            None
        }
    }

    #[allow(dead_code)]
    pub fn linux_dmabuf(&self, slot: usize) -> Option<KinoLinuxDmabufDesc> {
        let mut out: KinoLinuxDmabufDesc = unsafe { std::mem::zeroed() };
        let rc = unsafe { kino_gpu_pool_get_linux_dmabuf(self.ptr, slot as c_int, &mut out) };
        if rc == 0 && out.y_fd >= 0 && out.uv_fd >= 0 {
            Some(out)
        } else {
            None
        }
    }
}

impl Drop for GpuPool {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_gpu_pool_release(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

/// Renderer D3D11 puro-3D isolato sul thread OpenGL per convertire i frame NV12/P010
/// condivisi dal decoder D3D11VA in una singola texture RGBA8 registrabile via WGL.
#[cfg(target_os = "windows")]
pub struct WinInterop {
    ptr: *mut c_void,
}

#[cfg(target_os = "windows")]
unsafe impl Send for WinInterop {}

#[cfg(target_os = "windows")]
impl WinInterop {
    pub fn create(adapter_luid: i64) -> Option<Self> {
        let ptr = unsafe { kino_win_interop_create(adapter_luid) };
        if ptr.is_null() {
            None
        } else {
            Some(Self { ptr })
        }
    }

    pub fn device(&self) -> *mut c_void {
        unsafe { kino_win_interop_device(self.ptr) }
    }

    pub fn adapter_luid(&self) -> i64 {
        unsafe { kino_win_interop_luid(self.ptr) }
    }

    pub fn output_texture(&self) -> *mut c_void {
        unsafe { kino_win_interop_output_texture(self.ptr) }
    }

    pub fn needs_resize(&self, pool: &GpuPool) -> Option<(i32, i32, bool)> {
        let mut out_w: c_int = 0;
        let mut out_h: c_int = 0;
        let rc = unsafe {
            kino_win_interop_needs_resize(self.ptr, pool.raw_ptr(), &mut out_w, &mut out_h)
        };
        if rc < 0 {
            None
        } else {
            Some((out_w, out_h, rc != 0))
        }
    }

    pub fn ensure_output(&mut self, out_w: i32, out_h: i32) -> bool {
        unsafe { kino_win_interop_ensure_output(self.ptr, out_w as c_int, out_h as c_int) == 0 }
    }

    pub fn convert(&mut self, pool: &GpuPool, slot: usize, tone_map_mode: i32) -> bool {
        unsafe {
            kino_win_interop_convert(
                self.ptr,
                pool.raw_ptr(),
                slot as c_int,
                tone_map_mode as c_int,
            ) == 0
        }
    }

    pub fn release_slots(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_win_interop_release_slots(self.ptr) };
        }
    }
}

#[cfg(target_os = "windows")]
impl Drop for WinInterop {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_win_interop_destroy(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

pub enum VideoReadOutcome {
    GpuFrame(f64, VideoColorInfo),
    NeedCpuBuffer,
    NeedEarlierSeek,
    Eof,
}

pub enum CpuReadOutcome {
    Frame(f64, VideoColorInfo),
    NeedEarlierSeek,
    Eof,
}

pub struct VideoContext {
    ptr: *mut c_void,
}

unsafe impl Send for VideoContext {}

impl VideoContext {
    pub fn open(
        path: &Path,
        start_secs: f64,
        out_w: u32,
        out_h: u32,
        use_hw: bool,
        enable_gpu_out: bool,
    ) -> Result<Self, String> {
        let c_path = path_to_cstring(path)?;
        let mut err_buf = [0 as c_char; 256];
        let ptr = unsafe {
            kino_video_open(
                c_path.as_ptr(),
                start_secs,
                out_w as c_int,
                out_h as c_int,
                if use_hw { 1 } else { 0 },
                if enable_gpu_out { 1 } else { 0 },
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if ptr.is_null() {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to open video decoder.".to_string()
            } else {
                msg
            });
        }
        Ok(Self { ptr })
    }

    pub fn open_shared(
        demux: &DemuxerContext,
        start_secs: f64,
        out_w: u32,
        out_h: u32,
        use_hw: bool,
        enable_gpu_out: bool,
    ) -> Result<Self, String> {
        let mut err_buf = [0 as c_char; 256];
        let ptr = unsafe {
            kino_video_open_shared(
                demux.ptr,
                start_secs,
                out_w as c_int,
                out_h as c_int,
                if use_hw { 1 } else { 0 },
                if enable_gpu_out { 1 } else { 0 },
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if ptr.is_null() {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to open video decoder.".to_string()
            } else {
                msg
            });
        }
        Ok(Self { ptr })
    }

    pub fn gpu_pool(&self) -> Option<Arc<GpuPool>> {
        let p = unsafe { kino_video_get_gpu_pool(self.ptr) };
        if p.is_null() {
            None
        } else {
            Some(Arc::new(GpuPool {
                ptr: p,
                interop_failed: AtomicBool::new(false),
            }))
        }
    }

    #[allow(dead_code)]
    pub fn hw_backend(&self) -> Option<String> {
        let p = unsafe { kino_video_hw_backend(self.ptr) };
        if p.is_null() {
            None
        } else {
            Some(unsafe { CStr::from_ptr(p) }.to_string_lossy().into_owned())
        }
    }

    pub fn set_seek_before(&mut self, before_pts: f64, allow_first: bool) {
        unsafe {
            kino_video_set_seek_before(self.ptr, before_pts, if allow_first { 1 } else { 0 });
        }
    }

    pub fn read_gpu(&mut self, slot: usize, min_pts: f64) -> Result<VideoReadOutcome, String> {
        let mut pts: c_double = 0.0;
        let mut color = KinoColorInfo::default();
        let rc = unsafe {
            kino_video_read_frame(
                self.ptr,
                slot as c_int,
                std::ptr::null_mut(),
                0,
                min_pts,
                &mut pts,
                &mut color,
            )
        };
        match rc {
            2 => Ok(VideoReadOutcome::GpuFrame(pts, color.to_video_color_info())),
            0 => Ok(VideoReadOutcome::Eof),
            -2 => Ok(VideoReadOutcome::NeedCpuBuffer),
            -3 => Ok(VideoReadOutcome::NeedEarlierSeek),
            other => Err(format!("Video decode error ({other})")),
        }
    }

    /// Legge il prossimo frame CPU (NV12 8-bit o P010 10-bit se il buffer è abbastanza grande) con `pts >= min_pts`.
    pub fn read_cpu_frame(
        &mut self,
        dst: &mut [u8],
        min_pts: f64,
    ) -> Result<Option<(f64, VideoColorInfo)>, String> {
        match self.read_cpu_frame_ex(dst, min_pts)? {
            CpuReadOutcome::Frame(pts, color) => Ok(Some((pts, color))),
            CpuReadOutcome::NeedEarlierSeek | CpuReadOutcome::Eof => Ok(None),
        }
    }

    pub fn read_cpu_frame_ex(
        &mut self,
        dst: &mut [u8],
        min_pts: f64,
    ) -> Result<CpuReadOutcome, String> {
        let mut pts: c_double = 0.0;
        let mut color = KinoColorInfo::default();
        let rc = unsafe {
            kino_video_read_frame(
                self.ptr,
                -1,
                dst.as_mut_ptr(),
                dst.len() as c_int,
                min_pts,
                &mut pts,
                &mut color,
            )
        };
        if rc > 0 {
            Ok(CpuReadOutcome::Frame(pts, color.to_video_color_info()))
        } else if rc == 0 {
            Ok(CpuReadOutcome::Eof)
        } else if rc == -3 {
            Ok(CpuReadOutcome::NeedEarlierSeek)
        } else {
            Err(format!("Video decode error ({rc})"))
        }
    }
}

impl Drop for VideoContext {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_video_close(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

pub struct AudioContext {
    ptr: *mut c_void,
}

unsafe impl Send for AudioContext {}

impl AudioContext {
    #[allow(dead_code)]
    pub fn open(
        path: &Path,
        start_secs: f64,
        out_sample_rate: u32,
        out_channels: u16,
    ) -> Result<Self, String> {
        let c_path = path_to_cstring(path)?;
        let mut err_buf = [0 as c_char; 256];
        let ptr = unsafe {
            kino_audio_open(
                c_path.as_ptr(),
                start_secs,
                out_sample_rate as c_int,
                out_channels as c_int,
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if ptr.is_null() {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to open audio decoder.".to_string()
            } else {
                msg
            });
        }
        Ok(Self { ptr })
    }

    pub fn open_shared(
        demux: &DemuxerContext,
        start_secs: f64,
        out_sample_rate: u32,
        out_channels: u16,
    ) -> Result<Self, String> {
        let mut err_buf = [0 as c_char; 256];
        let ptr = unsafe {
            kino_audio_open_shared(
                demux.ptr,
                start_secs,
                out_sample_rate as c_int,
                out_channels as c_int,
                err_buf.as_mut_ptr(),
                err_buf.len() as c_int,
            )
        };
        if ptr.is_null() {
            let msg = cbuf_to_string(&err_buf);
            return Err(if msg.is_empty() {
                "Failed to open audio decoder.".to_string()
            } else {
                msg
            });
        }
        Ok(Self { ptr })
    }

    /// Legge campioni f32 interleaved in `dst`. Ritorna il numero di campioni letti (0 = EOF).
    pub fn read_f32(&mut self, dst: &mut [f32]) -> Result<usize, String> {
        let rc = unsafe { kino_audio_read_f32(self.ptr, dst.as_mut_ptr(), dst.len() as c_int) };
        if rc >= 0 {
            Ok(rc as usize)
        } else {
            Err(format!("Audio decode error ({rc})"))
        }
    }
}

impl Drop for AudioContext {
    fn drop(&mut self) {
        if !self.ptr.is_null() {
            unsafe { kino_audio_close(self.ptr) };
            self.ptr = std::ptr::null_mut();
        }
    }
}

pub fn extract_subtitles(
    path: &Path,
    subtitle_index: usize,
) -> Result<Vec<(f64, f64, String)>, String> {
    extern "C" fn on_cue(
        start_secs: c_double,
        end_secs: c_double,
        text: *const c_char,
        user_data: *mut c_void,
    ) {
        if text.is_null() || user_data.is_null() {
            return;
        }
        let cues = unsafe { &mut *(user_data as *mut Vec<(f64, f64, String)>) };
        let s = unsafe { CStr::from_ptr(text) }
            .to_string_lossy()
            .into_owned();
        if !s.is_empty() {
            cues.push((start_secs, end_secs, s));
        }
    }

    let c_path = path_to_cstring(path)?;
    let mut cues: Vec<(f64, f64, String)> = Vec::new();
    let mut err_buf = [0 as c_char; 256];
    let rc = unsafe {
        kino_extract_subtitles(
            c_path.as_ptr(),
            subtitle_index as c_int,
            on_cue,
            (&mut cues as *mut Vec<(f64, f64, String)>).cast(),
            err_buf.as_mut_ptr(),
            err_buf.len() as c_int,
        )
    };
    if rc < 0 {
        let msg = cbuf_to_string(&err_buf);
        return Err(if msg.is_empty() {
            "Could not extract subtitle track.".to_string()
        } else {
            msg
        });
    }
    Ok(cues)
}

#[derive(Debug, Clone)]
pub struct RawBitmapSubtitleRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub palette: Vec<[u8; 4]>,
    pub rle_indices: Vec<u8>,
}

#[derive(Debug, Clone)]
pub struct RawBitmapSubtitleEvent {
    pub start_secs: f64,
    pub end_secs: f64,
    pub canvas_w: u32,
    pub canvas_h: u32,
    pub is_new_packet: bool,
    pub rect: Option<RawBitmapSubtitleRect>,
}

pub fn extract_bitmap_subtitles(
    path: &Path,
    subtitle_index: usize,
) -> Result<Vec<RawBitmapSubtitleEvent>, String> {
    extern "C" fn on_rect(
        start_secs: c_double,
        end_secs: c_double,
        canvas_w: c_int,
        canvas_h: c_int,
        x: c_int,
        y: c_int,
        w: c_int,
        h: c_int,
        indices: *const u8,
        stride: c_int,
        palette: *const u32,
        is_new_packet: c_int,
        user_data: *mut c_void,
    ) {
        if user_data.is_null() {
            return;
        }
        let events = unsafe { &mut *(user_data as *mut Vec<RawBitmapSubtitleEvent>) };
        let cw = canvas_w.max(0) as u32;
        let ch = canvas_h.max(0) as u32;

        if w <= 0 || h <= 0 || indices.is_null() || palette.is_null() || stride < w {
            events.push(RawBitmapSubtitleEvent {
                start_secs,
                end_secs,
                canvas_w: cw,
                canvas_h: ch,
                is_new_packet: true,
                rect: None,
            });
            return;
        }

        let pal_slice = unsafe { std::slice::from_raw_parts(palette, 256) };
        let mut rgba_pal = Vec::with_capacity(256);
        for &p in pal_slice {
            rgba_pal.push([
                ((p >> 16) & 0xFF) as u8,
                ((p >> 8) & 0xFF) as u8,
                (p & 0xFF) as u8,
                ((p >> 24) & 0xFF) as u8,
            ]);
        }

        let w_us = w as usize;
        let h_us = h as usize;
        let stride_us = stride as usize;
        let mut rle = Vec::with_capacity((w_us * h_us) / 4);
        let mut cur_val: Option<u8> = None;
        let mut cur_run: u8 = 0;

        for row in 0..h_us {
            let row_slice = unsafe {
                std::slice::from_raw_parts(indices.add(row * stride_us), w_us)
            };
            for &px in row_slice {
                match cur_val {
                    Some(v) if v == px && cur_run < u8::MAX => {
                        cur_run += 1;
                    }
                    Some(v) => {
                        rle.push(cur_run);
                        rle.push(v);
                        cur_val = Some(px);
                        cur_run = 1;
                    }
                    None => {
                        cur_val = Some(px);
                        cur_run = 1;
                    }
                }
            }
        }
        if let Some(v) = cur_val {
            rle.push(cur_run);
            rle.push(v);
        }

        events.push(RawBitmapSubtitleEvent {
            start_secs,
            end_secs,
            canvas_w: cw,
            canvas_h: ch,
            is_new_packet: is_new_packet != 0,
            rect: Some(RawBitmapSubtitleRect {
                x,
                y,
                width: w as u32,
                height: h as u32,
                palette: rgba_pal,
                rle_indices: rle,
            }),
        });
    }

    let c_path = path_to_cstring(path)?;
    let mut events: Vec<RawBitmapSubtitleEvent> = Vec::new();
    let mut err_buf = [0 as c_char; 256];
    let rc = unsafe {
        kino_extract_bitmap_subtitles(
            c_path.as_ptr(),
            subtitle_index as c_int,
            on_rect,
            (&mut events as *mut Vec<RawBitmapSubtitleEvent>).cast(),
            err_buf.as_mut_ptr(),
            err_buf.len() as c_int,
        )
    };
    if rc < 0 {
        let msg = cbuf_to_string(&err_buf);
        return Err(if msg.is_empty() {
            "Could not extract bitmap subtitle track.".to_string()
        } else {
            msg
        });
    }
    Ok(events)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::hidden_command;

    #[test]
    fn normalize_chapters_sorts_dedups_and_fills_defaults() {
        let raw = vec![
            Chapter { start_secs: 60.0, end_secs: -1.0, title: "".into() },
            Chapter { start_secs: 0.0, end_secs: 60.0, title: "Intro".into() },
            Chapter { start_secs: 60.01, end_secs: 120.0, title: "Dup".into() },
            Chapter { start_secs: 180.0, end_secs: 200.0, title: "Out".into() },
        ];
        let out = normalize_chapters(raw, Some(120.0));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].title, "Intro");
        assert_eq!(out[0].start_secs, 0.0);
        assert_eq!(out[0].end_secs, 60.0);
        assert_eq!(out[1].title, "Chapter 2");
        assert_eq!(out[1].start_secs, 60.0);
        assert_eq!(out[1].end_secs, 120.0);

        let single = vec![Chapter { start_secs: 0.0, end_secs: 60.0, title: "Only".into() }];
        assert!(normalize_chapters(single, Some(60.0)).is_empty());
    }

    #[test]
    fn chapters_and_thumbnails_roundtrip_mkv_and_mp4() {
        let tmp = std::env::temp_dir().join(format!("kino_ch_thumb_{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp);
        let meta = tmp.join("chapters.ffmeta");
        std::fs::write(
            &meta,
            ";FFMETADATA1\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=0\nEND=2000\ntitle=Opening\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=2000\nEND=4000\ntitle=Middle\n\
             [CHAPTER]\nTIMEBASE=1/1000\nSTART=4000\nEND=6000\ntitle=Ending\n",
        )
        .expect("write ffmetadata");

        for ext in ["mkv", "mp4"] {
            let out_path = tmp.join(format!("sample.{ext}"));
            let status = hidden_command("ffmpeg")
                .args([
                    "-y",
                    "-f", "lavfi",
                    "-i", "testsrc2=size=320x180:rate=25:duration=6",
                    "-i", meta.to_str().unwrap(),
                    "-map_metadata", "1",
                    "-map_chapters", "1",
                    "-c:v", "libx264",
                    "-g", "25",
                    "-pix_fmt", "yuv420p",
                    out_path.to_str().unwrap(),
                ])
                .status()
                .expect("ffmpeg richiesto per test capitoli/miniature");
            assert!(status.success(), "ffmpeg failed for {ext}");

            let (_demux, info) =
                DemuxerContext::open_and_probe(&out_path, 0.0).expect("open_and_probe");
            assert_eq!(info.chapters.len(), 3, "expected 3 chapters in {ext}");
            assert_eq!(info.chapters[0].title, "Opening");
            assert_eq!(info.chapters[1].title, "Middle");
            assert_eq!(info.chapters[2].title, "Ending");
            assert!((info.chapters[1].start_secs - 2.0).abs() < 0.1);
            assert!(info.video.as_ref().and_then(|v| v.display_aspect).is_some());

            let mut thumb = ThumbContext::open(&out_path, 224, 160).expect("ThumbContext::open");
            let (tw, th) = thumb.size();
            assert!(tw >= 16 && tw <= 224 && th >= 16 && th <= 160);
            let (rgba, _pts) = thumb.grab(3.0).expect("thumb.grab(3.0)");
            assert_eq!(rgba.len(), (tw as usize) * (th as usize) * 4);
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }
}
