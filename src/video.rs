use crate::audio::{MAX_SPEED, MIN_SPEED};
use crate::ffmpeg_ffi::{
    CpuReadOutcome, DemuxerContext, GpuPool, VideoContext, VideoReadOutcome, KINO_GPU_SLOTS,
};
use crate::probe::{VideoColorInfo, VideoInfo};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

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

/// Decide se attivare la decodifica hardware per la risoluzione e piattaforma corrente.
pub fn should_use_hw_decode(
    hardware_acceleration: bool,
    out_w: u32,
    out_h: u32,
    is_windows: bool,
) -> bool {
    if !hardware_acceleration {
        return false;
    }
    if is_windows {
        // Su Windows attiviamo D3D11VA (con rendering GPU diretto) solo oltre il 1440p;
        // sotto quella soglia la decodifica CPU evita di caricare un secondo stack
        // grafico (D3D11) accanto a OpenGL, mantenendo basso il consumo di RAM.
        (out_w as u64) * (out_h as u64) > 2560 * 1440
    } else {
        true
    }
}

pub enum VideoFrameData {
    /// Frame YUV biplanare in RAM: NV12 8-bit (`w * h * 3 / 2`) o P010LE 10-bit (`w * h * 3`).
    Nv12 {
        buf: Vec<u8>,
        recycle: Option<SyncSender<Vec<u8>>>,
    },
    /// Frame zero-copy già in VRAM (D3D11 su Windows, IOSurface su macOS, DMA-BUF su Linux).
    Gpu {
        pool: Arc<GpuPool>,
        slot: usize,
        recycle: Option<SyncSender<usize>>,
    },
}

pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub data: VideoFrameData,
    pub color: VideoColorInfo,
    pub pts_secs: f64,
}

impl VideoFrame {
    pub fn nv12_slice(&self) -> Option<&[u8]> {
        match &self.data {
            VideoFrameData::Nv12 { buf, .. } => Some(buf.as_slice()),
            VideoFrameData::Gpu { .. } => None,
        }
    }
}

impl Drop for VideoFrame {
    fn drop(&mut self) {
        match &mut self.data {
            VideoFrameData::Nv12 { buf, recycle } => {
                if let Some(tx) = recycle.take() {
                    let b = std::mem::take(buf);
                    if !b.is_empty() {
                        let _ = tx.try_send(b);
                    }
                }
            }
            VideoFrameData::Gpu { slot, recycle, .. } => {
                if let Some(tx) = recycle.take() {
                    let _ = tx.try_send(*slot);
                }
            }
        }
    }
}

pub struct VideoDecoder {
    rx: Option<Receiver<VideoFrame>>,
    stop_flag: Arc<AtomicBool>,
    exact_frames: Arc<AtomicBool>,
    has_frame_skip: bool,
    error: Arc<Mutex<Option<String>>>,
    worker: Option<JoinHandle<()>>,
}

impl VideoDecoder {
    #[allow(dead_code)]
    pub fn start(
        path: &Path,
        info: &VideoInfo,
        start_secs: f64,
        speed: f64,
        max_texture_side: Option<u32>,
    ) -> Result<Self, String> {
        let (out_w, out_h, _) =
            compute_decode_dimensions(info.width, info.height, max_texture_side);
        let ctx = VideoContext::open(path, start_secs, out_w, out_h, false, false)?;
        Self::spawn_worker(ctx, info, out_w, out_h, start_secs, speed, false)
    }

    pub fn start_shared(
        demux: &DemuxerContext,
        info: &VideoInfo,
        start_secs: f64,
        speed: f64,
        max_texture_side: Option<u32>,
        hardware_acceleration: bool,
        enable_gpu_out: bool,
    ) -> Result<Self, String> {
        let (out_w, out_h, _) =
            compute_decode_dimensions(info.width, info.height, max_texture_side);
        let use_hw = should_use_hw_decode(
            hardware_acceleration,
            out_w,
            out_h,
            cfg!(target_os = "windows"),
        );
        let exceeds_gpu_limit = max_texture_side
            .filter(|&l| l >= 2)
            .is_some_and(|l| info.width.max(info.height) > l);
        let can_zero_copy = cfg!(target_os = "windows") || !exceeds_gpu_limit;
        let use_gpu_out = can_zero_copy && use_hw && enable_gpu_out;
        let ctx =
            VideoContext::open_shared(demux, start_secs, out_w, out_h, use_hw, use_gpu_out)?;
        Self::spawn_worker(ctx, info, out_w, out_h, start_secs, speed, false)
    }

