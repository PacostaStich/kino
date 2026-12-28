use crate::audio::{AudioBands, AudioEngine, EqBands, MAX_SPEED, MIN_SPEED};
use crate::ffmpeg_ffi::DemuxerContext;
use crate::probe::MediaInfo;
use crate::video::{VideoDecoder, VideoFrame};
use std::path::PathBuf;
use std::sync::mpsc::TryRecvError;
use std::time::Instant;

pub const AUDIO_DELAY_STEP_SECS: f64 = 0.05;
pub const MIN_AUDIO_DELAY_SECS: f64 = -5.0;
pub const MAX_AUDIO_DELAY_SECS: f64 = 5.0;

#[cfg(target_os = "windows")]
fn trim_process_memory() {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetProcessHeap() -> isize;
        fn HeapCompact(h_heap: isize, dw_flags: u32) -> usize;
    }
    unsafe {
        let heap = GetProcessHeap();
        if heap != 0 {
            let _ = HeapCompact(heap, 0);
        }
    }
}

#[cfg(not(target_os = "windows"))]
fn trim_process_memory() {}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlayerState {
    Idle,
    Playing,
    Paused,
    Ended,
    Error(String),
}

struct WallClock {
    base_secs: f64,
    speed: f64,
    started_at: Option<Instant>,
}

impl WallClock {
    fn new(start_secs: f64, playing: bool, speed: f64) -> Self {
        Self {
            base_secs: start_secs.max(0.0),
            speed: speed.clamp(MIN_SPEED, MAX_SPEED),
            started_at: playing.then(Instant::now),
        }
    }

    fn set_playing(&mut self, playing: bool) {
        match (playing, self.started_at) {
            (true, None) => self.started_at = Some(Instant::now()),
            (false, Some(t)) => {
                self.base_secs += t.elapsed().as_secs_f64() * self.speed;
                self.started_at = None;
            }
            _ => {}
        }
    }

    fn set_speed(&mut self, speed: f64) {
        if let Some(t) = self.started_at {
            self.base_secs += t.elapsed().as_secs_f64() * self.speed;
            self.started_at = Some(Instant::now());
        }
        self.speed = speed.clamp(MIN_SPEED, MAX_SPEED);
    }

    fn position_secs(&self) -> f64 {
        match self.started_at {
            Some(t) => self.base_secs + t.elapsed().as_secs_f64() * self.speed,
            None => self.base_secs,
        }
    }
}

pub struct Player {
    media: Option<MediaInfo>,
    state: PlayerState,
    audio: Option<AudioEngine>,
    audio_active: bool,
    video: Option<VideoDecoder>,
    pending_frame: Option<VideoFrame>,
    need_preview_frame: bool,
    video_finished: bool,
    wall_clock: WallClock,
    volume: f32,
    muted: bool,
    loop_playback: bool,
    speed: f64,
    audio_delay_secs: f64,
    eq: EqBands,
    max_texture_side: Option<u32>,
    hardware_acceleration: bool,
    gpu_interop: bool,
}

impl Player {
    pub fn new() -> Self {
        Self {
            media: None,
            state: PlayerState::Idle,
            audio: None,
            audio_active: false,
            video: None,
            pending_frame: None,
            need_preview_frame: false,
            video_finished: false,
            wall_clock: WallClock::new(0.0, false, 1.0),
            volume: 0.8,
            muted: false,
            loop_playback: false,
            speed: 1.0,
            audio_delay_secs: 0.0,
            eq: EqBands::default(),
            max_texture_side: None,
            hardware_acceleration: true,
            gpu_interop: false,
        }
    }

    pub fn set_max_texture_side(&mut self, max_side: u32) {
        if max_side >= 2048 {
            self.max_texture_side = Some(max_side);
        }
    }

