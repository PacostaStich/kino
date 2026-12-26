use crate::audio::{MAX_SPEED, MIN_SPEED};
use crate::ffmpeg_ffi::VideoContext;
use crate::probe::VideoInfo;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError};
use std::sync::Arc;
use std::thread::{self, JoinHandle};

const MAX_DISPLAY_FPS: f64 = 60.0;
const FAST_SPEED_MAX_DISPLAY_FPS: f64 = 30.0;

/// Calcola il framerate (nel tempo del media) da produrre per evitare di
/// decodificare/caricare più frame reali di quanti lo schermo possa mostrare.
pub fn effective_media_fps(source_fps: f64, speed: f64) -> f64 {
    let source = source_fps.clamp(1.0, 240.0);
    let spd = speed.clamp(MIN_SPEED, MAX_SPEED);
    let display_cap = if spd >= 2.0 - 1e-4 {
        FAST_SPEED_MAX_DISPLAY_FPS
    } else {
        MAX_DISPLAY_FPS
    };
    let target_display_fps = source.min(display_cap);
    source.min(target_display_fps / spd).max(1.0)
}

/// Mantiene la risoluzione nativa del video (garantendo dimensioni pari per NV12)
/// e scala solo se supera il limite hardware della texture GPU (`max_texture_side`).
pub fn compute_decode_dimensions(
    width: u32,
    height: u32,
    max_texture_side: Option<u32>,
) -> (u32, u32, bool) {
    let even_w = ((width + 1) / 2) * 2;
    let even_h = ((height + 1) / 2) * 2;
    let Some(limit) = max_texture_side.filter(|&l| l >= 2) else {
        let needs_scale = even_w != width || even_h != height;
        return (even_w.max(2), even_h.max(2), needs_scale);
    };
    let max_dim = width.max(height);
    if max_dim <= limit {
        let needs_scale = even_w != width || even_h != height;
        return (even_w.max(2), even_h.max(2), needs_scale);
    }
    let scale = (limit as f64) / (max_dim as f64);
    let even_limit = ((limit / 2) * 2).max(2);
    let round_even = |v: f64| -> u32 {
        let r = v.round() as u32;
        (((r + 1) / 2) * 2).clamp(2, even_limit)
    };
    (
        round_even((width as f64) * scale),
        round_even((height as f64) * scale),
        true,
    )
}

pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    /// Frame in formato NV12 (piano Y: `width * height`, piano UV: `width * height / 2`).
    pub nv12: Vec<u8>,
    pub pts_secs: f64,
    recycle: Option<SyncSender<Vec<u8>>>,
}

impl Drop for VideoFrame {
    fn drop(&mut self) {
        if let Some(tx) = self.recycle.take() {
            let buf = std::mem::take(&mut self.nv12);
            if !buf.is_empty() {
                let _ = tx.try_send(buf);
            }
        }
    }
}

pub struct VideoDecoder {
    rx: Receiver<VideoFrame>,
    stop_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl VideoDecoder {
    pub fn start(
        path: &Path,
        info: &VideoInfo,
        start_secs: f64,
        speed: f64,
        max_texture_side: Option<u32>,
    ) -> Result<Self, String> {
        let (out_w, out_h, _) =
            compute_decode_dimensions(info.width, info.height, max_texture_side);
        let width = out_w as usize;
        let height = out_h as usize;
        let frame_bytes = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(3))
            .map(|n| n / 2)
            .ok_or_else(|| "Video frame dimensions overflow buffer size.".to_string())?;
        let media_fps = effective_media_fps(info.fps, speed);
        let step_secs = if media_fps + 0.01 < info.fps {
            1.0 / media_fps
        } else {
            0.0
        };

        let mut ctx = VideoContext::open(path, start_secs, out_w, out_h, true)?;

        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(2);
        let (free_tx, free_rx) = mpsc::sync_channel::<Vec<u8>>(4);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);

        let worker = thread::spawn(move || {
            let mut next_min_pts = start_secs.max(0.0);

            while !stop_clone.load(Ordering::Relaxed) {
                let mut buf = match free_rx.try_recv() {
                    Ok(mut recycled) if recycled.len() == frame_bytes => {
                        recycled.resize(frame_bytes, 0);
                        recycled
                    }
                    _ => vec![0u8; frame_bytes],
                };

                match ctx.read_nv12(&mut buf, next_min_pts) {
                    Ok(Some(pts)) => {
                        if step_secs > 0.0 {
                            next_min_pts = pts + step_secs;
                        }
                        let frame = VideoFrame {
                            width,
                            height,
                            nv12: buf,
                            pts_secs: pts,
                            recycle: Some(free_tx.clone()),
                        };
                        if tx.send(frame).is_err() {
                            break;
                        }
                    }
                    Ok(None) | Err(_) => break,
                }
            }
        });

        Ok(Self {
            rx,
            stop_flag,
            worker: Some(worker),
        })
    }

    pub fn try_recv(&self) -> Result<VideoFrame, TryRecvError> {
        self.rx.try_recv()
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        // Svuota il canale per sbloccare un eventuale `tx.send()` sul worker
        while self.rx.try_recv().is_ok() {}
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for VideoDecoder {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn computes_effective_media_fps_across_speeds() {
        assert!((effective_media_fps(60.0, 0.5) - 60.0).abs() < 1e-6);
        assert!((effective_media_fps(60.0, 1.0) - 60.0).abs() < 1e-6);
        assert!((effective_media_fps(60.0, 1.5) - 40.0).abs() < 1e-6);
        assert!((effective_media_fps(60.0, 2.0) - 15.0).abs() < 1e-6);
        assert!((effective_media_fps(60.0, 4.0) - 7.5).abs() < 1e-6);
        assert!((effective_media_fps(30.0, 2.0) - 15.0).abs() < 1e-6);
        assert!((effective_media_fps(30.0, 4.0) - 7.5).abs() < 1e-6);
        assert!((effective_media_fps(24.0, 4.0) - 6.0).abs() < 1e-6);
    }

    #[test]
    fn keeps_native_resolution_and_clamps_only_above_gpu_limit() {
        assert_eq!(compute_decode_dimensions(3840, 2160, None), (3840, 2160, false));
        assert_eq!(compute_decode_dimensions(3840, 2160, Some(8192)), (3840, 2160, false));
        assert_eq!(compute_decode_dimensions(2560, 1440, Some(16384)), (2560, 1440, false));
        assert_eq!(compute_decode_dimensions(7680, 4320, Some(4096)), (4096, 2304, true));
        assert_eq!(compute_decode_dimensions(2160, 3840, Some(2048)), (1152, 2048, true));
        assert_eq!(compute_decode_dimensions(853, 480, None), (854, 480, true));
    }
}