    /// Avvia un decoder solo-video senza frame skipping, ideale per il frame-by-frame stepping.
    pub fn start_exact_from(
        path: &Path,
        info: &VideoInfo,
        start_secs: f64,
        max_texture_side: Option<u32>,
        hardware_acceleration: bool,
        enable_gpu_out: bool,
    ) -> Result<Self, String> {
        let (out_w, out_h, _) =
            compute_decode_dimensions(info.width, info.height, max_texture_side);
        let use_hw = should_use_hw_decode(
            hardware_acceleration,
            out_w,
            out_h,
            cfg!(target_os = "windows"),
        );
        let exceeds_gpu_limit = max_texture_side
            .filter(|&l| l >= 2)
            .is_some_and(|l| info.width.max(info.height) > l);
        let can_zero_copy = cfg!(target_os = "windows") || !exceeds_gpu_limit;
        let use_gpu_out = can_zero_copy && use_hw && enable_gpu_out;
        let demux = DemuxerContext::open(path, start_secs.max(0.0), true, false)?;
        let ctx = VideoContext::open_shared(
            &demux,
            start_secs.max(0.0),
            out_w,
            out_h,
            use_hw,
            use_gpu_out,
        )?;
        Self::spawn_worker(ctx, info, out_w, out_h, start_secs.max(0.0), 1.0, true)
    }

    /// Avvia un decoder solo-video in background che cerca esattamente il fotogramma
    /// immediatamente precedente a `before_pts`, e poi prosegue sequenzialmente in avanti.
    pub fn start_step_back(
        path: &Path,
        info: &VideoInfo,
        before_pts: f64,
        max_texture_side: Option<u32>,
        hardware_acceleration: bool,
        enable_gpu_out: bool,
    ) -> Result<Self, String> {
        let (out_w, out_h, _) =
            compute_decode_dimensions(info.width, info.height, max_texture_side);
        let use_hw = should_use_hw_decode(
            hardware_acceleration,
            out_w,
            out_h,
            cfg!(target_os = "windows"),
        );
        let exceeds_gpu_limit = max_texture_side
            .filter(|&l| l >= 2)
            .is_some_and(|l| info.width.max(info.height) > l);
        let can_zero_copy = cfg!(target_os = "windows") || !exceeds_gpu_limit;
        let use_gpu_out = can_zero_copy && use_hw && enable_gpu_out;

        let width = out_w as usize;
        let height = out_h as usize;
        let want_10bit_buf = info.color_info.bit_depth > 8 || info.is_hdr();
        let frame_bytes = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(3))
            .map(|n| if want_10bit_buf { n } else { n / 2 })
            .ok_or_else(|| "Video frame dimensions overflow buffer size.".to_string())?;

        let frame_dur = if info.fps.is_finite() && info.fps > 0.5 {
            1.0 / info.fps
        } else {
            1.0 / 30.0
        };
        let target_before = before_pts.max(0.0);
        let path_owned: PathBuf = path.to_path_buf();

        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(if use_gpu_out { 2 } else { 1 });
        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let exact_frames = Arc::new(AtomicBool::new(true));
        let error = Arc::new(Mutex::new(None));
        let error_clone = Arc::clone(&error);

