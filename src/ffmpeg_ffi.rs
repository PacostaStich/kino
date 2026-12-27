use crate::probe::{AudioInfo, CoverArt, MediaInfo, MediaMetadata, SubtitleStreamInfo, VideoInfo};
use std::ffi::{c_char, c_double, c_float, c_int, c_void, CStr, CString};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const KINO_MAX_SUBS: usize = 32;
pub const KINO_GPU_SLOTS: usize = 4;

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

    fn kino_video_read_frame(
        ctx: *mut c_void,
        gpu_slot: c_int,
        dst_nv12: *mut u8,
        dst_len: c_int,
        min_pts: c_double,
        out_pts: *mut c_double,
    ) -> c_int;

    fn kino_video_close(ctx: *mut c_void);

    fn kino_gpu_pool_lock(p: *mut c_void);
    fn kino_gpu_pool_unlock(p: *mut c_void);
    fn kino_gpu_pool_release(p: *mut c_void);
    fn kino_gpu_pool_device(p: *mut c_void) -> *mut c_void;
    fn kino_gpu_pool_texture(p: *mut c_void, slot: c_int) -> *mut c_void;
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
        Ok((demux, probe_result_to_media_info(path, &raw, cover_art)))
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

pub struct GpuPoolGuard<'a>(&'a GpuPool);

impl Drop for GpuPoolGuard<'_> {
    fn drop(&mut self) {
        if !self.0.ptr.is_null() {
            unsafe { kino_gpu_pool_unlock(self.0.ptr) };
        }
    }
}

impl GpuPool {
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

pub enum VideoReadOutcome {
    GpuFrame(f64),
    NeedCpuBuffer,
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

    pub fn read_gpu(&mut self, slot: usize, min_pts: f64) -> Result<VideoReadOutcome, String> {
        let mut pts: c_double = 0.0;
        let rc = unsafe {
            kino_video_read_frame(
                self.ptr,
                slot as c_int,
                std::ptr::null_mut(),
                0,
                min_pts,
                &mut pts,
            )
        };
        match rc {
            2 => Ok(VideoReadOutcome::GpuFrame(pts)),
            0 => Ok(VideoReadOutcome::Eof),
            -2 => Ok(VideoReadOutcome::NeedCpuBuffer),
            other => Err(format!("Video decode error ({other})")),
        }
    }

    /// Legge il prossimo frame NV12 con `pts >= min_pts`. Ritorna `Ok(Some(pts))`, `Ok(None)` su EOF.
    pub fn read_nv12(&mut self, dst: &mut [u8], min_pts: f64) -> Result<Option<f64>, String> {
        let mut pts: c_double = 0.0;
        let rc = unsafe {
            kino_video_read_frame(
                self.ptr,
                -1,
                dst.as_mut_ptr(),
                dst.len() as c_int,
                min_pts,
                &mut pts,
            )
        };
        if rc > 0 {
            Ok(Some(pts))
        } else if rc == 0 {
            Ok(None)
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
