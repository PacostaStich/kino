use crate::audio::{MAX_SPEED, MIN_SPEED};
use crate::probe::{hidden_command, VideoInfo, MAX_VIDEO_WIDTH};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

const MAX_DISPLAY_FPS: f64 = 60.0;
const FAST_SPEED_MAX_DISPLAY_FPS: f64 = 30.0;

/// Calcola il framerate (nel tempo del media) da chiedere a ffmpeg per evitare di
/// decodificare/convertire in RGBA più frame reali di quanti lo schermo possa mostrare.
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

pub struct VideoFrame {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
    pub pts_secs: f64,
}

pub struct VideoDecoder {
    rx: Receiver<VideoFrame>,
    stop_flag: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
    worker: Option<JoinHandle<()>>,
}

impl VideoDecoder {
    pub fn start(
        path: &Path,
        info: &VideoInfo,
        start_secs: f64,
        speed: f64,
    ) -> Result<Self, String> {
        let width = info.output_width as usize;
        let height = info.output_height as usize;
        let frame_bytes = width * height * 4;
        let media_fps = effective_media_fps(info.fps, speed);

        let mut cmd = hidden_command("ffmpeg");
        cmd.args(["-hide_banner", "-loglevel", "error"]);
        if start_secs > 0.001 {
            cmd.args(["-ss", &format!("{start_secs:.3}")]);
        }
        cmd.arg("-i")
            .arg(path)
            .args(["-map", "0:v:0", "-an", "-sn", "-dn"]);

        // `fps` prima di `scale` così ffmpeg scarta i frame in eccesso prima di scalare e convertire in RGBA
        let mut vf = format!("fps={media_fps:.6}");
        if info.needs_scale {
            vf.push_str(&format!(",scale={MAX_VIDEO_WIDTH}:-2"));
        }
        cmd.args(["-vf", &vf]);

        cmd.args(["-pix_fmt", "rgba", "-f", "rawvideo", "pipe:1"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Failed to launch ffmpeg video: {e}"))?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| "ffmpeg video stdout pipe unavailable.".to_string())?;

        let (tx, rx) = mpsc::sync_channel::<VideoFrame>(4);
        let stop_flag = Arc::new(AtomicBool::new(false));
        let child_slot: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(Some(child)));

        let stop_clone = Arc::clone(&stop_flag);
        let child_clone = Arc::clone(&child_slot);

        let worker = thread::spawn(move || {
            let mut frame_index: u64 = 0;

            while !stop_clone.load(Ordering::Relaxed) {
                let mut buf = vec![0u8; frame_bytes];
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }

                let frame = VideoFrame {
                    width,
                    height,
                    rgba: buf,
                    pts_secs: start_secs + (frame_index as f64) / media_fps,
                };
                frame_index += 1;

                if tx.send(frame).is_err() {
                    break;
                }
            }

            if let Some(mut c) = child_clone.lock().unwrap().take() {
                let _ = c.kill();
                let _ = c.wait();
            }
        });

        Ok(Self {
            rx,
            stop_flag,
            child: child_slot,
            worker: Some(worker),
        })
    }

    pub fn try_recv(&self) -> Result<VideoFrame, TryRecvError> {
        self.rx.try_recv()
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::Relaxed);
        if let Some(mut c) = self.child.lock().unwrap().take() {
            let _ = c.kill();
            let _ = c.wait();
        }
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
}