        let worker = thread::spawn(move || {
            let backoffs = [
                frame_dur.max(0.05) * 2.0,
                1.0,
                5.0,
                15.0,
                target_before,
            ];
            let mut tried_zero = false;
            let mut active_ctx: Option<VideoContext> = None;
            let mut active_gpu_pool: Option<Arc<GpuPool>> = None;
            let mut active_use_gpu = false;
            let (free_tx, free_rx) = mpsc::sync_channel::<Vec<u8>>(1);
            let (slot_tx, slot_rx) = mpsc::sync_channel::<usize>(KINO_GPU_SLOTS);
            for s in 0..KINO_GPU_SLOTS {
                let _ = slot_tx.try_send(s);
            }

            'attempt: for backoff in backoffs {
                if stop_clone.load(Ordering::Relaxed) {
                    return;
                }
                let seek_start = (target_before - backoff).max(0.0);
                let allow_first = seek_start <= 1e-6;
                if allow_first {
                    if tried_zero {
                        break;
                    }
                    tried_zero = true;
                }

                let demux = match DemuxerContext::open(&path_owned, seek_start, true, false) {
                    Ok(d) => d,
                    Err(e) => {
                        if !stop_clone.load(Ordering::Relaxed) {
                            if let Ok(mut g) = error_clone.lock() {
                                *g = Some(e);
                            }
                        }
                        return;
                    }
                };
                let mut ctx = match VideoContext::open_shared(
                    &demux,
                    0.0,
                    out_w,
                    out_h,
                    use_hw,
                    use_gpu_out,
                ) {
                    Ok(c) => c,
                    Err(e) => {
                        if !stop_clone.load(Ordering::Relaxed) {
                            if let Ok(mut g) = error_clone.lock() {
                                *g = Some(e);
                            }
                        }
                        return;
                    }
                };
                ctx.set_seek_before(target_before, allow_first);

                let gpu_pool = ctx.gpu_pool();
                let mut use_gpu = gpu_pool.is_some();

                loop {
                    if stop_clone.load(Ordering::Relaxed) {
                        return;
                    }
                    if use_gpu {
                        let Some(pool) = gpu_pool.as_ref() else {
                            use_gpu = false;
                            continue;
                        };
                        if pool.is_interop_failed() {
                            use_gpu = false;
                            continue;
                        }
                        let slot = match slot_rx.recv_timeout(Duration::from_millis(10)) {
                            Ok(s) => s,
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => return,
                        };
                        match ctx.read_gpu(slot, 0.0) {
                            Ok(VideoReadOutcome::GpuFrame(pts, color)) => {
                                let frame = VideoFrame {
                                    width,
                                    height,
                                    data: VideoFrameData::Gpu {
                                        pool: Arc::clone(pool),
                                        slot,
                                        recycle: Some(slot_tx.clone()),
                                    },
                                    color,
                                    pts_secs: pts,
                                };
                                if tx.send(frame).is_err() {
                                    return;
                                }
                                active_ctx = Some(ctx);
                                active_gpu_pool = gpu_pool;
                                active_use_gpu = true;
                                break 'attempt;
                            }
                            Ok(VideoReadOutcome::NeedCpuBuffer) => {
                                let _ = slot_tx.try_send(slot);
                                use_gpu = false;
                            }
                            Ok(VideoReadOutcome::NeedEarlierSeek) => {
                                let _ = slot_tx.try_send(slot);
                                continue 'attempt;
                            }
                            Ok(VideoReadOutcome::Eof) => {
                                let _ = slot_tx.try_send(slot);
                                return;
                            }
                            Err(e) => {
                                let _ = slot_tx.try_send(slot);
                                if !stop_clone.load(Ordering::Relaxed) {
                                    if let Ok(mut g) = error_clone.lock() {
                                        *g = Some(e);
                                    }
                                }
                                return;
                            }
                        }
                        continue;
                    }

                    let mut buf = match free_rx.try_recv() {
                        Ok(recycled) if recycled.len() == frame_bytes => recycled,
                        _ => vec![0u8; frame_bytes],
                    };
                    match ctx.read_cpu_frame_ex(&mut buf, 0.0) {
                        Ok(CpuReadOutcome::Frame(pts, color)) => {
                            let frame = VideoFrame {
                                width,
                                height,
                                data: VideoFrameData::Nv12 {
                                    buf,
                                    recycle: Some(free_tx.clone()),
                                },
                                color,
                                pts_secs: pts,
                            };
                            if tx.send(frame).is_err() {
                                return;
                            }
                            active_ctx = Some(ctx);
                            active_gpu_pool = gpu_pool;
                            active_use_gpu = false;
                            break 'attempt;
                        }
                        Ok(CpuReadOutcome::NeedEarlierSeek) => {
                            let _ = free_tx.try_send(buf);
                            continue 'attempt;
                        }
                        Ok(CpuReadOutcome::Eof) => return,
                        Err(e) => {
                            if !stop_clone.load(Ordering::Relaxed) {
                                if let Ok(mut g) = error_clone.lock() {
                                    *g = Some(e);
                                }
                            }
                            return;
                        }
                    }
                }
            }

            let Some(mut ctx) = active_ctx else {
                return;
            };
            let gpu_pool = active_gpu_pool;
            let mut use_gpu = active_use_gpu;

            while !stop_clone.load(Ordering::Relaxed) {
                if use_gpu {
                    let Some(pool) = gpu_pool.as_ref() else {
                        use_gpu = false;
                        continue;
                    };
                    if pool.is_interop_failed() {
                        use_gpu = false;
                        continue;
                    }
                    let slot = loop {
                        if stop_clone.load(Ordering::Relaxed) {
                            return;
                        }
                        if pool.is_interop_failed() {
                            use_gpu = false;
                            break None;
                        }
                        match slot_rx.recv_timeout(Duration::from_millis(10)) {
                            Ok(s) => break Some(s),
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    };
                    let Some(slot) = slot else {
                        continue;
                    };
                    match ctx.read_gpu(slot, 0.0) {
                        Ok(VideoReadOutcome::GpuFrame(pts, color)) => {
                            let frame = VideoFrame {
                                width,
                                height,
                                data: VideoFrameData::Gpu {
                                    pool: Arc::clone(pool),
                                    slot,
                                    recycle: Some(slot_tx.clone()),
                                },
                                color,
                                pts_secs: pts,
                            };
                            if tx.send(frame).is_err() {
                                break;
                            }
                        }
                        Ok(VideoReadOutcome::NeedCpuBuffer) => {
                            let _ = slot_tx.try_send(slot);
                            use_gpu = false;
                        }
                        Ok(VideoReadOutcome::NeedEarlierSeek | VideoReadOutcome::Eof) => {
                            let _ = slot_tx.try_send(slot);
                            break;
                        }
                        Err(e) => {
                            let _ = slot_tx.try_send(slot);
                            if !stop_clone.load(Ordering::Relaxed) {
                                if let Ok(mut g) = error_clone.lock() {
                                    *g = Some(e);
                                }
                            }
                            break;
                        }
                    }
                    continue;
                }

                let mut buf = match free_rx.try_recv() {
                    Ok(recycled) if recycled.len() == frame_bytes => recycled,
                    _ => vec![0u8; frame_bytes],
                };
                match ctx.read_cpu_frame(&mut buf, 0.0) {
                    Ok(Some((pts, color))) => {
                        let frame = VideoFrame {
                            width,
                            height,
                            data: VideoFrameData::Nv12 {
                                buf,
                                recycle: Some(free_tx.clone()),
                            },
                            color,
                            pts_secs: pts,
                        };
                        if tx.send(frame).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        if !stop_clone.load(Ordering::Relaxed) {
                            if let Ok(mut g) = error_clone.lock() {
                                *g = Some(e);
                            }
                        }
                        break;
                    }
                }
            }
        });