    pub fn set_hardware_acceleration(&mut self, enabled: bool) {
        if self.hardware_acceleration == enabled {
            return;
        }
        self.hardware_acceleration = enabled;
        let has_video = self.media.as_ref().is_some_and(|m| m.video.is_some());
        if has_video && !matches!(self.state, PlayerState::Ended) {
            let pos = self.position_secs();
            let was_playing = matches!(self.state, PlayerState::Playing);
            if let Err(err) = self.start_from(pos, was_playing) {
                self.state = PlayerState::Error(err);
            }
        }
    }

    pub fn set_gpu_interop(&mut self, enabled: bool) {
        self.gpu_interop = enabled;
    }

    pub fn set_loop_playback(&mut self, enabled: bool) {
        self.loop_playback = enabled;
    }

    pub fn media(&self) -> Option<&MediaInfo> {
        self.media.as_ref()
    }

    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    pub fn is_playing(&self) -> bool {
        self.state == PlayerState::Playing
    }

    pub fn needs_preview_frame(&self) -> bool {
        self.need_preview_frame
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn speed(&self) -> f64 {
        self.speed
    }

    pub fn audio_delay_secs(&self) -> f64 {
        self.audio_delay_secs
    }

    pub fn set_audio_delay(&mut self, delay_secs: f64) -> f64 {
        let clamped = if delay_secs.is_finite() {
            delay_secs.clamp(MIN_AUDIO_DELAY_SECS, MAX_AUDIO_DELAY_SECS)
        } else {
            0.0
        };
        let rounded = (clamped * 1000.0).round() / 1000.0;
        self.audio_delay_secs = if rounded.abs() < 1e-4 { 0.0 } else { rounded };
        self.audio_delay_secs
    }

    pub fn adjust_audio_delay(&mut self, delta_secs: f64) -> f64 {
        self.set_audio_delay(self.audio_delay_secs + delta_secs)
    }

    pub fn eq(&self) -> EqBands {
        self.eq
    }

    pub fn duration_secs(&self) -> f64 {
        self.media
            .as_ref()
            .and_then(|m| m.duration_secs)
            .unwrap_or(0.0)
    }

    pub fn audio_bands(&self) -> AudioBands {
        if !self.audio_active {
            return AudioBands::default();
        }
        self.audio
            .as_ref()
            .map(|a| a.audio_bands())
            .unwrap_or_default()
    }

    pub fn position_secs(&self) -> f64 {
        let has_video = self.media.as_ref().is_some_and(|m| m.video.is_some());
        let delay = if has_video { self.audio_delay_secs } else { 0.0 };
        let pos = if self.audio_active {
            self.audio
                .as_ref()
                .map_or_else(|| self.wall_clock.position_secs(), |a| a.playback_secs() + delay)
        } else {
            self.wall_clock.position_secs()
        };
        let dur = self.duration_secs();
        if dur > 0.0 {
            pos.clamp(0.0, dur)
        } else {
            pos.max(0.0)
        }
    }

    #[allow(dead_code)]
    pub fn open(&mut self, path: PathBuf, autoplay: bool) {
        self.open_at(path, 0.0, autoplay);
    }

    pub fn open_at(&mut self, path: PathBuf, start_secs: f64, autoplay: bool) {
        self.stop_pipelines();
        self.audio_delay_secs = 0.0;
        let requested = if start_secs.is_finite() && start_secs > 0.0 {
            start_secs
        } else {
            0.0
        };
        match DemuxerContext::open_and_probe(&path, requested) {
            Ok((demux, info)) => {
                let dur = info.duration_secs.unwrap_or(0.0);
                let valid_start = if requested > 0.0
                    && info.video.is_some()
                    && (dur <= 0.0 || requested < (dur - 0.5).max(0.0))
                {
                    requested
                } else {
                    0.0
                };
                self.media = Some(info);
                let reuse_demux = if (valid_start - requested).abs() < 1e-6 {
                    Some(demux)
                } else {
                    drop(demux);
                    None
                };
                if let Err(err) = self.start_from_with_demux(valid_start, autoplay, reuse_demux) {
                    self.state = PlayerState::Error(err);
                }
            }
            Err(err) => {
                self.media = None;
                self.state = PlayerState::Error(err);
            }
        }
    }

    pub fn toggle_play_pause(&mut self) {
        match self.state {
            PlayerState::Playing => self.set_playing(false),
            PlayerState::Paused => self.set_playing(true),
            PlayerState::Ended => {
                if self.media.is_some() {
                    if let Err(err) = self.start_from(0.0, true) {
                        self.state = PlayerState::Error(err);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn play(&mut self) {
        match self.state {
            PlayerState::Paused => self.set_playing(true),
            PlayerState::Ended => {
                if self.media.is_some() {
                    if let Err(err) = self.start_from(0.0, true) {
                        self.state = PlayerState::Error(err);
                    }
                }
            }
            _ => {}
        }
    }

    pub fn pause(&mut self) {
        if self.state == PlayerState::Playing {
            self.set_playing(false);
        }
    }

    pub fn close(&mut self) {
        self.stop_pipelines();
        self.audio = None;
        self.media = None;
        self.audio_delay_secs = 0.0;
        self.wall_clock = WallClock::new(0.0, false, self.speed);
        self.state = PlayerState::Idle;
        trim_process_memory();
    }

    pub fn seek(&mut self, target_secs: f64) {
        if self.media.is_none() {
            return;
        }
        let clamped = clamp_seek(target_secs, self.duration_secs());
        let was_playing = matches!(self.state, PlayerState::Playing);
        if let Err(err) = self.start_from(clamped, was_playing) {
            self.state = PlayerState::Error(err);
        }
    }

    pub fn seek_relative(&mut self, delta_secs: f64) {
        if self.media.is_none() {
            return;
        }
        let target = self.position_secs() + delta_secs;
        self.seek(target);
    }

    pub fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0.0, 1.0);
        if self.volume > 0.0 && self.muted {
            self.muted = false;
        }
        self.apply_audio_levels();
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        self.apply_audio_levels();
    }

    pub fn set_speed(&mut self, speed: f64) {
        let clamped = speed.clamp(MIN_SPEED, MAX_SPEED);
        if (clamped - self.speed).abs() < 1e-4 {
            return;
        }
        let pos = self.position_secs();
        let was_playing = matches!(self.state, PlayerState::Playing);
        self.speed = clamped;
        self.wall_clock.set_speed(clamped);
        if self.media.is_some() && !matches!(self.state, PlayerState::Ended) {
            if let Err(err) = self.start_from(pos, was_playing) {
                self.state = PlayerState::Error(err);
            }
        }
    }

    pub fn set_eq(&mut self, eq: EqBands) {
        self.eq = eq.clamped();
        if let Some(audio) = &self.audio {
            audio.set_eq(self.eq);
        }
    }

    /// Avanza i frame video secondo il Master Clock e restituisce l'eventuale frame da disegnare.
    pub fn update(&mut self) -> Option<VideoFrame> {
        let mut frame_to_show: Option<VideoFrame> = None;

        let mut decode_err: Option<String> = None;

        if self.need_preview_frame {
            if let Some(decoder) = &self.video {
                match decoder.try_recv() {
                    Ok(frame) => {
                        self.need_preview_frame = false;
                        frame_to_show = Some(frame);
                    }
                    Err(TryRecvError::Disconnected) => {
                        self.need_preview_frame = false;
                        if let Some(err) = decoder.take_error() {
                            decode_err = Some(err);
                        } else {
                            self.video_finished = true;
                        }
                    }
                    Err(TryRecvError::Empty) => {}
                }
            } else {
                self.need_preview_frame = false;
            }
        }

        if let Some(err) = decode_err {
            self.stop_pipelines();
            self.state = PlayerState::Error(err);
            return None;
        }

        if self.state != PlayerState::Playing {
            return frame_to_show;
        }

        let clock = self.position_secs();

        if let Some(decoder) = &self.video {
            loop {
                if self.pending_frame.is_none() {
                    match decoder.try_recv() {
                        Ok(f) => self.pending_frame = Some(f),
                        Err(TryRecvError::Empty) => break,
                        Err(TryRecvError::Disconnected) => {
                            if let Some(err) = decoder.take_error() {
                                decode_err = Some(err);
                            } else {
                                self.video_finished = true;
                            }
                            break;
                        }
                    }
                }

                let ready = self
                    .pending_frame
                    .as_ref()
                    .is_some_and(|f| f.pts_secs <= clock + 0.005);
                if ready {
                    frame_to_show = self.pending_frame.take();
                } else {
                    break;
                }
            }
        }

        if let Some(err) = decode_err {
            self.stop_pipelines();
            self.state = PlayerState::Error(err);
            return None;
        }

        let audio_done = !self.audio_active
            || self.audio.as_ref().is_none_or(|a| a.is_finished());
        let video_done = self.video.is_none() || (self.video_finished && self.pending_frame.is_none());

        if audio_done && video_done {
            if self.loop_playback && self.media.is_some() {
                if let Err(err) = self.start_from(0.0, true) {
                    self.state = PlayerState::Error(err);
                }
            } else {
                self.set_playing(false);
                self.state = PlayerState::Ended;
            }
        }

        frame_to_show
    }

    fn start_from(&mut self, start_secs: f64, play: bool) -> Result<(), String> {
        self.start_from_with_demux(start_secs, play, None)
    }

    fn start_from_with_demux(
        &mut self,
        start_secs: f64,
        play: bool,
        existing_demux: Option<DemuxerContext>,
    ) -> Result<(), String> {
        self.stop_pipelines();

        let info = self
            .media
            .clone()
            .ok_or_else(|| "No file loaded.".to_string())?;

        let delay = if info.video.is_some() && info.audio.is_some() {
            self.audio_delay_secs
        } else {
            0.0
        };
        let (demux_start, video_start, audio_start) =
            compute_sync_starts(start_secs, delay, info.duration_secs.unwrap_or(0.0));

        self.wall_clock = WallClock::new(video_start, play, self.speed);
        self.pending_frame = None;
        self.video_finished = info.video.is_none();
        self.need_preview_frame = info.video.is_some();

        let demux = match existing_demux {
            Some(d) => d,
            None => DemuxerContext::open(
                &info.path,
                demux_start,
                info.video.is_some(),
                info.audio.is_some(),
            )?,
        };

        if info.audio.is_some() {
            if self.audio.is_none() {
                self.audio = Some(AudioEngine::new()?);
            }
            if let Some(audio) = &mut self.audio {
                audio.start_shared(&demux, audio_start, self.speed)?;
                audio.set_volume(self.volume);
                audio.set_muted(self.muted);
                audio.set_eq(self.eq);
                audio.set_playing(play);
                self.audio_active = true;
            }
        } else {
            self.audio = None;
            self.audio_active = false;
        }

        if let Some(video_info) = &info.video {
            self.video = Some(VideoDecoder::start_shared(
                &demux,
                video_info,
                video_start,
                self.speed,
                self.max_texture_side,
                self.hardware_acceleration,
                self.gpu_interop,
            )?);
        }

        self.state = if play {
            PlayerState::Playing
        } else {
            PlayerState::Paused
        };
        Ok(())
    }

    fn set_playing(&mut self, playing: bool) {
        self.wall_clock.set_playing(playing);
        if self.audio_active {
            if let Some(audio) = &self.audio {
                audio.set_playing(playing);
            }
        }
        self.state = if playing {
            PlayerState::Playing
        } else {
            PlayerState::Paused
        };
    }

    fn apply_audio_levels(&self) {
        if let Some(audio) = &self.audio {
            audio.set_volume(self.volume);
            audio.set_muted(self.muted);
        }
    }

    fn stop_pipelines(&mut self) {
        if let Some(mut v) = self.video.take() {
            v.stop();
        }
        if let Some(audio) = &mut self.audio {
            audio.stop();
        }
        self.audio_active = false;
        self.pending_frame = None;
        self.need_preview_frame = false;
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop_pipelines();
    }
}

pub fn clamp_seek(target_secs: f64, duration_secs: f64) -> f64 {
    if duration_secs > 0.0 {
        target_secs.clamp(0.0, (duration_secs - 0.1).max(0.0))
    } else {
        target_secs.max(0.0)
    }
}

/// Calcola gli istanti di partenza di demuxer, video e audio dato un ritardo audio (in secondi).
/// Un ritardo positivo significa che l'audio suona in ritardo rispetto al video (`V = A + delay`).
pub fn compute_sync_starts(
    start_secs: f64,
    audio_delay_secs: f64,
    duration_secs: f64,
) -> (f64, f64, f64) {
    let base = clamp_seek(start_secs, duration_secs);
    let audio_start = clamp_seek(base - audio_delay_secs, duration_secs);
    let video_start = if audio_delay_secs > 0.0 && base < audio_delay_secs {
        clamp_seek((audio_start + audio_delay_secs).max(base), duration_secs)
    } else {
        base
    };
    let demux_start = video_start.min(audio_start);
    (demux_start, video_start, audio_start)
}

pub fn format_delay_ms(delay_secs: f64) -> String {
    let ms = (delay_secs * 1000.0).round() as i64;
    if ms > 0 {
        format!("+{ms} ms")
    } else if ms < 0 {
        format!("{ms} ms")
    } else {
        "0 ms".to_string()
    }
}

pub fn format_time(secs: f64) -> String {
    let total = secs.max(0.0).floor() as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let s = total % 60;
    if hours > 0 {
        format!("{hours:02}:{mins:02}:{s:02}")
    } else {
        format!("{mins:02}:{s:02}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::{hidden_command, probe_media};
    use std::process::Stdio;
    use std::time::Duration;

    #[test]
    fn formats_timestamps() {
        assert_eq!(format_time(0.0), "00:00");
        assert_eq!(format_time(65.9), "01:05");
        assert_eq!(format_time(3661.0), "01:01:01");
        assert_eq!(format_time(-5.0), "00:00");
    }

    #[test]
    fn clamps_seek_bounds() {
        assert_eq!(clamp_seek(-10.0, 60.0), 0.0);
        assert!((clamp_seek(100.0, 60.0) - 59.9).abs() < 1e-6);
        assert_eq!(clamp_seek(12.5, 0.0), 12.5);
    }

    #[test]
    fn audio_delay_clamping_formatting_and_sync_starts() {
        let mut player = Player::new();
        assert_eq!(player.audio_delay_secs(), 0.0);
        assert!((player.adjust_audio_delay(0.05) - 0.05).abs() < 1e-9);
        assert!((player.adjust_audio_delay(0.05) - 0.10).abs() < 1e-9);
        assert!((player.adjust_audio_delay(-0.10) - 0.0).abs() < 1e-9);
        assert_eq!(player.set_audio_delay(99.0), MAX_AUDIO_DELAY_SECS);
        assert_eq!(player.set_audio_delay(-99.0), MIN_AUDIO_DELAY_SECS);

        assert_eq!(format_delay_ms(0.0), "0 ms");
        assert_eq!(format_delay_ms(0.15), "+150 ms");
        assert_eq!(format_delay_ms(-0.05), "-50 ms");

        // Positive delay (+0.5s): at video=100s audio plays 99.5s
        let (demux, video, audio) = compute_sync_starts(100.0, 0.5, 3600.0);
        assert!((demux - 99.5).abs() < 1e-6);
        assert!((video - 100.0).abs() < 1e-6);
        assert!((audio - 99.5).abs() < 1e-6);

        // Negative delay (-0.5s): at video=100s audio plays 100.5s
        let (demux, video, audio) = compute_sync_starts(100.0, -0.5, 3600.0);
        assert!((demux - 100.0).abs() < 1e-6);
        assert!((video - 100.0).abs() < 1e-6);
        assert!((audio - 100.5).abs() < 1e-6);

        // Near start with positive delay clamps audio to 0 and aligns video to delay
        let (demux, video, audio) = compute_sync_starts(0.0, 1.0, 3600.0);
        assert_eq!(demux, 0.0);
        assert_eq!(audio, 0.0);
        assert!((video - 1.0).abs() < 1e-6);
    }

    #[test]
    fn integration_decodes_mkv_flac_webm() {
        let dir = std::env::temp_dir().join("rust_media_player_test");
        let _ = std::fs::create_dir_all(&dir);

        let mkv = dir.join("test_av.mkv");
        let flac = dir.join("test_audio.flac");
        let webm = dir.join("test_video.webm");

        let status_mkv = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "testsrc2=size=320x240:rate=24:duration=1",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
                "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
            ])
            .arg(&mkv)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto per test di integrazione");
        assert!(status_mkv.success(), "generazione mkv fallita");

        let status_flac = hidden_command("ffmpeg")
            .args(["-y", "-f", "lavfi", "-i", "sine=frequency=440:duration=1"])
            .arg(&flac)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto");
        assert!(status_flac.success(), "generazione flac fallita");

        let status_webm = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "testsrc2=size=160x120:rate=15:duration=1",
                "-c:v", "libvpx",
            ])
            .arg(&webm)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto");
        assert!(status_webm.success(), "generazione webm fallita");

        // 1. Verifica probe su tutti e 3 i formati
        let info_mkv = probe_media(&mkv).expect("probe mkv fallito");
        assert!(info_mkv.video.is_some() && info_mkv.audio.is_some());

        let info_flac = probe_media(&flac).expect("probe flac fallito");
        assert!(info_flac.video.is_none() && info_flac.audio.is_some());

        let info_webm = probe_media(&webm).expect("probe webm fallito");
        assert!(info_webm.video.is_some() && info_webm.audio.is_none());

        // 2. Verifica decodifica reale di frame RGBA dal video MKV (1x e 4x)
        let vinfo = info_mkv.video.as_ref().unwrap();
        let mut vdec =
            VideoDecoder::start(&mkv, vinfo, 0.0, 1.0, None).expect("avvio video decoder fallito");
        let mut received = None;
        for _ in 0..100 {
            if let Ok(frame) = vdec.try_recv() {
                received = Some(frame);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        vdec.stop();

        let frame = received.expect("nessun frame NV12 ricevuto da ffmpeg");
        assert_eq!(frame.width, 320);
        assert_eq!(frame.height, 240);
        assert_eq!(frame.nv12_slice().unwrap().len(), 320 * 240 * 3 / 2);

        let mut fast_dec = VideoDecoder::start(&mkv, vinfo, 0.0, 4.0, None)
            .expect("avvio video decoder 4x fallito");
        let mut fast_pts = Vec::new();
        for _ in 0..150 {
            match fast_dec.try_recv() {
                Ok(f) => fast_pts.push(f.pts_secs),
                Err(TryRecvError::Empty) => std::thread::sleep(Duration::from_millis(10)),
                Err(TryRecvError::Disconnected) => break,
            }
        }
        fast_dec.stop();
        assert!(
            (4..=8).contains(&fast_pts.len()),
            "attesi ~6 frame a 4x per 1s @ 24fps, ricevuti {}",
            fast_pts.len()
        );
        assert!(
            (fast_pts[1] - fast_pts[0] - (1.0 / 6.0)).abs() < 1e-3,
            "passo PTS errato a 4x: {:?}",
            fast_pts
        );

        // 3. Verifica che un video > 1920px venga decodificato alla risoluzione nativa
        let uhd = dir.join("test_2560.mkv");
        let status_uhd = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "color=c=black:s=2560x1440:r=10:d=0.3",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
            ])
            .arg(&uhd)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto");
        assert!(status_uhd.success(), "generazione 2560x1440 fallita");

        let info_uhd = probe_media(&uhd).expect("probe 2560x1440 fallito");
        let uhd_vinfo = info_uhd.video.as_ref().unwrap();
        assert_eq!((uhd_vinfo.width, uhd_vinfo.height), (2560, 1440));
        let mut uhd_dec = VideoDecoder::start(&uhd, uhd_vinfo, 0.0, 1.0, Some(8192))
            .expect("avvio decoder 2560x1440 fallito");
        let mut uhd_frame = None;
        for _ in 0..100 {
            if let Ok(frame) = uhd_dec.try_recv() {
                uhd_frame = Some(frame);
                break;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        uhd_dec.stop();
        let uhd_frame = uhd_frame.expect("nessun frame 2560x1440 ricevuto da ffmpeg");
        assert_eq!((uhd_frame.width, uhd_frame.height), (2560, 1440));

        // 3b. Verifica apertura con accelerazione hardware richiesta e fallback automatico a CPU NV12
        {
            let mut hw_ctx = crate::ffmpeg_ffi::VideoContext::open(
                &mkv,
                0.0,
                vinfo.width,
                vinfo.height,
                true,
                false,
            )
            .expect("apertura video con hwaccel richiesta fallita");
            let mut hw_buf = vec![0u8; (vinfo.width as usize) * (vinfo.height as usize) * 3 / 2];
            let pts = hw_ctx
                .read_cpu_frame(&mut hw_buf, 0.0)
                .expect("lettura frame con hwaccel/fallback fallita");
            assert!(pts.is_some(), "atteso almeno un frame da hwaccel/fallback");
            let _backend = hw_ctx.hw_backend();
        }

        // 4. Verifica open_and_probe (singola apertura) + FLAC in pausa senza deadlock su Condvar
        let (_demux_mkv, probed_mkv) =
            DemuxerContext::open_and_probe(&mkv, 0.0).expect("open_and_probe mkv fallito");
        assert!(probed_mkv.video.is_some() && probed_mkv.audio.is_some());

        let mut p = Player::new();
        p.open(flac.clone(), false);
        assert!(!p.needs_preview_frame());
        match p.state() {
            PlayerState::Paused => {
                std::thread::sleep(Duration::from_millis(80));
            }
            // Runner headless (es. CI Windows/Linux) possono non avere un dispositivo audio.
            PlayerState::Error(err)
                if err.starts_with("No audio output device")
                    || err.starts_with("Audio configuration error:") => {}
            other => panic!("stato inatteso per flac in pausa: {other:?}"),
        }
        p.close();
        assert_eq!(*p.state(), PlayerState::Idle);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn integration_extracts_metadata_and_cover_art() {
        let dir = std::env::temp_dir().join("kino_metadata_cover_test");
        let _ = std::fs::create_dir_all(&dir);
        let cover_jpg = dir.join("cover.jpg");
        let mp3 = dir.join("tagged.mp3");

        let cover_status = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "color=c=#2266cc:s=600x400:d=1",
                "-frames:v", "1",
            ])
            .arg(&cover_jpg)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto per test metadati/copertina");
        assert!(cover_status.success(), "generazione cover.jpg fallita");

        let mp3_status = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "sine=frequency=440:duration=1",
                "-i",
            ])
            .arg(&cover_jpg)
            .args([
                "-map", "0:a",
                "-map", "1:v",
                "-c:a", "libmp3lame",
                "-c:v", "copy",
                "-disposition:v:0", "attached_pic",
                "-id3v2_version", "3",
                "-metadata", "title=Midnight City",
                "-metadata", "artist=Kino Band",
                "-metadata", "album=Neon",
                "-metadata", "date=2025-04-01",
                "-metadata", "genre=Synthwave",
                "-metadata", "track=2/10",
            ])
            .arg(&mp3)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto per test mp3 con copertina");
        assert!(mp3_status.success(), "generazione mp3 con copertina fallita");

        let (_demux, info) =
            DemuxerContext::open_and_probe(&mp3, 0.0).expect("open_and_probe mp3 fallito");
        assert!(info.video.is_none(), "attached_pic non deve essere trattato come video");
        assert!(info.audio.is_some());
        assert_eq!(info.metadata.title.as_deref(), Some("Midnight City"));
        assert_eq!(info.metadata.artist.as_deref(), Some("Kino Band"));
        assert_eq!(info.metadata.album.as_deref(), Some("Neon"));
        assert_eq!(info.metadata.year.as_deref(), Some("2025"));
        assert_eq!(info.metadata.genre.as_deref(), Some("Synthwave"));
        assert_eq!(info.metadata.track.as_deref(), Some("2/10"));

        let cover = info.cover_art.expect("copertina attesa nel file mp3");
        assert!(cover.width > 0 && cover.width <= 1024);
        assert!(cover.height > 0 && cover.height <= 1024);
        assert_eq!(
            cover.rgba.len(),
            (cover.width as usize) * (cover.height as usize) * 4
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn integration_decodes_4k_hw_nv12_and_p010_with_reopen() {
        let dir = std::env::temp_dir().join("kino_4k_hw_nv12_test");
        let _ = std::fs::create_dir_all(&dir);
        let h264_4k = dir.join("test_4k_h264.mkv");
        let hevc10_4k = dir.join("test_4k_hevc10.mkv");

        let status_h264 = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "color=c=blue:s=3840x2160:r=24:d=0.6",
                "-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p",
            ])
            .arg(&h264_4k)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto per test 4K H.264");
        assert!(status_h264.success(), "generazione video 4K H.264 fallita");

        let mut buf = vec![0u8; 3840 * 2160 * 3 / 2];

        // Cicli ripetuti open / seek / close con D3D11VA copy-back su NV12 (enable_gpu_out = false)
        for &start_secs in &[0.0, 0.2, 0.0] {
            let mut ctx = crate::ffmpeg_ffi::VideoContext::open(
                &h264_4k,
                start_secs,
                3840,
                2160,
                true,
                false,
            )
            .expect("apertura video 4K H.264 con hwaccel fallita");
            assert!(ctx.gpu_pool().is_none(), "enable_gpu_out=false non deve allocare GpuPool");

            let mut decoded = 0usize;
            for _ in 0..4 {
                match ctx.read_cpu_frame(&mut buf, start_secs).expect("lettura NV12 4K fallita") {
                    Some((_pts, _color)) => decoded += 1,
                    None => break,
                }
            }
            assert!(
                decoded >= 2,
                "attesi almeno 2 frame 4K H.264 da start={start_secs}, ottenuti {decoded}"
            );
            drop(ctx);
        }

        let status_hevc = hidden_command("ffmpeg")
            .args([
                "-y",
                "-f", "lavfi", "-i", "color=c=green:s=3840x2160:r=24:d=0.5",
                "-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p10le",
            ])
            .arg(&hevc10_4k)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .expect("ffmpeg richiesto per test 4K HEVC 10-bit");
        assert!(status_hevc.success(), "generazione video 4K HEVC 10-bit fallita");

        let mut ctx_hevc = crate::ffmpeg_ffi::VideoContext::open(
            &hevc10_4k,
            0.0,
            3840,
            2160,
            true,
            false,
        )
        .expect("apertura video 4K HEVC 10-bit con hwaccel fallita");
        assert!(ctx_hevc.gpu_pool().is_none());

        let mut hevc_decoded = 0usize;
        for _ in 0..4 {
            match ctx_hevc.read_cpu_frame(&mut buf, 0.0).expect("lettura P010LE->NV12 4K fallita") {
                Some((_pts, _color)) => hevc_decoded += 1,
                None => break,
            }
        }
        assert!(
            hevc_decoded >= 2,
            "attesi almeno 2 frame 4K HEVC 10-bit, ottenuti {hevc_decoded}"
        );
        drop(ctx_hevc);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
