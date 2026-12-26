use crate::probe::{AudioInfo, MediaInfo, SubtitleStreamInfo, VideoInfo};
use std::ffi::{c_char, c_double, c_float, c_int, c_void, CStr, CString};
use std::path::Path;

const KINO_MAX_SUBS: usize = 32;

#[repr(C)]
struct KinoProbeSub {
    subtitle_index: c_int,
    is_default: c_int,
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
}

extern "C" {
    fn kino_probe_file(
        path: *const c_char,
        out: *mut KinoProbeResult,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> c_int;

    fn kino_video_open(
        path: *const c_char,
        start_secs: c_double,
        out_w: c_int,
        out_h: c_int,
        use_hw: c_int,
        err_buf: *mut c_char,
        err_len: c_int,
    ) -> *mut c_void;

    fn kino_video_read_nv12(
        ctx: *mut c_void,
        dst_nv12: *mut u8,
        dst_len: c_int,
        min_pts: c_double,
        out_pts: *mut c_double,
    ) -> c_int;

    fn kino_video_close(ctx: *mut c_void);

    fn kino_audio_open(
        path: *const c_char,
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
        });
    }

    let duration_secs = if raw.has_duration != 0 && raw.duration_secs.is_finite() && raw.duration_secs > 0.0 {
        Some(raw.duration_secs)
    } else {
        None
    };

    Ok(MediaInfo {
        path: path.to_path_buf(),
        duration_secs,
        format_name: cbuf_to_string(&raw.format_name),
        video,
        audio,
        subtitles,
    })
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

    /// Legge il prossimo frame NV12 con `pts >= min_pts`. Ritorna `Ok(Some(pts))`, `Ok(None)` su EOF.
    pub fn read_nv12(&mut self, dst: &mut [u8], min_pts: f64) -> Result<Option<f64>, String> {
        let mut pts: c_double = 0.0;
        let rc = unsafe {
            kino_video_read_nv12(
                self.ptr,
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