        Ok(Self {
            rx: Some(rx),
            stop_flag,
            exact_frames,
            has_frame_skip: false,
            error,
            worker: Some(worker),
        })
    }

    fn spawn_worker(
        mut ctx: VideoContext,
        info: &VideoInfo,
        out_w: u32,
        out_h: u32,
        start_secs: f64,
        speed: f64,
        exact_only: bool,
    ) -> Result<Self, String> {
        let width = out_w as usize;
        let height = out_h as usize;
        let want_10bit_buf = info.color_info.bit_depth > 8 || info.is_hdr();
        let frame_bytes = width
            .checked_mul(height)
            .and_then(|n| n.checked_mul(3))
            .map(|n| if want_10bit_buf { n } else { n / 2 })
            .ok_or_else(|| "Video frame dimensions overflow buffer size.".to_string())?;
        let media_fps = effective_media_fps(info.fps, speed);
        let step_secs = if !exact_only && media_fps + 0.01 < info.fps {
            1.0 / media_fps
        } else {
            0.0
        };
        let has_frame_skip = step_secs > 0.0;

        let gpu_pool = ctx.gpu_pool();
        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(if gpu_pool.is_some() { 2 } else { 1 });
        let (free_tx, free_rx) = mpsc::sync_channel::<Vec<u8>>(1);
        let (slot_tx, slot_rx) = mpsc::sync_channel::<usize>(KINO_GPU_SLOTS);
        for s in 0..KINO_GPU_SLOTS {
            let _ = slot_tx.try_send(s);
        }

        let stop_flag = Arc::new(AtomicBool::new(false));
        let stop_clone = Arc::clone(&stop_flag);
        let exact_frames = Arc::new(AtomicBool::new(exact_only));
        let exact_clone = Arc::clone(&exact_frames);
        let error = Arc::new(Mutex::new(None));
        let error_clone = Arc::clone(&error);

        let worker = thread::spawn(move || {
            let mut next_min_pts = start_secs.max(0.0);
            let mut use_gpu = gpu_pool.is_some();

            while !stop_clone.load(Ordering::Relaxed) {
                if use_gpu {
                    let Some(pool) = gpu_pool.as_ref() else {
                        use_gpu = false;
                        continue;
                    };
                    if pool.is_interop_failed() {
                        use_gpu = false;
                        continue;
                    }
                    let slot = loop {
                        if stop_clone.load(Ordering::Relaxed) {
                            return;
                        }
                        if pool.is_interop_failed() {
                            use_gpu = false;
                            break None;
                        }
                        match slot_rx.recv_timeout(Duration::from_millis(10)) {
                            Ok(s) => break Some(s),
                            Err(RecvTimeoutError::Timeout) => continue,
                            Err(RecvTimeoutError::Disconnected) => return,
                        }
                    };
                    let Some(slot) = slot else {
                        continue;
                    };

                    let min_pts = if exact_clone.load(Ordering::Acquire) {
                        0.0
                    } else {
                        next_min_pts
                    };
                    match ctx.read_gpu(slot, min_pts) {
                        Ok(VideoReadOutcome::GpuFrame(pts, color)) => {
                            if step_secs > 0.0 && !exact_clone.load(Ordering::Acquire) {
                                next_min_pts = pts + step_secs;
                            }
                            let frame = VideoFrame {
                                width,
                                height,
                                data: VideoFrameData::Gpu {
                                    pool: Arc::clone(pool),
                                    slot,
                                    recycle: Some(slot_tx.clone()),
                                },
                                color,
                                pts_secs: pts,
                            };
                            if tx.send(frame).is_err() {
                                break;
                            }
                        }
                        Ok(VideoReadOutcome::NeedCpuBuffer) => {
                            let _ = slot_tx.try_send(slot);
                            use_gpu = false;
                        }
                        Ok(VideoReadOutcome::NeedEarlierSeek | VideoReadOutcome::Eof) => {
                            let _ = slot_tx.try_send(slot);
                            break;
                        }
                        Err(e) => {
                            let _ = slot_tx.try_send(slot);
                            if !stop_clone.load(Ordering::Relaxed) {
                                if let Ok(mut guard) = error_clone.lock() {
                                    *guard = Some(e);
                                }
                            }
                            break;
                        }
                    }
                    continue;
                }

                let mut buf = match free_rx.try_recv() {
                    Ok(recycled) if recycled.len() == frame_bytes => recycled,
                    _ => vec![0u8; frame_bytes],
                };

                let min_pts = if exact_clone.load(Ordering::Acquire) {
                    0.0
                } else {
                    next_min_pts
                };
                match ctx.read_cpu_frame(&mut buf, min_pts) {
                    Ok(Some((pts, color))) => {
                        if step_secs > 0.0 && !exact_clone.load(Ordering::Acquire) {
                            next_min_pts = pts + step_secs;
                        }
                        let frame = VideoFrame {
                            width,
                            height,
                            data: VideoFrameData::Nv12 {
                                buf,
                                recycle: Some(free_tx.clone()),
                            },
                            color,
                            pts_secs: pts,
                        };
                        if tx.send(frame).is_err() {
                            break;
                        }
                    }
                    Ok(None) => break,
                    Err(e) => {
                        if !stop_clone.load(Ordering::Relaxed) {
                            if let Ok(mut guard) = error_clone.lock() {
                                *guard = Some(e);
                            }
                        }
                        break;
                    }
                }
            }
        });

        Ok(Self {
            rx: Some(rx),
            stop_flag,
            exact_frames,
            has_frame_skip,
            error,
            worker: Some(worker),
        })
    }

    pub fn has_frame_skip(&self) -> bool {
        self.has_frame_skip
    }

    pub fn enable_exact_frames(&self) {
        self.exact_frames.store(true, Ordering::Release);
    }

    pub fn try_recv(&self) -> Result<VideoFrame, TryRecvError> {
        self.rx
            .as_ref()
            .map_or(Err(TryRecvError::Disconnected), |rx| rx.try_recv())
    }

    pub fn take_error(&self) -> Option<String> {
        self.error.lock().ok().and_then(|mut g| g.take())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Release);
        drop(self.rx.take());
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

    #[test]
    fn chooses_hw_decode_by_setting_platform_and_resolution() {
        // Toggle off disables HW everywhere.
        assert!(!should_use_hw_decode(false, 3840, 2160, true));
        assert!(!should_use_hw_decode(false, 1920, 1080, false));

        // Windows keeps the 1440p threshold to avoid D3D11 overhead on smaller videos.
        assert!(!should_use_hw_decode(true, 1920, 1080, true));
        assert!(!should_use_hw_decode(true, 2560, 1440, true));
        assert!(should_use_hw_decode(true, 3840, 2160, true));

        // macOS and Linux enable HW at any resolution when toggled on.
        assert!(should_use_hw_decode(true, 1280, 720, false));
        assert!(should_use_hw_decode(true, 1920, 1080, false));
        assert!(should_use_hw_decode(true, 3840, 2160, false));
    }
}
